use std::{
    cell::{Cell, RefCell},
    fmt::Write,
    iter::successors,
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};

use crate::{
    browser::{
        doc_host::{Document, TabSender, TabState, TabTask},
        protocol::{TabId, TabToUi, UiToTab},
    },
    css::{StyledTree, Stylesheet},
    dom::{DomTree, NodeId},
    js::JsRuntime,
    layout::LayoutTree,
    net::{CspPolicy, HttpError, HttpMethod, HttpResponse, NetRequest, Url},
    paint::DisplayTree,
    renderer::FontEngine,
    scheduler::TaskScheduler,
};

struct TabWorker<F> {
    tab_id: TabId,
    fonts: Arc<FontEngine>,
    emit: F,
    viewport_width: f32,
    history: Vec<Url>,
    state: Rc<TabState>,
    js: Option<JsRuntime>,
}

impl<F: Fn(TabToUi)> TabWorker<F> {
    fn handle(&mut self, task: TabTask) -> bool {
        match task {
            TabTask::Shutdown => return false,
            TabTask::Ui(msg) => match msg {
                UiToTab::LoadUrl(url) => {
                    self.navigate(url, HttpMethod::Get, true);
                }
                UiToTab::Resize { width, .. } => {
                    self.viewport_width = width.max(1.0);
                    if self.state.document.borrow().is_some() {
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
                UiToTab::Click { x, y } => {
                    self.handle_click(x, y);
                }
                UiToTab::KeyInput(ch) => {
                    self.handle_key_input(ch);
                }
                UiToTab::Backspace => {
                    self.handle_backspace();
                }
            },
            TabTask::Timer {
                nav_id,
                callback_id,
            } => {
                if !self.state.scheduler.borrow().is_current(nav_id) {
                    return true;
                }
                if let Some(js) = self.js.as_mut() {
                    let _ = js
                        .run_timeout(callback_id)
                        .inspect_err(|err| eprintln!("[js timer error] {err}"));
                }
            }
            TabTask::XhrLoaded {
                nav_id,
                request_id,
                body,
            } => {
                if !self.state.scheduler.borrow().is_current(nav_id) {
                    return true;
                }
                if let Some(js) = self.js.as_mut() {
                    let _ = js
                        .run_xhr_onload(request_id, &body)
                        .inspect_err(|err| eprintln!("[js xhr error] {err}"));
                }
            }
        };
        true
    }
    fn run_frame(&mut self) {
        if let Some(js) = self.js.as_mut() {
            let _ = js
                .run_raf_handlers()
                .inspect_err(|err| eprintln!("[js raf error] {err}"));
            let _ = js
                .drain_microtasks()
                .inspect_err(|err| eprintln!("[js microtask error] {err}"));
        }
        self.render_and_commit();
    }
    fn after_js(&mut self) -> Option<()> {
        let _ = self
            .js
            .as_mut()?
            .drain_microtasks()
            .inspect_err(|err| eprintln!("[js microtask error] {err}"));
        self.state
            .needs_render
            .take()
            .then(|| self.render_and_commit());
        Some(())
    }
    fn dispatch_event(&mut self, node: NodeId, event_type: &str) -> bool {
        self.js
            .as_mut()
            .and_then(|js| {
                js.dispatch_event(node, event_type)
                    .inspect_err(|err| eprintln!("[js event error] {err}"))
                    .ok()
            })
            .unwrap_or(true)
    }
    fn fetch(
        &self,
        url: Url,
        method: HttpMethod,
        top_level_origin: Option<String>,
    ) -> Result<HttpResponse, HttpError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.state
            .net_tx
            .send(NetRequest {
                url,
                method,
                top_level_origin,
                on_done: Box::new(move |res| {
                    let _ = reply_tx.send(res);
                }),
            })
            .map_err(|_| HttpError::MalformedResponse("network thread disconnected".into()))?;
        reply_rx
            .recv()
            .map_err(|_| HttpError::MalformedResponse("network reply dropped".into()))?
    }
    fn navigate(&mut self, url: Url, method: HttpMethod, push_history: bool) -> Option<()> {
        let top_level_origin = self
            .state
            .document
            .borrow()
            .as_ref()
            .and_then(|doc| doc.url.origin());
        let response = self.fetch(url, method, top_level_origin).ok()?;
        let final_url = response.final_url.clone();
        let csp = CspPolicy::from_response(&response);
        let dom = DomTree::parse(&response.body);
        let sheets = dom
            .preorder()
            .into_iter()
            .filter_map(|node_id| {
                let el = dom.node(node_id).as_element()?;
                (el.tag == "link" && el.attributes.get("rel")?.eq_ignore_ascii_case("stylesheet"))
                    .then_some(())?;
                let href = el.attributes.get("href")?;
                let css_url = final_url.resolve(href).ok()?;
                csp.check_allowed(&final_url, &css_url).ok()?;
                let css_res = self
                    .fetch(css_url, HttpMethod::Get, final_url.origin())
                    .ok()?;
                Some(Stylesheet::parse(&css_res.body))
            })
            .chain(Stylesheet::from_dom(&dom))
            .collect::<Vec<_>>();
        let scripts: Vec<String> = dom
            .preorder()
            .into_iter()
            .filter_map(|node_id| {
                let el = dom.node(node_id).as_element()?;
                (el.tag == "script").then_some(())?;
                if let Some(src) = el.attributes.get("src") {
                    let script_url = final_url.resolve(src).ok()?;
                    csp.check_allowed(&final_url, &script_url).ok()?;
                    let res = self
                        .fetch(script_url, HttpMethod::Get, final_url.origin())
                        .ok()?;
                    Some(res.body)
                } else {
                    let inline: String = dom
                        .node(node_id)
                        .children
                        .iter()
                        .filter_map(|&cid| dom.node(cid).as_text())
                        .collect();
                    (!inline.trim().is_empty()).then_some(inline)
                }
            })
            .collect();
        if push_history {
            self.history.push(final_url.clone());
        }
        self.state.scheduler.borrow_mut().advance_navigation();
        *self.state.document.borrow_mut() = Some(Document {
            url: final_url,
            dom,
            sheets,
            layout: LayoutTree::new(),
            csp,
            focused_input: None,
        });
        self.state.needs_render.set(false);
        let mut js = JsRuntime::new(self.state.clone()).ok()?;
        for script in scripts {
            let _ = js
                .eval(&script)
                .inspect_err(|err| eprintln!("[js error] {err}"));
            let _ = js
                .drain_microtasks()
                .inspect_err(|err| eprintln!("[js microtask error] {err}"));
        }
        self.js = Some(js);
        self.render_and_commit();
        Some(())
    }
    fn render_and_commit(&mut self) -> Option<()> {
        let mut guard = self.state.document.borrow_mut();
        let doc = guard.as_mut()?;
        let styled = StyledTree::compute(&doc.dom, &doc.sheets);
        doc.layout = LayoutTree::build(&doc.dom, &styled, self.fonts.as_ref(), self.viewport_width);
        let content_height = doc
            .layout
            .root()
            .map_or(0.0, |root| doc.layout.get(root).padding_rect.bottom());
        let display_tree = DisplayTree::build(&doc.dom, &doc.layout, &styled);
        (self.emit)(TabToUi::CommitFrame {
            tab_id: self.tab_id,
            display_tree,
            content_height,
            current_url: doc.url.clone(),
        });
        self.state.needs_render.set(false);
        Some(())
    }
    fn handle_click(&mut self, x: f32, y: f32) {
        enum ClickAction {
            Link {
                node: NodeId,
                url: Url,
            },
            Focus {
                node: NodeId,
            },
            Submit {
                button: NodeId,
                form: NodeId,
                url: Url,
                method: HttpMethod,
            },
            Element {
                node: NodeId,
            },
            ClearFocus,
        }
        let action = {
            let guard = self.state.document.borrow();
            let Some(doc) = guard.as_ref() else {
                return;
            };
            doc.layout
                .hit_test(x, y)
                .and_then(|hit| {
                    successors(Some(hit), |&cur| doc.dom.node(cur).parent)
                        .find_map(|id| {
                            let el = doc.dom.node(id).as_element()?;
                            match el.tag.as_str() {
                                "a" => {
                                    let href = el.attributes.get("href")?;
                                    let url = doc.url.resolve(href).ok()?;
                                    Some(ClickAction::Link { node: id, url })
                                }
                                "input" => Some(ClickAction::Focus { node: id }),
                                "button" => match build_form_submission(&doc.dom, &doc.url, id) {
                                    Some((form, url, method)) => Some(ClickAction::Submit {
                                        button: id,
                                        form,
                                        url,
                                        method,
                                    }),
                                    None => Some(ClickAction::Element { node: id }),
                                },
                                _ => None,
                            }
                        })
                        .or_else(|| {
                            successors(Some(hit), |&cur| doc.dom.node(cur).parent)
                                .find(|&id| doc.dom.node(id).as_element().is_some())
                                .map(|node| ClickAction::Element { node })
                        })
                })
                .unwrap_or(ClickAction::ClearFocus)
        };
        match action {
            ClickAction::Link { node, url } => {
                if self.dispatch_event(node, "click") {
                    self.navigate(url, HttpMethod::Get, true);
                }
            }
            ClickAction::Focus { node } => {
                if self.dispatch_event(node, "click")
                    && let Some(doc) = self.state.document.borrow_mut().as_mut()
                {
                    doc.focused_input = Some(node)
                }
            }
            ClickAction::Submit {
                button,
                form,
                url,
                method,
            } => {
                if self.dispatch_event(button, "click") && self.dispatch_event(form, "submit") {
                    self.navigate(url, method, true);
                }
            }
            ClickAction::Element { node } => {
                self.dispatch_event(node, "click");
                if let Some(doc) = self.state.document.borrow_mut().as_mut() {
                    doc.focused_input = None;
                }
            }
            ClickAction::ClearFocus => {
                if let Some(doc) = self.state.document.borrow_mut().as_mut() {
                    doc.focused_input = None;
                }
            }
        }
    }
    fn handle_key_input(&mut self, ch: char) -> Option<()> {
        (!ch.is_control()).then_some(())?;
        let input_id = self.state.document.borrow().as_ref()?.focused_input?;
        if !self.dispatch_event(input_id, "keydown") {
            return Some(());
        }
        let mut guard = self.state.document.borrow_mut();
        let el = guard.as_mut()?.dom.node_mut(input_id).as_element_mut()?;
        el.attributes.entry("value".into()).or_default().push(ch);
        drop(guard);
        self.render_and_commit();
        Some(())
    }
    fn handle_backspace(&mut self) -> Option<()> {
        let input_id = self.state.document.borrow().as_ref()?.focused_input?;
        if !self.dispatch_event(input_id, "keydown") {
            return Some(());
        }
        let mut guard = self.state.document.borrow_mut();
        let el = guard.as_mut()?.dom.node_mut(input_id).as_element_mut()?;
        el.attributes.get_mut("value")?.pop()?;
        drop(guard);
        self.render_and_commit();
        Some(())
    }
}

pub fn spawn_tab_thread<F>(
    tab_id: TabId,
    viewport_width: f32,
    net_tx: mpsc::Sender<NetRequest>,
    fonts: Arc<FontEngine>,
    emit: F,
) -> TabSender
where
    F: Fn(TabToUi) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<TabTask>();
    let tab_tx = tx.clone();
    thread::spawn(move || {
        let state = Rc::new(TabState {
            net_tx,
            tab_tx,
            scheduler: RefCell::new(TaskScheduler::default()),
            document: RefCell::new(None),
            needs_render: Cell::new(false),
        });
        let mut worker = TabWorker {
            tab_id,
            fonts,
            emit,
            viewport_width: viewport_width.max(1.0),
            history: Vec::new(),
            state,
            js: None,
        };
        loop {
            let wakeup = worker.state.scheduler.borrow().next_wakeup(Instant::now());
            match wakeup {
                None => match rx.recv() {
                    Ok(msg) => worker.state.scheduler.borrow_mut().enqueue(msg),
                    Err(_) => break,
                },
                Some(wait) if wait.is_zero() => {
                    while let Ok(msg) = rx.try_recv() {
                        worker.state.scheduler.borrow_mut().enqueue(msg);
                    }
                }
                Some(wait) => match rx.recv_timeout(wait) {
                    Ok(msg) => worker.state.scheduler.borrow_mut().enqueue(msg),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                },
            }
            let task = worker
                .state
                .scheduler
                .borrow_mut()
                .pop_ready(Instant::now());
            if let Some(task) = task {
                if !worker.handle(task) {
                    break;
                }
                worker.after_js();
            }
            if worker
                .state
                .scheduler
                .borrow_mut()
                .take_due_frame(Instant::now())
            {
                worker.run_frame();
            }
        }
    });
    TabSender(tx)
}

