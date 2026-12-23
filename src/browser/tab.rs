use std::{
    fmt::Write,
    iter::successors,
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};

use crate::{
    browser::protocol::{TabId, TabToUi, UiToTab},
    css::{StyledTree, Stylesheet},
    dom::{DomTree, NodeId},
    layout::LayoutTree,
    net::{CspPolicy, HttpError, HttpMethod, HttpResponse, NetRequest, Url},
    paint::DisplayTree,
    renderer::FontEngine,
    scheduler::TaskScheduler,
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
    scheduler: TaskScheduler<UiToTab>,
    document: Option<Document>,
}

impl<F: Fn(TabToUi)> TabWorker<F> {
    fn handle(&mut self, msg: UiToTab) {
        match msg {
            UiToTab::LoadUrl(url) => {
                self.navigate(url, HttpMethod::Get, true);
            }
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
            UiToTab::KeyInput(ch) => {
                self.handle_key_input(ch);
            }
            UiToTab::Backspace => {
                self.handle_backspace();
            }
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
    fn navigate(&mut self, url: Url, method: HttpMethod, push_history: bool) -> Option<()> {
        let top_level_origin = self
            .document
            .as_ref()
            .and_then(|document| document.url.origin());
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
        if push_history {
            self.history.push(final_url.clone());
        }
        self.scheduler.advance_navigation();
        self.document = Some(Document {
            url: final_url,
            dom,
            sheets,
            layout: LayoutTree::new(),
            csp,
            focused_input: None,
        });
        self.render_and_commit();
        Some(())
    }
    fn render_and_commit(&mut self) -> Option<()> {
        let document = self.document.as_mut()?;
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
        Some(())
    }
    fn handle_click(&mut self, x: f32, y: f32) {
        enum ClickAction {
            Navigate(Url, HttpMethod),
            Focus(Option<NodeId>),
        }
        let action = {
            let Some(document) = self.document.as_ref() else {
                return;
            };
            document
                .layout
                .hit_test(x, y)
                .and_then(|hit| {
                    successors(Some(hit), |&cur| document.dom.node(cur).parent).find_map(|id| {
                        let el = document.dom.node(id).as_element()?;
                        match el.tag.as_str() {
                            "a" => {
                                let href = el.attributes.get("href")?;
                                let target = document.url.resolve(href).ok()?;
                                Some(ClickAction::Navigate(target, HttpMethod::Get))
                            }
                            "input" => Some(ClickAction::Focus(Some(id))),
                            "button" => {
                                let (target, method) =
                                    build_form_submission(&document.dom, &document.url, id)?;
                                Some(ClickAction::Navigate(target, method))
                            }
                            _ => None,
                        }
                    })
                })
                .unwrap_or(ClickAction::Focus(None))
        };
        match action {
            ClickAction::Navigate(url, method) => {
                self.navigate(url, method, true);
            }
            ClickAction::Focus(input_id) => {
                if let Some(document) = self.document.as_mut() {
                    document.focused_input = input_id;
                }
            }
        };
    }
    fn handle_key_input(&mut self, ch: char) -> Option<()> {
        (!ch.is_control()).then_some(())?;
        let document = self.document.as_mut()?;
        let input_id = document.focused_input?;
        let el = document.dom.node_mut(input_id).as_element_mut()?;
        el.attributes.entry("value".into()).or_default().push(ch);
        self.render_and_commit();
        Some(())
    }
    fn handle_backspace(&mut self) -> Option<()> {
        let document = self.document.as_mut()?;
        let input_id = document.focused_input?;
        let el = document.dom.node_mut(input_id).as_element_mut()?;
        el.attributes.get_mut("value")?.pop()?;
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
            scheduler: TaskScheduler::default(),
            document: None,
        };
        loop {
            match worker.scheduler.next_wakeup(Instant::now()) {
                None => match rx.recv() {
                    Ok(msg) => worker.scheduler.enqueue(msg),
                    Err(_) => break,
                },
                Some(wait) if wait.is_zero() => {
                    while let Ok(msg) = rx.try_recv() {
                        worker.scheduler.enqueue(msg);
                    }
                }
                Some(wait) => match rx.recv_timeout(wait) {
                    Ok(msg) => worker.scheduler.enqueue(msg),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                },
            }
            if let Some(task) = worker.scheduler.pop_ready(Instant::now()) {
                worker.handle(task)
            }
            if worker.scheduler.take_due_frame(Instant::now()) {
                worker.render_and_commit();
            }
        }
    });
    tx
}

fn build_form_submission(
    dom: &DomTree,
    base_url: &Url,
    button_id: NodeId,
) -> Option<(Url, HttpMethod)> {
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
        true => Some((target_url, HttpMethod::Post(encoded))),
        false if encoded.is_empty() => Some((target_url, HttpMethod::Get)),
        false => Some((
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
}
