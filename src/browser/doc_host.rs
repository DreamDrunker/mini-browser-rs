use std::{
    cell::{Cell, RefCell},
    sync::mpsc,
    time::{Duration, Instant},
};

use crate::{
    browser::protocol::UiToTab,
    css::{Selector, Stylesheet},
    dom::{DomTree, NodeId},
    js::JsHost,
    layout::LayoutTree,
    net::{CspPolicy, HttpMethod, NetRequest, Url, check_same_origin},
    scheduler::TaskScheduler,
};

pub(super) enum TabTask {
    Ui(UiToTab),
    Timer {
        nav_id: u64,
        callback_id: u64,
    },
    XhrLoaded {
        nav_id: u64,
        request_id: u64,
        body: String,
    },
    Shutdown,
}

pub struct TabSender(pub(super) mpsc::Sender<TabTask>);

impl TabSender {
    pub fn send(&self, msg: UiToTab) -> Result<(), mpsc::SendError<UiToTab>> {
        self.0.send(TabTask::Ui(msg)).map_err(|e| match e.0 {
            TabTask::Ui(m) => mpsc::SendError(m),
            _ => unreachable!(),
        })
    }
}

impl Drop for TabSender {
    fn drop(&mut self) {
        let _ = self.0.send(TabTask::Shutdown);
    }
}

pub(super) struct Document {
    pub url: Url,
    pub dom: DomTree,
    pub sheets: Vec<Stylesheet>,
    pub layout: LayoutTree,
    pub csp: CspPolicy,
    pub focused_input: Option<NodeId>,
}

pub(super) struct TabState {
    pub net_tx: mpsc::Sender<NetRequest>,
    pub tab_tx: mpsc::Sender<TabTask>,
    pub scheduler: RefCell<TaskScheduler<TabTask>>,
    pub document: RefCell<Option<Document>>,
    pub needs_render: Cell<bool>,
}

impl JsHost for TabState {
    fn log(&self, message: &str) {
        eprintln!("[js] {message}")
    }
    fn query_selector_all(&self, selector: &str) -> Vec<NodeId> {
        let doc = self.document.borrow();
        let Some(doc) = doc.as_ref() else {
            return Vec::new();
        };
        let selectors = Selector::parse_str(selector);
        doc.dom
            .preorder()
            .into_iter()
            .filter(|&id| selectors.iter().any(|s| s.matches(&doc.dom, id)))
            .collect()
    }
    fn get_attribute(&self, node: NodeId, name: &str) -> Option<String> {
        self.document
            .borrow()
            .as_ref()?
            .dom
            .get(node)?
            .as_element()?
            .attributes
            .get(name)
            .cloned()
    }
    fn set_attribute(&self, node: NodeId, name: &str, value: &str) {
        let _ = (|| -> Option<()> {
            let mut doc = self.document.borrow_mut();
            let el = doc.as_mut()?.dom.get_mut(node)?.as_element_mut()?;
            el.attributes.insert(name.into(), value.into());
            self.needs_render.set(true);
            Some(())
        })();
    }
    fn set_inner_html(&self, node: NodeId, html: &str) {
        let mut doc = self.document.borrow_mut();
        if doc
            .as_mut()
            .is_some_and(|doc| doc.dom.set_inner_html(node, html))
        {
            self.needs_render.set(true);
        }
    }
    fn set_timeout(&self, callback_id: u64, delay_ms: u64) {
        let mut scheduler = self.scheduler.borrow_mut();
        let nav_id = scheduler.navigation_id();
        scheduler.schedule_after(
            Instant::now(),
            Duration::from_millis(delay_ms),
            TabTask::Timer {
                nav_id,
                callback_id,
            },
        )
    }
    fn xhr_send(&self, request: crate::js::XhrRequest) -> Result<Option<String>, String> {
        let (target, origin) = {
            let doc = self.document.borrow();
            let doc = doc.as_ref().ok_or("no active document")?;
            let target = doc.url.resolve(&request.url).map_err(|e| e.to_string())?;
            doc.csp
                .check_allowed(&doc.url, &target)
                .map_err(|e| e.to_string())?;
            check_same_origin(&doc.url, &target).map_err(|e| e.to_string())?;
            (target, doc.url.origin())
        };
        let method = match request.method.to_ascii_lowercase().as_str() {
            "post" => HttpMethod::Post(request.body.unwrap_or_default()),
            _ => HttpMethod::Get,
        };
        if !request.is_async {
            let (reply_tx, reply_rx) = mpsc::channel();
            self.net_tx
                .send(NetRequest {
                    url: target,
                    method,
                    top_level_origin: origin,
                    on_done: Box::new(move |res| {
                        let _ = reply_tx.send(res);
                    }),
                })
                .map_err(|_| "network thread disconnected".to_string())?;
            let res = reply_rx
                .recv()
                .map_err(|_| "network reply dropped".to_string())?
                .map_err(|e| e.to_string())?;
            return Ok(Some(res.body));
        }
        let tab_tx = self.tab_tx.clone();
        let nav_id = self.scheduler.borrow().navigation_id();
        let request_id = request.request_id;
        self.net_tx
            .send(NetRequest {
                url: target,
                method,
                top_level_origin: origin,
                on_done: Box::new(move |res| {
                    if let Ok(res) = res {
                        let _ = tab_tx.send(TabTask::XhrLoaded {
                            nav_id,
                            request_id,
                            body: res.body,
                        });
                    }
                }),
            })
            .map_err(|_| "network thread disconnected".to_string())?;
        Ok(None)
    }
    fn request_animation_frame(&self) {
        self.scheduler.borrow_mut().request_frame(Instant::now());
    }
}
