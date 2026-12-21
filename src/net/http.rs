use std::{
    collections::HashMap,
    fmt, fs,
    io::{self, BufRead, Cursor, Read, Write},
    net::TcpStream,
    sync::{Arc, LazyLock},
    time::Duration,
};

use flate2::read::GzDecoder;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};

use crate::net::{HttpScheme, Url, UrlError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HashMap<String, Vec<String>>,
    pub body: String,
    pub final_url: Url,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .and_then(|values| values.first())
            .map(String::as_str)
    }
    pub fn header_all(&self, name: &str) -> &[String] {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map_or(&[], Vec::as_slice)
    }
}

#[derive(Debug)]
pub enum HttpError {
    Io(io::Error),
    InvalidUrl(UrlError),
    Tls(String),
    MalformedResponse(String),
    TooManyRedirects(usize),
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidUrl(err) => write!(f, "invalid URL: {err}"),
            Self::Tls(msg) => write!(f, "TLS error: {msg}"),
            Self::MalformedResponse(msg) => write!(f, "malformed HTTP response: {msg}"),
            Self::TooManyRedirects(limit) => write!(f, "too many redirects (limit: {limit})"),
        }
    }
}
impl std::error::Error for HttpError {}

impl From<io::Error> for HttpError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
impl From<UrlError> for HttpError {
    fn from(value: UrlError) -> Self {
        Self::InvalidUrl(value)
    }
}

impl HttpResponse {
    pub(super) fn send_once(
        url: &Url,
        method: &HttpMethod,
        cookie: Option<&str>,
    ) -> Result<Self, HttpError> {
        match url {
            Url::File(path) => {
                let body = fs::read_to_string(path)?;
                Ok(Self {
                    status: 200,
                    headers: HashMap::new(),
                    body,
                    final_url: url.clone(),
                })
            }
            Url::Data { media_type, body } => {
                let mut headers = HashMap::new();
                headers.insert("content-type".into(), vec![media_type.clone()]);
                Ok(Self {
                    status: 200,
                    headers,
                    body: body.clone(),
                    final_url: url.clone(),
                })
            }
            Url::About(_) => Ok(Self {
                status: 200,
                headers: HashMap::new(),
                body: String::new(),
                final_url: url.clone(),
            }),
            Url::Http {
                scheme,
                host,
                port,
                path,
            } => {
                let raw = send_http_request(*scheme, host, *port, path, method, cookie)?;
                Self::from_raw_bytes(&raw, url.clone())
            }
        }
    }
    fn from_raw_bytes(raw: &[u8], final_url: Url) -> Result<Self, HttpError> {
        let Some(split_pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Err(HttpError::MalformedResponse(
                "missing header/body separator".into(),
            ));
        };
        let head_bytes = &raw[..split_pos];
        let raw_body = &raw[split_pos + 4..];

        let (status, headers) = parse_head(head_bytes)?;

        let is_chunked = headers.get("transfer-encoding").is_some_and(|values| {
            values
                .iter()
                .any(|value| value.to_ascii_lowercase().contains("chunked"))
        });
        let body_bytes = match is_chunked {
            true => decode_chunked(raw_body)?,
            false => raw_body.to_vec(),
        };
        let is_gzip = headers.get("content-encoding").is_some_and(|values| {
            values
                .iter()
                .any(|value| value.to_ascii_lowercase().contains("gzip"))
        });
        let plain_bytes = match is_gzip && !body_bytes.is_empty() {
            true => {
                let mut decoder = GzDecoder::new(body_bytes.as_slice());
                let mut out = Vec::new();
                decoder.read_to_end(&mut out)?;
                out
            }
            false => body_bytes,
        };
        let body = String::from_utf8_lossy(&plain_bytes).into_owned();
        Ok(Self {
            status,
            headers,
            body,
            final_url,
        })
    }
}

const IO_TIMEOUT: Duration = Duration::from_secs(15);
static TLS_CONFIG: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    let mut root_store = RootCertStore::empty();
    root_store.extend(
        webpki_roots::TLS_SERVER_ROOTS
            .iter()
            .map(|root| root.clone()),
    );
    let config = ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Arc::new(config)
});

