use std::{sync::mpsc, thread};

use crate::net::{HttpError, HttpMethod, HttpResponse, Url};

const MAX_REDIRECTS: usize = 10;

pub struct NetRequest {
    pub url: Url,
    pub method: HttpMethod,
    pub top_level_origin: Option<String>,
    pub reply_to: mpsc::Sender<Result<HttpResponse, HttpError>>,
}

pub fn spawn_network_thread() -> mpsc::Sender<NetRequest> {
    let (tx, rx) = mpsc::channel::<NetRequest>();

    thread::spawn(move || {
        let mut service = NetworkService::new();
        for req in rx {
            let reply_to = req.reply_to;
            let result = service.handle(req.url, req.method, req.top_level_origin.as_deref());
            let _ = reply_to.send(result);
        }
    });

    tx
}

struct NetworkService {}
impl NetworkService {
    fn new() -> Self {
        Self {}
    }
    fn handle(
        &mut self,
        url: Url,
        method: HttpMethod,
        _top_level_origin: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        let mut current_url = url;
        let mut current_method = method;

        for _ in 0..=MAX_REDIRECTS {
            let response = HttpResponse::send_once(&current_url, &current_method, None)?;
            if matches!(response.status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = response.header("location")
            {
                current_url = current_url.resolve(location)?;
                if matches!(response.status, 301 | 302 | 303)
                    && matches!(current_method, HttpMethod::Post(_))
                {
                    current_method = HttpMethod::Get;
                }
                continue;
            }
            return Ok(response);
        }

        Err(HttpError::TooManyRedirects(MAX_REDIRECTS))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;

    /// 辅助方法：通过常驻网络线程通道发送单条请求并等待回邮响应。
    fn send_and_recv(
        net_tx: &mpsc::Sender<NetRequest>,
        url: Url,
        method: HttpMethod,
        top_level_origin: Option<String>,
    ) -> Result<HttpResponse, HttpError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        net_tx
            .send(NetRequest {
                url,
                method,
                top_level_origin,
                reply_to: reply_tx,
            })
            .unwrap();
        reply_rx.recv().unwrap()
    }

    /// 验证 302 相对路径重定向：网络线程自动跟随跳转、保留路径大小写并更新 final_url。
    #[test]
    fn follows_http_redirects_and_updates_final_url() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            let (mut stream1, _) = listener.accept().unwrap();
            let mut req1 = [0u8; 1024];
            let n1 = stream1.read(&mut req1).unwrap();
            assert!(
                std::str::from_utf8(&req1[..n1])
                    .unwrap()
                    .starts_with("GET /start HTTP/1.1")
            );
            stream1
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /FinalPage\r\nContent-Length: 0\r\n\r\n",
                )
                .unwrap();
            drop(stream1);

