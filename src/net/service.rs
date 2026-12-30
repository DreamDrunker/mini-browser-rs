use std::{sync::mpsc, thread};

use crate::net::{HttpError, HttpMethod, HttpResponse, Url, cache::HttpCache, cookie::CookieJar};

const MAX_REDIRECTS: usize = 10;

pub struct NetRequest {
    pub url: Url,
    pub method: HttpMethod,
    pub top_level_origin: Option<String>,
    pub on_done: Box<dyn FnOnce(Result<HttpResponse, HttpError>) + Send>,
}

pub fn spawn_network_thread() -> mpsc::Sender<NetRequest> {
    let (tx, rx) = mpsc::channel::<NetRequest>();

    thread::spawn(move || {
        let mut service = NetworkService::new();
        for req in rx {
            let result = service.handle(req.url, req.method, req.top_level_origin.as_deref());
            (req.on_done)(result);
        }
    });

    tx
}

#[derive(Default)]
struct NetworkService {
    cookies: CookieJar,
    cache: HttpCache,
}
impl NetworkService {
    fn new() -> Self {
        Self::default()
    }
    fn handle(
        &mut self,
        url: Url,
        method: HttpMethod,
        top_level_origin: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        let mut current_url = url;
        let mut current_method = method;

        for _ in 0..=MAX_REDIRECTS {
            if let Some(cached) = self.cache.get(&current_url, &current_method) {
                return Ok(cached);
            }
            let cookie_header =
                self.cookies
                    .header_for(&current_url, &current_method, top_level_origin);
            let response =
                HttpResponse::send_once(&current_url, &current_method, cookie_header.as_deref())?;
            self.cookies
                .store_from_headers(&current_url, response.header_all("set-cookie"));
            self.cache.store(&current_method, &response);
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
                on_done: Box::new(move |res| {
                    let _ = reply_tx.send(res);
                }),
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
        let res = send_and_recv(
            &net_tx,
            start_url.clone(),
            HttpMethod::Get,
            start_url.origin(),
        )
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
        let err = send_and_recv(
            &net_tx,
            loop_url.clone(),
            HttpMethod::Get,
            loop_url.origin(),
        )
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

    /// 端到端验证 PRG 登录与跨站 CSRF 防御：
    /// 1. POST /login 返回 302 + Set-Cookie，网络线程在跳往 GET /home 时立刻自动携带该 Cookie；
    /// 2. 登录成功后，来自恶意站点的跨站 POST /transfer 被 SameSite=Lax 剥离 Cookie，而跨站 GET 放行。
    #[test]
    fn carries_set_cookie_across_redirect_and_blocks_cross_site_post_csrf() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            // 第 1 跳：POST /login -> 下发 302 + Set-Cookie（保留大小写，默认 SameSite=Lax）
            let (mut s1, _) = listener.accept().unwrap();
            let mut b1 = [0u8; 1024];
            let n1 = s1.read(&mut b1).unwrap();
            assert!(
                std::str::from_utf8(&b1[..n1])
                    .unwrap()
                    .starts_with("POST /login HTTP/1.1")
            );
            s1.write_all(
                b"HTTP/1.1 302 Found\r\n\
                Location: /home\r\n\
                Set-Cookie: sid=AbC123; SameSite=Lax\r\n\r\n",
            )
            .unwrap();
            drop(s1);

            // 第 2 跳：重定向到 GET /home -> 必须立刻带上刚刚种下的 Cookie: sid=AbC123
            let (mut s2, _) = listener.accept().unwrap();
            let mut b2 = [0u8; 1024];
            let n2 = s2.read(&mut b2).unwrap();
            let req2 = std::str::from_utf8(&b2[..n2]).unwrap();
            assert!(req2.starts_with("GET /home HTTP/1.1"));
            assert!(req2.contains("Cookie: sid=AbC123\r\n"));
            s2.write_all(b"HTTP/1.1 200 OK\r\n\r\nwelcome").unwrap();
            drop(s2);

            // 第 3 次请求：来自 evil.com 的跨站 POST /transfer -> 绝对不能带 Cookie
            let (mut s3, _) = listener.accept().unwrap();
            let mut b3 = [0u8; 1024];
            let n3 = s3.read(&mut b3).unwrap();
            let req3 = std::str::from_utf8(&b3[..n3]).unwrap();
            assert!(req3.starts_with("POST /transfer HTTP/1.1"));
            assert!(!req3.contains("Cookie:"));
            s3.write_all(b"HTTP/1.1 401 Unauthorized\r\n\r\nblocked")
                .unwrap();
            drop(s3);

            // 第 4 次请求：来自 evil.com 的跨站 GET /home -> SameSite=Lax 允许携带
            let (mut s4, _) = listener.accept().unwrap();
            let mut b4 = [0u8; 1024];
            let n4 = s4.read(&mut b4).unwrap();
            let req4 = std::str::from_utf8(&b4[..n4]).unwrap();
            assert!(req4.starts_with("GET /home HTTP/1.1"));
            assert!(req4.contains("Cookie: sid=AbC123\r\n"));
            s4.write_all(b"HTTP/1.1 200 OK\r\n\r\nwelcome-again")
                .unwrap();
        });