fn build_form_submission(
    dom: &DomTree,
    base_url: &Url,
    button_id: NodeId,
) -> Option<(NodeId, Url, HttpMethod)> {
    let form_id = successors(Some(button_id), |&cur| dom.node(cur).parent)
        .find(|&id| dom.node(id).as_element().is_some_and(|el| el.tag == "form"))?;
    let form = dom.node(form_id).as_element()?;
    let action = form.attributes.get("action").map_or("", String::as_str);
    let target_url = base_url.resolve(action).ok()?;
    let is_post = form
        .attributes
        .get("method")
        .is_some_and(|m| m.eq_ignore_ascii_case("post"));
    let encoded = dom
        .preorder_from(form_id)
        .into_iter()
        .filter_map(|id| {
            let el = dom.node(id).as_element()?;
            (el.tag == "input").then_some(())?;
            let name = el.attributes.get("name").filter(|n| !n.is_empty())?;
            let value = el.attributes.get("value").map_or("", String::as_str);
            Some(format!(
                "{}={}",
                percent_encode(name),
                percent_encode(value)
            ))
        })
        .collect::<Vec<_>>()
        .join("&");
    match is_post {
        true => Some((form_id, target_url, HttpMethod::Post(encoded))),
        false if encoded.is_empty() => Some((form_id, target_url, HttpMethod::Get)),
        false => Some((
            form_id,
            target_url.resolve(format!("?{encoded}").as_str()).ok()?,
            HttpMethod::Get,
        )),
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            b => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        time::Duration,
    };

    use super::*;
    use crate::{css::Color, net::spawn_network_thread, paint::DisplayCommand};

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        reader.read_line(&mut req_line).unwrap();
        let mut content_len = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut body).unwrap();
        }
        (
            req_line.trim().to_string(),
            String::from_utf8_lossy(&body).into_owned(),
        )
    }

    fn recv_commit(rx: &mpsc::Receiver<TabToUi>) -> (Url, DisplayTree) {
        match rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected CommitFrame from tab thread")
        {
            TabToUi::CommitFrame {
                current_url,
                display_tree,
                ..
            } => (current_url, display_tree),
            other => panic!("expected CommitFrame, got {other:?}"),
        }
    }

    #[test]
    fn percent_encodes_ascii_spaces_and_utf8_bytes() {
        assert_eq!(percent_encode("hello world"), "hello+world");
        assert_eq!(percent_encode("a-b_c.d~1"), "a-b_c.d~1");
        assert_eq!(percent_encode("中&a=1%"), "%E4%B8%AD%26a%3D1%25");
    }

    #[test]
    fn clicks_link_navigates_and_goes_back() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let (req_line, _) = read_http_request(&mut stream);
                let body = if req_line.starts_with("GET /next ") {
                    "<body><p>PageTwo</p></body>"
                } else {
                    "<body><a href=\"/next\">GoNext</a></body>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        let home_url = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
        tab_tx.send(UiToTab::LoadUrl(home_url.clone())).unwrap();
        let (url1, tree1) = recv_commit(&ui_rx);
        assert_eq!(url1, home_url);

        // 从提交的 DisplayTree 里取出 "GoNext" 文字坐标并点击
        let (lx, ly) = tree1
            .commands()
            .iter()
            .find_map(|cmd| match cmd {
                DisplayCommand::Text { x, y, text, .. } if text == "GoNext" => Some((*x, *y)),
                _ => None,
            })
            .expect("should paint link text");
        tab_tx
            .send(UiToTab::Click {
                x: lx + 2.0,
                y: ly + 2.0,
            })
            .unwrap();

        let (url2, tree2) = recv_commit(&ui_rx);
        assert_eq!(
            url2,
            Url::parse(&format!("http://127.0.0.1:{port}/next")).unwrap()
        );
        assert!(
            tree2
                .commands()
                .iter()
                .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "PageTwo"))
        );

        // 后退应重新加载首页
        tab_tx.send(UiToTab::GoBack).unwrap();
        let (url3, _) = recv_commit(&ui_rx);
        assert_eq!(url3, home_url);

        drop(tab_tx);
        server.join().unwrap();
    }

    #[test]
    fn types_in_input_backspaces_and_submits_post_form_with_hidden_field() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (post_tx, post_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let (req_line, req_body) = read_http_request(&mut stream);
                let body = if req_line.starts_with("POST /submit ") {
                    post_tx.send(req_body).unwrap();
                    "<body><p>Submitted</p></body>"
                } else {
                    "<body><form action=\"/submit\" method=\"post\">\
                     <p><input name=\"guest\"></p>\
                     <input name=\"nonce\" type=\"hidden\" value=\"tok99\" style=\"display: none\">\
                     <p><button>Send</button></p>\
                     </form></body>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        let form_url = Url::parse(&format!("http://127.0.0.1:{port}/form")).unwrap();
        tab_tx.send(UiToTab::LoadUrl(form_url)).unwrap();
        let (_, tree) = recv_commit(&ui_rx);

        // 两个可见控件：第一个 Outline 是 <input name="guest">，第二个是 <button>Send</button>
        let outlines: Vec<_> = tree
            .commands()
            .iter()
            .filter_map(|cmd| match cmd {
                DisplayCommand::Outline { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(outlines.len(), 2);

        // 聚焦输入框，输入 "hi rsx" -> 退格删掉 'x' -> 输入 't' -> 最终应为 "hi rst"
        tab_tx
            .send(UiToTab::Click {
                x: outlines[0].x + 5.0,
                y: outlines[0].y + 5.0,
            })
            .unwrap();
        for ch in "hi rsx".chars() {
            tab_tx.send(UiToTab::KeyInput(ch)).unwrap();
            recv_commit(&ui_rx);
        }
        tab_tx.send(UiToTab::Backspace).unwrap();
        recv_commit(&ui_rx);
        tab_tx.send(UiToTab::KeyInput('t')).unwrap();
        let (_, typed_tree) = recv_commit(&ui_rx);
        assert!(
            typed_tree
                .commands()
                .iter()
                .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "hi rst"))
        );

        // 点击提交按钮，验证 POST 正文包含编码后的用户输入和隐藏 nonce 字段
        tab_tx
            .send(UiToTab::Click {
                x: outlines[1].x + 5.0,
                y: outlines[1].y + 5.0,
            })
            .unwrap();
        let (submitted_url, _) = recv_commit(&ui_rx);
        assert_eq!(
            submitted_url,
            Url::parse(&format!("http://127.0.0.1:{port}/submit")).unwrap()
        );
        assert_eq!(
            post_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "guest=hi+rst&nonce=tok99"
        );

        drop(tab_tx);
        server.join().unwrap();
    }

    #[test]
    fn loads_same_origin_stylesheet_and_blocks_cross_origin_under_csp() {
        let origin_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = origin_a.local_addr().unwrap().port();
        let origin_b = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = origin_b.local_addr().unwrap().port();
        origin_b.set_nonblocking(true).unwrap();

        let server_a = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = origin_a.accept().unwrap();
                let (req_line, _) = read_http_request(&mut stream);
                let resp = if req_line.starts_with("GET /ok.css ") {
                    let css = "div { background-color: #00ff00; }";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{css}",
                        css.len()
                    )
                } else {
                    let html = format!(
                        "<head>\
                         <link rel=\"stylesheet\" href=\"/ok.css\">\
                         <link rel=\"stylesheet\" href=\"http://127.0.0.1:{port_b}/evil.css\">\
                         </head><body><div>hi</div></body>"
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len()
                    )
                };
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        tab_tx
            .send(UiToTab::LoadUrl(
                Url::parse(&format!("http://127.0.0.1:{port_a}/")).unwrap(),
            ))
            .unwrap();
        let (_, tree) = recv_commit(&ui_rx);

        // 同源样式表生效（绿色背景），跨源样式表被 CSP 拦截连 TCP 连接都没发
        assert!(tree.commands().iter().any(|c| matches!(
            c,
            DisplayCommand::Rect { color, .. } if *color == Color::rgb(0, 255, 0)
        )));
        assert!(origin_b.accept().is_err());

        drop(tab_tx);
        server_a.join().unwrap();
    }

    fn collect_texts(tree: &DisplayTree) -> Vec<String> {
        tree.commands()
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn runs_comment_js_prevents_overlong_submit_and_blocks_cross_origin_script_under_csp() {
        let origin_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = origin_a.local_addr().unwrap().port();
        let origin_b = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = origin_b.local_addr().unwrap().port();
        origin_b.set_nonblocking(true).unwrap();

        let (post_tx, post_rx) = mpsc::channel();
        let server_a = thread::spawn(move || {
            let comment_js = r#"
                var allow_submit = true;
                function lengthCheck() {
                  var input = document.querySelectorAll("input")[0];
                  var strong = document.querySelectorAll("strong")[0];
                  var value = input.getAttribute("value");
                  allow_submit = value.length <= 5;
                  strong.innerHTML = allow_submit ? "" : "Comment too long!";
                }
                document.querySelectorAll("input")[0].addEventListener("keydown", lengthCheck);
                document.querySelectorAll("form")[0].addEventListener("submit", function (e) {
                  if (!allow_submit) e.preventDefault();
                });
            "#;
            for _ in 0..3 {
                let (mut stream, _) = origin_a.accept().unwrap();
                let (req_line, body) = read_http_request(&mut stream);
                let resp = if req_line.starts_with("GET /comment.js ") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{comment_js}",
                        comment_js.len()
                    )
                } else if req_line.starts_with("POST /add ") {
                    post_tx.send(body).unwrap();
                    let html = "<body><p>Saved</p></body>";
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len()
                    )
                } else {
                    let html = format!(
                        "<body>\
                         <form action=\"/add\" method=\"post\">\
                         <p><input name=\"guest\"></p>\
                         <p><button>Sign</button></p>\
                         </form>\
                         <p><strong></strong></p>\
                         <script src=\"/comment.js\"></script>\
                         <script src=\"http://127.0.0.1:{port_b}/evil.js\"></script>\
                         </body>"
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len()
                    )
                };
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        tab_tx
            .send(UiToTab::LoadUrl(
                Url::parse(&format!("http://127.0.0.1:{port_a}/")).unwrap(),
            ))
            .unwrap();
        let (_, form_tree) = recv_commit(&ui_rx);
        // 跨源 <script> 被 CSP 拦截，连 TCP 连接都没建立
        assert!(origin_b.accept().is_err());

        let outlines: Vec<_> = form_tree
            .commands()
            .iter()
            .filter_map(|c| match c {
                DisplayCommand::Outline { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(outlines.len(), 2);

        // 聚焦输入框并键入 7 个字符（第 7 次 keydown 读到 6 > 5，触发提示并禁止提交）
        tab_tx
            .send(UiToTab::Click {
                x: outlines[0].x + 5.0,
                y: outlines[0].y + 5.0,
            })
            .unwrap();
        let mut last_tree = form_tree;
        for ch in "1234567".chars() {
            tab_tx.send(UiToTab::KeyInput(ch)).unwrap();
            last_tree = recv_commit(&ui_rx).1;
        }
        assert!(collect_texts(&last_tree).iter().any(|t| t == "Comment"));

        // 超长状态下点击提交，submit 被 e.preventDefault() 拦截，不发 POST
        tab_tx
            .send(UiToTab::Click {
                x: outlines[1].x + 5.0,
                y: outlines[1].y + 5.0,
            })
            .unwrap();
        assert!(post_rx.recv_timeout(Duration::from_millis(120)).is_err());

        // 退格删到 4 个字符（<= 5），再次触发 keydown 清除错误并放行提交
        for _ in 0..3 {
            tab_tx.send(UiToTab::Backspace).unwrap();
            last_tree = recv_commit(&ui_rx).1;
        }
        assert!(!collect_texts(&last_tree).iter().any(|t| t == "Comment"));

        tab_tx
            .send(UiToTab::Click {
                x: outlines[1].x + 5.0,
                y: outlines[1].y + 5.0,
            })
            .unwrap();
        let (submitted_url, saved_tree) = recv_commit(&ui_rx);
        assert_eq!(
            submitted_url,
            Url::parse(&format!("http://127.0.0.1:{port_a}/add")).unwrap()
        );
        assert!(collect_texts(&saved_tree).iter().any(|t| t == "Saved"));
        assert_eq!(
            post_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            "guest=1234"
        );

        drop(tab_tx);
        server_a.join().unwrap();
    }

    #[test]
    fn runs_microtasks_timers_raf_async_xhr_and_drops_stale_xhr_after_navigation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (slow_hit_tx, slow_hit_rx) = mpsc::channel();
        let (release_slow_tx, release_slow_rx) = mpsc::channel();

        let server = thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let (req_line, _) = read_http_request(&mut stream);
                let body = if req_line.starts_with("GET /page1 ") {
                    r#"<body>
                    <div id="log"></div>
                    <div id="status">init</div>
                    <script>
                      var out = [];
                      var logEl = document.querySelectorAll("div")[0];
                      var statusEl = document.querySelectorAll("div")[1];
                      function flush() { logEl.innerHTML = out.join("|"); }

                      setTimeout(function () { out.push("timer"); flush(); }, 0);
                      requestAnimationFrame(function () {
                        out.push("raf");
                        Promise.resolve().then(function () { out.push("raf_micro"); flush(); });
                      });
                      Promise.resolve().then(function () {
                        out.push("micro1");
                        queueMicrotask(function () { out.push("micro2"); flush(); });
                      });
                      out.push("sync");
                      flush();

                      var xhr = new XMLHttpRequest();
                      xhr.open("GET", "/slow", true);
                      xhr.onload = function () { statusEl.innerHTML = xhr.responseText; };
                      xhr.send();
                    </script>
                    </body>"#
                        .to_string()
                } else if req_line.starts_with("GET /slow ") {
                    slow_hit_tx.send(()).unwrap();
                    release_slow_rx.recv().unwrap();
                    "STALE_XHR".to_string()
                } else if req_line.starts_with("GET /page2 ") {
                    r#"<body>
                    <div id="status">fresh</div>
                    <script>
                      var statusEl = document.querySelectorAll("div")[0];
                      var xhr = new XMLHttpRequest();
                      xhr.open("GET", "/fast", true);
                      xhr.onload = function () { statusEl.innerHTML = xhr.responseText; };
                      xhr.send();
                    </script>
                    </body>"#
                        .to_string()
                } else {
                    "FRESH_XHR".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        tab_tx
            .send(UiToTab::LoadUrl(
                Url::parse(&format!("http://127.0.0.1:{port}/page1")).unwrap(),
            ))
            .unwrap();

        // 首帧已包含同步代码与 Promise + queueMicrotask 微任务
        let (_, first_tree) = recv_commit(&ui_rx);
        assert!(
            collect_texts(&first_tree)
                .iter()
                .any(|t| t == "sync|micro1|micro2")
        );

        // 等待 setTimeout(0) 和 16ms rAF（含 rAF 内微任务）相继提交
        let mut saw_raf = false;
        for _ in 0..4 {
            let (_, tree) = recv_commit(&ui_rx);
            if collect_texts(&tree)
                .iter()
                .any(|t| t == "sync|micro1|micro2|timer|raf|raf_micro")
            {
                saw_raf = true;
                break;
            }
        }
        assert!(saw_raf, "expected timer -> raf -> raf_micro frame commit");

        // 确认慢 XHR 正在路上，此时切换到 /page2，再放行慢 XHR
        slow_hit_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        tab_tx
            .send(UiToTab::LoadUrl(
                Url::parse(&format!("http://127.0.0.1:{port}/page2")).unwrap(),
            ))
            .unwrap();
        release_slow_tx.send(()).unwrap();

        // /page2 应先渲染 fresh，再由 /fast 异步 XHR 更新为 FRESH_XHR，绝不出现 STALE_XHR
        let mut saw_fresh_xhr = false;
        for _ in 0..4 {
            let (url, tree) = recv_commit(&ui_rx);
            let texts = collect_texts(&tree);
            assert!(
                !texts.iter().any(|t| t == "STALE_XHR"),
                "stale XHR from page1 leaked into {url:?}"
            );
            if url == Url::parse(&format!("http://127.0.0.1:{port}/page2")).unwrap()
                && texts.iter().any(|t| t == "FRESH_XHR")
            {
                saw_fresh_xhr = true;
                break;
            }
        }
        assert!(saw_fresh_xhr);

        drop(tab_tx);
        server.join().unwrap();
    }

    #[test]
    fn blocks_cross_origin_xhr_and_exposes_js_error() {
        let origin_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_a = origin_a.local_addr().unwrap().port();
        let origin_b = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = origin_b.local_addr().unwrap().port();
        origin_b.set_nonblocking(true).unwrap();

        let server_a = thread::spawn(move || {
            let (mut stream, _) = origin_a.accept().unwrap();
            let _ = read_http_request(&mut stream);
            let html = format!(
                "<body><p>ok</p><script>\
                 try {{\
                   var x = new XMLHttpRequest();\
                   x.open('GET', 'http://127.0.0.1:{port_b}/secret', true);\
                   x.send();\
                 }} catch (e) {{\
                   document.querySelectorAll('p')[0].innerHTML = 'XHR_BLOCKED';\
                 }}\
                 </script></body>"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let net_tx = spawn_network_thread();
        let fonts = Arc::new(FontEngine::load_system().unwrap());
        let (ui_tx, ui_rx) = mpsc::channel();
        let tab_tx = spawn_tab_thread(TabId(0), 600.0, net_tx, fonts, move |msg| {
            let _ = ui_tx.send(msg);
        });

        tab_tx
            .send(UiToTab::LoadUrl(
                Url::parse(&format!("http://127.0.0.1:{port_a}/")).unwrap(),
            ))
            .unwrap();
        let (_, tree) = recv_commit(&ui_rx);
        assert!(collect_texts(&tree).iter().any(|t| t == "XHR_BLOCKED"));
        assert!(origin_b.accept().is_err());

        drop(tab_tx);
        server_a.join().unwrap();
    }
}