            let (mut stream2, _) = listener.accept().unwrap();
            let mut req2 = [0u8; 1024];
            let n2 = stream2.read(&mut req2).unwrap();
            assert!(
                std::str::from_utf8(&req2[..n2])
                    .unwrap()
                    .starts_with("GET /FinalPage HTTP/1.1")
            );
            stream2
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<h1>Arrived</h1>")
                .unwrap();
        });

        let net_tx = spawn_network_thread();
        let start_url = Url::parse(&format!("http://127.0.0.1:{port}/start")).unwrap();
        let res = send_and_recv(&net_tx, start_url.clone(), HttpMethod::Get, start_url.origin())
            .unwrap();
        server.join().unwrap();

        assert_eq!(res.status, 200);
        assert_eq!(res.body, "<h1>Arrived</h1>");
        assert_eq!(
            res.final_url.to_string(),
            format!("http://127.0.0.1:{port}/FinalPage")
        );
    }

    /// 验证无限重定向保护：超过 MAX_REDIRECTS 上限时返回 TooManyRedirects。
    #[test]
    fn rejects_redirect_loops_beyond_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            for _ in 0..=MAX_REDIRECTS {
                let (mut stream, _) = listener.accept().unwrap();
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                stream
                    .write_all(b"HTTP/1.1 302 Found\r\nLocation: /loop\r\n\r\n")
                    .unwrap();
            }
        });

        let net_tx = spawn_network_thread();
        let loop_url = Url::parse(&format!("http://127.0.0.1:{port}/loop")).unwrap();
        let err = send_and_recv(&net_tx, loop_url.clone(), HttpMethod::Get, loop_url.origin())
            .unwrap_err();
        server.join().unwrap();

        assert!(matches!(err, HttpError::TooManyRedirects(MAX_REDIRECTS)));
    }

    /// 验证 PRG 与临时重定向语义：302 将 POST 降级为 GET 并丢弃正文；307 严格保留 POST 与正文。
    #[test]
    fn rewrites_post_to_get_on_302_and_preserves_post_on_307() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            // 用例 1：POST /login -> 302 /home -> 下一跳必须是 GET 且不含原表单正文
            let (mut s1, _) = listener.accept().unwrap();
            let mut b1 = [0u8; 1024];
            let n1 = s1.read(&mut b1).unwrap();
            let req1 = std::str::from_utf8(&b1[..n1]).unwrap();
            assert!(req1.starts_with("POST /login HTTP/1.1"));
            assert!(req1.ends_with("\r\n\r\nuser=alice"));
            s1.write_all(b"HTTP/1.1 302 Found\r\nLocation: /home\r\n\r\n")
                .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let mut b2 = [0u8; 1024];
            let n2 = s2.read(&mut b2).unwrap();
            let req2 = std::str::from_utf8(&b2[..n2]).unwrap();
            assert!(req2.starts_with("GET /home HTTP/1.1"));
            assert!(!req2.contains("user=alice"));
            s2.write_all(b"HTTP/1.1 200 OK\r\n\r\nhome-page").unwrap();
            drop(s2);

            // 用例 2：POST /submit -> 307 /submit-v2 -> 下一跳必须保持 POST 与原正文
            let (mut s3, _) = listener.accept().unwrap();
            let mut b3 = [0u8; 1024];
            let n3 = s3.read(&mut b3).unwrap();
            assert!(
                std::str::from_utf8(&b3[..n3])
                    .unwrap()
                    .starts_with("POST /submit HTTP/1.1")
            );
            s3.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /submit-v2\r\n\r\n")
                .unwrap();
            drop(s3);

            let (mut s4, _) = listener.accept().unwrap();
            let mut b4 = [0u8; 1024];
            let n4 = s4.read(&mut b4).unwrap();
            let req4 = std::str::from_utf8(&b4[..n4]).unwrap();
            assert!(req4.starts_with("POST /submit-v2 HTTP/1.1"));
            assert!(req4.ends_with("\r\n\r\namount=100"));
            s4.write_all(b"HTTP/1.1 200 OK\r\n\r\nsubmitted").unwrap();
        });

        let net_tx = spawn_network_thread();

        let login_url = Url::parse(&format!("http://127.0.0.1:{port}/login")).unwrap();
        let res1 = send_and_recv(
            &net_tx,
            login_url.clone(),
            HttpMethod::Post("user=alice".into()),
            login_url.origin(),
        )
        .unwrap();
        assert_eq!(res1.body, "home-page");

        let submit_url = Url::parse(&format!("http://127.0.0.1:{port}/submit")).unwrap();
        let res2 = send_and_recv(
            &net_tx,
            submit_url.clone(),
            HttpMethod::Post("amount=100".into()),
            submit_url.origin(),
        )
        .unwrap();
        assert_eq!(res2.body, "submitted");

        server.join().unwrap();
    }

    /// 验证多 Tab 并发共享同一网络线程：各线程克隆 net_tx 并通过专属 reply_to 准确收回各自响应。
    #[test]
    fn handles_concurrent_requests_from_multiple_tabs_without_mixing_replies() {
        let net_tx = spawn_network_thread();

        let tx_a = net_tx.clone();
        let tab_a = thread::spawn(move || {
            let url = Url::parse("data:text/html,<p>Tab-A</p>").unwrap();
            send_and_recv(&tx_a, url, HttpMethod::Get, None).unwrap()
        });

        let tx_b = net_tx.clone();
        let tab_b = thread::spawn(move || {
            let url = Url::parse("data:text/html,<p>Tab-B</p>").unwrap();
            send_and_recv(&tx_b, url, HttpMethod::Get, None).unwrap()
        });

        assert_eq!(tab_a.join().unwrap().body, "<p>Tab-A</p>");
        assert_eq!(tab_b.join().unwrap().body, "<p>Tab-B</p>");
    }
}