        let net_tx = spawn_network_thread();

        // 1. 正常同站登录（POST -> 302 -> GET）
        let login_url = Url::parse(&format!("http://127.0.0.1:{port}/login")).unwrap();
        let login_res = send_and_recv(
            &net_tx,
            login_url.clone(),
            HttpMethod::Post("user=alice".into()),
            login_url.origin(),
        )
        .unwrap();
        assert_eq!(login_res.status, 200);
        assert_eq!(login_res.body, "welcome");

        // 2. 跨站 POST 转账（CSRF 攻击）：Cookie 被剥离
        let transfer_url = Url::parse(&format!("http://127.0.0.1:{port}/transfer")).unwrap();
        let csrf_res = send_and_recv(
            &net_tx,
            transfer_url,
            HttpMethod::Post("to=evil".into()),
            Some("http://evil.com:80".into()),
        )
        .unwrap();
        assert_eq!(csrf_res.status, 401);
        assert_eq!(csrf_res.body, "blocked");

        // 3. 跨站 GET 外链：SameSite=Lax 放行 Cookie
        let home_url = Url::parse(&format!("http://127.0.0.1:{port}/home")).unwrap();
        let link_res = send_and_recv(
            &net_tx,
            home_url,
            HttpMethod::Get,
            Some("http://evil.com:80".into()),
        )
        .unwrap();
        assert_eq!(link_res.status, 200);
        assert_eq!(link_res.body, "welcome-again");