fn build_request(
    scheme: HttpScheme,
    host: &str,
    port: u16,
    path: &str,
    method: &HttpMethod,
    cookie: Option<&str>,
) -> String {
    let host_header = match port == scheme.default_port() {
        true => host.to_string(),
        false => format!("{host}:{port}"),
    };
    let (verb, post_body) = match method {
        HttpMethod::Get => ("GET", None),
        HttpMethod::Post(body) => ("POST", Some(body.as_str())),
    };
    let head = [
        Some(format!("{verb} {path} HTTP/1.1")),
        Some(format!("Host: {host_header}")),
        Some("User-Agent: mini-browser-rs/0.1".into()),
        Some("Accept-Encoding: gzip".into()),
        Some("Connection: close".into()),
        cookie.map(|value| format!("Cookie: {value}")),
        post_body.map(|_| "Content-Type: application/x-www-form-urlencoded".into()),
        post_body.map(|body| format!("Content-Length: {}", body.len())),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\r\n");

    let body = post_body.unwrap_or("");
    format!("{head}\r\n\r\n{body}")
}

fn exchange_bytes(stream: &mut (impl Read + Write), request: &[u8]) -> Result<Vec<u8>, HttpError> {
    stream.write_all(request)?;
    stream.flush()?;

    let mut raw = Vec::new();
    match stream.read_to_end(&mut raw) {
        Ok(_) => Ok(raw),
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof && !raw.is_empty() => Ok(raw),
        Err(err) => Err(HttpError::Io(err)),
    }
}

fn send_http_request(
    scheme: HttpScheme,
    host: &str,
    port: u16,
    path: &str,
    method: &HttpMethod,
    cookie: Option<&str>,
) -> Result<Vec<u8>, HttpError> {
    let request = build_request(scheme, host, port, path, method, cookie);

    let mut tcp = TcpStream::connect((host, port))?;
    tcp.set_read_timeout(Some(IO_TIMEOUT))?;
    tcp.set_write_timeout(Some(IO_TIMEOUT))?;
    match scheme {
        HttpScheme::Http => exchange_bytes(&mut tcp, request.as_bytes()),
        HttpScheme::Https => {
            let server_name = ServerName::try_from(host.to_string())
                .map_err(|err| HttpError::Tls(err.to_string()))?;
            let conn = ClientConnection::new(TLS_CONFIG.clone(), server_name)
                .map_err(|err| HttpError::Tls(err.to_string()))?;
            let mut tls_stream = StreamOwned::new(conn, tcp);
            exchange_bytes(&mut tls_stream, request.as_bytes())
        }
    }
}

fn parse_head(head_bytes: &[u8]) -> Result<(u16, HashMap<String, Vec<String>>), HttpError> {
    let head_str = std::str::from_utf8(head_bytes)
        .map_err(|_| HttpError::MalformedResponse("non-UTF-8 response headers".into()))?;
    let mut lines = head_str.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| HttpError::MalformedResponse("empty response".into()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| HttpError::MalformedResponse(format!("invalid status line:{status_line}")))?
        .parse::<u16>()
        .map_err(|_| HttpError::MalformedResponse(format!("invalid status code: {status_line}")))?;
    let headers = lines.filter_map(|line| line.split_once(':')).fold(
        HashMap::<String, Vec<String>>::new(),
        |mut acc, (name, value)| {
            acc.entry(name.trim().to_ascii_lowercase())
                .or_default()
                .push(value.trim().to_string());
            acc
        },
    );
    Ok((status, headers))
}
fn decode_chunked(raw_body: &[u8]) -> Result<Vec<u8>, HttpError> {
    let mut reader = Cursor::new(raw_body);
    let mut next_chunk = || -> Result<Option<Vec<u8>>, HttpError> {
        let mut size_line = String::new();
        let bytes_read = reader
            .read_line(&mut size_line)
            .map_err(|_| HttpError::MalformedResponse("invalid chunk size encoding".into()))?;
        if bytes_read == 0 || !size_line.ends_with("\r\n") {
            return Err(HttpError::MalformedResponse(
                "missing CRLF in chunked size line".into(),
            ));
        }
        let hex_str = size_line
            .split_once(';')
            .map_or(size_line.as_str(), |(size, _)| size)
            .trim();
        let chunk_size = usize::from_str_radix(hex_str, 16)
            .map_err(|_| HttpError::MalformedResponse(format!("invalid chunk size: {hex_str}")))?;
        if chunk_size == 0 {
            return Ok(None);
        }
        let mut chunk = vec![0u8; chunk_size];
        reader
            .read_exact(&mut chunk)
            .map_err(|_| HttpError::MalformedResponse("truncated chunked body".into()))?;
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
        Ok(Some(chunk))
    };
    std::iter::from_fn(|| next_chunk().transpose())
        .collect::<Result<Vec<_>, _>>()
        .map(|chunks| chunks.concat())
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    /// 验证非网络协议（data:、about:、file://）的单跳本地获取行为与响应头构造。
    #[test]
    fn fetches_local_data_about_and_file_urls() {
        let data_url = Url::parse("data:text/html,<p>Hi</p>").unwrap();
        let data_res = HttpResponse::send_once(&data_url, &HttpMethod::Get, None).unwrap();
        assert_eq!(data_res.status, 200);
        assert_eq!(data_res.header("Content-Type"), Some("text/html"));
        assert_eq!(data_res.body, "<p>Hi</p>");
        assert_eq!(data_res.final_url, data_url);

        let about_url = Url::parse("about:blank").unwrap();
        let about_res = HttpResponse::send_once(&about_url, &HttpMethod::Get, None).unwrap();
        assert_eq!(about_res.status, 200);
        assert_eq!(about_res.body, "");
        assert_eq!(about_res.final_url, about_url);

        // 在系统临时目录写入临时 HTML 文件测试 file:// 读取，测完立即清理
        let temp_path = std::env::temp_dir().join(format!(
            "mini_browser_rs_http_test_{}.html",
            std::process::id()
        ));
        fs::write(&temp_path, "<h1>Local</h1>").unwrap();
        let file_url = Url::File(temp_path.to_string_lossy().into_owned());
        let file_res = HttpResponse::send_once(&file_url, &HttpMethod::Get, None).unwrap();
        let _ = fs::remove_file(&temp_path);

        assert_eq!(file_res.status, 200);
        assert_eq!(file_res.body, "<h1>Local</h1>");
        assert_eq!(file_res.final_url, file_url);
    }

    /// 验证响应头解析：Header 名统一归一化为小写，值保留原始大小写及冒号内容，
    /// 同名多值头（如多条 Set-Cookie）按顺序保留，并拒绝非法状态行。
    #[test]
    fn parses_head_lowercasing_keys_and_preserving_values() {
        let raw_head = b"HTTP/1.1 302 Found\r\n\
            Content-Type: text/html; charset=UTF-8\r\n\
            Location: https://Example.COM/Docs/Page?k=V\r\n\
            Set-Cookie: sid=AbC123; SameSite=Lax\r\n\
            Set-Cookie: theme=dark\r\n\
            X-Token: AbCdEf:123";

        let (status, headers) = parse_head(raw_head).unwrap();
        assert_eq!(status, 302);
        assert_eq!(
            headers.get("content-type"),
            Some(&vec!["text/html; charset=UTF-8".to_string()])
        );
        // Location 必须保留路径与参数大小写，且不能被冒号截断
        assert_eq!(
            headers.get("location"),
            Some(&vec!["https://Example.COM/Docs/Page?k=V".to_string()])
        );
        // 同名 Set-Cookie 按出现顺序全部保留，互不覆盖
        assert_eq!(
            headers.get("set-cookie"),
            Some(&vec![
                "sid=AbC123; SameSite=Lax".to_string(),
                "theme=dark".to_string(),
            ])
        );
        assert_eq!(
            headers.get("x-token"),
            Some(&vec!["AbCdEf:123".to_string()])
        );

        assert!(matches!(
            parse_head(b"INVALID_STATUS_LINE"),
            Err(HttpError::MalformedResponse(_))
        ));
        assert!(matches!(
            parse_head(b"HTTP/1.1 abc OK"),
            Err(HttpError::MalformedResponse(_))
        ));
    }

    /// 验证分块解码：支持多块拼接、分块扩展参数与块内自带换行，并拒绝格式错误的报文。
    #[test]
    fn decodes_chunked_bodies_and_rejects_malformed_chunks() {
        // 第 1 块 7 字节且自带 "\r\n" 和扩展参数 ";ext=1"，第 2 块 5 字节
        let raw = b"7;ext=1\r\nHello\r\n\r\n5\r\nWorld\r\n0\r\n\r\n";
        let decoded = decode_chunked(raw).unwrap();
        assert_eq!(decoded, b"Hello\r\nWorld");

        // 缺少 CRLF 行尾
        assert!(matches!(
            decode_chunked(b"5\nhello\n0\n"),
            Err(HttpError::MalformedResponse(_))
        ));
        // 非法十六进制长度
        assert!(matches!(
            decode_chunked(b"zz\r\nhello\r\n0\r\n\r\n"),
            Err(HttpError::MalformedResponse(_))
        ));
        // 声明长度大于实际剩余字节（截断）
        assert!(matches!(
            decode_chunked(b"10\r\nshort\r\n"),
            Err(HttpError::MalformedResponse(_))
        ));
    }

    /// 验证完整原始报文解包：覆盖普通明文、chunked + gzip 叠加解码与缺失分隔符报错。
    #[test]
    fn parses_plain_and_chunked_gzip_responses() {
        let url = Url::parse("http://example.com/").unwrap();

        // 1. 普通明文报文
        let plain_raw = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<p>Plain</p>";
        let plain_res = HttpResponse::from_raw_bytes(plain_raw, url.clone()).unwrap();
        assert_eq!(plain_res.status, 200);
        assert_eq!(plain_res.header("content-type"), Some("text/html"));
        assert_eq!(plain_res.body, "<p>Plain</p>");

        // 2. 先 gzip 压缩，再拆成两块 chunked 封装，验证先去壳再解压的顺序
        let html = "<h1>Hello Gzip + Chunked!</h1>";
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(html.as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();

        let mid = compressed.len() / 2;
        let (part1, part2) = compressed.split_at(mid);
        let mut combined = Vec::new();
        combined.extend_from_slice(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: gzip\r\n\r\n",
        );
        combined.extend_from_slice(format!("{:x}\r\n", part1.len()).as_bytes());
        combined.extend_from_slice(part1);
        combined.extend_from_slice(b"\r\n");
        combined.extend_from_slice(format!("{:x}\r\n", part2.len()).as_bytes());
        combined.extend_from_slice(part2);
        combined.extend_from_slice(b"\r\n0\r\n\r\n");

        let decoded_res = HttpResponse::from_raw_bytes(&combined, url.clone()).unwrap();
        assert_eq!(decoded_res.status, 200);
        assert_eq!(decoded_res.body, html);

        // 3. 缺少头体分隔符 "\r\n\r\n"
        assert!(matches!(
            HttpResponse::from_raw_bytes(b"HTTP/1.1 200 OK\r\nNoBody", url),
            Err(HttpError::MalformedResponse(_))
        ));
    }

    /// 验证单跳 send_once：正确发送 POST 表单正文、字节级 Content-Length 与 Cookie 头，
    /// 收到 302 和多条 Set-Cookie 时原样返回，不在传输层擅自重定向。
    #[test]
    fn sends_single_hop_post_with_cookie_without_following_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let payload = "user=alice&note=你好";

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            let raw_req = std::str::from_utf8(&buf[..n]).unwrap();

            assert!(raw_req.starts_with("POST /login HTTP/1.1\r\n"));
            assert!(raw_req.contains("Cookie: pre=1\r\n"));
            assert!(raw_req.contains("Content-Type: application/x-www-form-urlencoded\r\n"));
            assert!(raw_req.contains(&format!("Content-Length: {}\r\n", payload.len())));
            assert!(raw_req.ends_with(&format!("\r\n\r\n{payload}")));

            stream
                .write_all(
                    b"HTTP/1.1 302 Found\r\n\
                    Location: /home\r\n\
                    Set-Cookie: sid=xyz; SameSite=Lax\r\n\
                    Set-Cookie: role=user\r\n\r\n",
                )
                .unwrap();
        });

        let url = Url::parse(&format!("http://127.0.0.1:{port}/login")).unwrap();
        let res = HttpResponse::send_once(&url, &HttpMethod::Post(payload.into()), Some("pre=1"))
            .unwrap();
        server.join().unwrap();

        assert_eq!(res.status, 302);
        assert_eq!(res.header("location"), Some("/home"));
        assert_eq!(
            res.header_all("set-cookie"),
            &["sid=xyz; SameSite=Lax".to_string(), "role=user".to_string()]
        );
        assert_eq!(res.header_all("missing-header"), &[] as &[String]);
    }
}
