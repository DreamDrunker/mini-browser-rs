use std::{
    char,
    sync::{Arc, mpsc},
    thread,
};

use fontdb::Style;

use crate::{
    browser::protocol::{TabId, TabToUi, UiToTab},
    css::{StyledTree, Stylesheet},
    dom::{DomTree, NodeId},
    layout::LayoutTree,
    net::{CspPolicy, HttpError, HttpMethod, HttpResponse, NetRequest, Url},
    paint::DisplayTree,
    renderer::FontEngine,
};

struct Document {
    url: Url,
    dom: DomTree,
    sheets: Vec<Stylesheet>,
    layout: LayoutTree,
    csp: CspPolicy,
    focused_input: Option<NodeId>,
}

struct TabWorker<F> {
    tab_id: TabId,
    net_tx: mpsc::Sender<NetRequest>,
    fonts: Arc<FontEngine>,
    emit: F,
    viewport_width: f32,
    history: Vec<Url>,
    document: Option<Document>,
}

impl<F: Fn(TabToUi)> TabWorker<F> {
    fn handle(&mut self, msg: UiToTab) {
        match msg {
            UiToTab::LoadUrl(url) => self.navigate(url, HttpMethod::Get, true),
            UiToTab::Resize { width, .. } => {
                self.viewport_width = width.max(1.0);
                if self.document.is_some() {
                    self.render_and_commit();
                }
            }
            UiToTab::GoBack => {
                if self.history.len() > 1 {
                    self.history.pop();
                    if let Some(prev_url) = self.history.last().cloned() {
                        self.navigate(prev_url, HttpMethod::Get, false);
                    }
                }
            }
            UiToTab::Click { x, y } => self.handle_click(x, y),
            UiToTab::KeyInput(ch) => self.handle_key_input(ch),
            UiToTab::Backspace => self.handle_backspace(),
        }
    }
    fn fetch(
        &self,
        url: Url,
        method: HttpMethod,
        top_level_origin: Option<String>,
    ) -> Result<HttpResponse, HttpError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.net_tx
            .send(NetRequest {
                url,
                method,
                top_level_origin,
                reply_to: reply_tx,
            })
            .map_err(|_| HttpError::MalformedResponse("network thread disconnected".into()))?;
        reply_rx
            .recv()
            .map_err(|_| HttpError::MalformedResponse("network reply dropped".into()))?
    }
    fn navigate(&mut self, url: Url, method: HttpMethod, push_history: bool) {
        let top_level_origin = self
            .document
            .as_ref()
            .and_then(|document| document.url.origin());
        let Ok(response) = self.fetch(url, method, top_level_origin) else {
            return;
        };
        let final_url = response.final_url.clone();
        let csp = CspPolicy::from_response(&response);
        let dom = DomTree::parse(&response.body);
        let mut sheets = Vec::new();
        for node_id in dom.preorder() {
            let Some(el) = dom.node(node_id).as_element() else {
                continue;
            };
            let is_stylesheet = el.tag == "link"
                && el
                    .attributes
                    .get("rel")
                    .is_some_and(|rel| rel.eq_ignore_ascii_case("stylesheet"));
            if !is_stylesheet {
                continue;
            }
            let Some(href) = el.attributes.get("href") else {
                continue;
            };
            let Ok(css_url) = final_url.resolve(href) else {
                continue;
            };
            if csp.check_allowed(&final_url, &css_url).is_err() {
                continue;
            }
            if let Ok(css_res) = self.fetch(css_url, HttpMethod::Get, final_url.origin()) {
                sheets.push(Stylesheet::parse(&css_res.body));
            }
        }
        sheets.extend(Stylesheet::from_dom(&dom));
        if push_history {
            self.history.push(final_url.clone());
        }
        self.document = Some(Document {
            url: final_url,
            dom,
            sheets,
            layout: LayoutTree::new(),
            csp,
            focused_input: None,
        });
        self.render_and_commit();
    }
    fn render_and_commit(&mut self) {
        let Some(document) = self.document.as_mut() else {
            return;
        };
        let styled = StyledTree::compute(&document.dom, &document.sheets);
        document.layout = LayoutTree::build(
            &document.dom,
            &styled,
            self.fonts.as_ref(),
            self.viewport_width,
        );
        let content_height = document
            .layout
            .root()
            .map_or(0.0, |root| document.layout.get(root).padding_rect.bottom());
        let display_tree = DisplayTree::build(&document.dom, &document.layout, &styled);
        (self.emit)(TabToUi::CommitFrame {
            tab_id: self.tab_id,
            display_tree,
            content_height,
            current_url: document.url.clone(),
        });
    }
    fn handle_click(&mut self, x: f32, y: f32) {}
    fn handle_key_input(&mut self, ch: char) {}
    fn handle_backspace(&mut self) {}
}

pub fn spawn_tab_thread<F>(
    tab_id: TabId,
    viewport_width: f32,
    net_tx: mpsc::Sender<NetRequest>,
    fonts: Arc<FontEngine>,
    emit: F,
) -> mpsc::Sender<UiToTab>
where
    F: Fn(TabToUi) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<UiToTab>();

    thread::spawn(move || {
        let mut worker = TabWorker {
            tab_id,
            net_tx,
            fonts,
            emit,
            viewport_width: viewport_width.max(1.0),
            history: Vec::new(),
            document: None,
        };
        for msg in rx {
            worker.handle(msg)
        }
    });
    tx
}