        server.join().unwrap();
    }

    /// 端到端验证 HTTP 缓存命中与 CSP 响应头保留：
    /// 1. 带 max-age=60 的 GET /doc 连续请求两次仅建立 1 次 TCP 连接，且保留 Content-Security-Policy；
    /// 2. 带 no-store 的 GET /secret 每次请求都穿透到服务端获取最新内容。
    #[test]
    fn serves_cached_get_without_network_hit_and_preserves_csp_header() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            // 连接 1：首次 GET /doc，返回可缓存 200 响应 + CSP 头
            let (mut s1, _) = listener.accept().unwrap();
            let mut b1 = [0u8; 1024];
            let n1 = s1.read(&mut b1).unwrap();
            assert!(
                std::str::from_utf8(&b1[..n1])
                    .unwrap()
                    .starts_with("GET /doc HTTP/1.1")
            );
            s1.write_all(
                b"HTTP/1.1 200 OK\r\n\
                Cache-Control: public, max-age=60\r\n\
                Content-Security-Policy: default-src 'self'\r\n\r\n\
                cached-v1",
            )
            .unwrap();
            drop(s1);

            // 连接 2：第一次 GET /secret（若第二次 GET /doc 误打到网络会立刻在此断言失败）
            let (mut s2, _) = listener.accept().unwrap();
            let mut b2 = [0u8; 1024];
            let n2 = s2.read(&mut b2).unwrap();
            assert!(
                std::str::from_utf8(&b2[..n2])
                    .unwrap()
                    .starts_with("GET /secret HTTP/1.1")
            );
            s2.write_all(
                b"HTTP/1.1 200 OK\r\n\
                Cache-Control: no-store, max-age=60\r\n\r\n\
                secret-v1",
            )
            .unwrap();
            drop(s2);

            // 连接 3：第二次 GET /secret，no-store 禁止缓存，必须再次请求服务端
            let (mut s3, _) = listener.accept().unwrap();
            let mut b3 = [0u8; 1024];
            let n3 = s3.read(&mut b3).unwrap();
            assert!(
                std::str::from_utf8(&b3[..n3])
                    .unwrap()
                    .starts_with("GET /secret HTTP/1.1")
            );
            s3.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\n\r\nsecret-v2")
                .unwrap();
        });

        let net_tx = spawn_network_thread();

        let doc_url = Url::parse(&format!("http://127.0.0.1:{port}/doc")).unwrap();
        let doc1 =
            send_and_recv(&net_tx, doc_url.clone(), HttpMethod::Get, doc_url.origin()).unwrap();
        let doc2 =
            send_and_recv(&net_tx, doc_url.clone(), HttpMethod::Get, doc_url.origin()).unwrap();
        assert_eq!(doc1.body, "cached-v1");
        assert_eq!(doc2.body, "cached-v1");
        assert_eq!(
            doc2.header("content-security-policy"),
            Some("default-src 'self'")
        );

        let secret_url = Url::parse(&format!("http://127.0.0.1:{port}/secret")).unwrap();
        let sec1 = send_and_recv(
            &net_tx,
            secret_url.clone(),
            HttpMethod::Get,
            secret_url.origin(),
        )
        .unwrap();
        let sec2 = send_and_recv(
            &net_tx,
            secret_url.clone(),
            HttpMethod::Get,
            secret_url.origin(),
        )
        .unwrap();
        assert_eq!(sec1.body, "secret-v1");
        assert_eq!(sec2.body, "secret-v2");

        server.join().unwrap();
    }

    /// 端到端验证 PRG（POST -> 302 -> GET）场景下的缓存失效：
    /// 已缓存的 GET /posts 在提交 POST /posts -> 302 /posts 后旧缓存立刻失效，
    /// 跳转后的 GET /posts 必须回源拉取最新正文并刷新缓存。
    #[test]
    fn invalidates_cache_on_post_redirect_get() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            // 连接 1：首次 GET /posts，写入缓存 count=1
            let (mut s1, _) = listener.accept().unwrap();
            let mut b1 = [0u8; 1024];
            let n1 = s1.read(&mut b1).unwrap();
            assert!(
                std::str::from_utf8(&b1[..n1])
                    .unwrap()
                    .starts_with("GET /posts HTTP/1.1")
            );
            s1.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\n\r\ncount=1")
                .unwrap();
            drop(s1);

            // 连接 2：POST /posts 返回 302 -> /posts，应在跳转前触发旧缓存失效
            let (mut s2, _) = listener.accept().unwrap();
            let mut b2 = [0u8; 1024];
            let n2 = s2.read(&mut b2).unwrap();
            assert!(
                std::str::from_utf8(&b2[..n2])
                    .unwrap()
                    .starts_with("POST /posts HTTP/1.1")
            );
            s2.write_all(b"HTTP/1.1 302 Found\r\nLocation: /posts\r\n\r\n")
                .unwrap();
            drop(s2);

            // 连接 3：重定向后的 GET /posts 回源获取最新数据 count=2
            let (mut s3, _) = listener.accept().unwrap();
            let mut b3 = [0u8; 1024];
            let n3 = s3.read(&mut b3).unwrap();
            assert!(
                std::str::from_utf8(&b3[..n3])
                    .unwrap()
                    .starts_with("GET /posts HTTP/1.1")
            );
            s3.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: max-age=60\r\n\r\ncount=2")
                .unwrap();
        });

        let net_tx = spawn_network_thread();
        let posts_url = Url::parse(&format!("http://127.0.0.1:{port}/posts")).unwrap();

        // 1. 首次拉取入缓存，第二次直接命中缓存 count=1
        let r1 = send_and_recv(
            &net_tx,
            posts_url.clone(),
            HttpMethod::Get,
            posts_url.origin(),
        )
        .unwrap();
        let r2 = send_and_recv(
            &net_tx,
            posts_url.clone(),
            HttpMethod::Get,
            posts_url.origin(),
        )
        .unwrap();
        assert_eq!(r1.body, "count=1");
        assert_eq!(r2.body, "count=1");

        // 2. 提交 POST /posts -> 302 /posts -> GET /posts，必须看到新数据 count=2
        let r3 = send_and_recv(
            &net_tx,
            posts_url.clone(),
            HttpMethod::Post("title=new".into()),
            posts_url.origin(),
        )
        .unwrap();
        assert_eq!(r3.body, "count=2");

        // 3. 再次 GET /posts 命中刷新后的缓存 count=2（不再发网络请求）
        let r4 = send_and_recv(
            &net_tx,
            posts_url.clone(),
            HttpMethod::Get,
            posts_url.origin(),
        )
        .unwrap();
        assert_eq!(r4.body, "count=2");

        server.join().unwrap();
    }
}
