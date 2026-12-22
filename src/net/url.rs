use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HttpScheme {
    Http,
    Https,
}

impl HttpScheme {
    pub fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Url {
    Http {
        scheme: HttpScheme,
        host: String,
        port: u16,
        path: String,
    },
    File(String),
    Data {
        media_type: String,
        body: String,
    },
    About(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlError {
    MissingScheme,
    UnsupportedScheme(String),
    EmptyHost,
    InvalidPort(String),
    InvalidDataUrl,
    CannotResolveRelative,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingScheme => write!(f, "missing URL scheme"),
            Self::UnsupportedScheme(s) => write!(f, "unsupported URL scheme: {s}"),
            Self::EmptyHost => write!(f, "empty host in URL"),
            Self::InvalidPort(p) => write!(f, "invalid port: {p}"),
            Self::InvalidDataUrl => write!(f, "invalid data URL: missing comma"),
            Self::CannotResolveRelative => {
                write!(f, "cannot resolve relative URL against this base")
            }
        }
    }
}

impl std::error::Error for UrlError {}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http {
                scheme,
                host,
                port,
                path,
            } => {
                if *port == scheme.default_port() {
                    write!(f, "{}://{host}{path}", scheme.as_str())
                } else {
                    write!(f, "{}://{host}:{port}{path}", scheme.as_str())
                }
            }
            Self::File(path) => write!(f, "file://{path}"),
            Self::Data { media_type, body } => write!(f, "data:{media_type},{body}"),
            Self::About(page) => write!(f, "about:{page}"),
        }
    }
}

impl Url {
    pub fn parse(input: &str) -> Result<Self, UrlError> {
        let input = input.trim();
        let Some((raw_scheme, after_colon)) = input.split_once(':') else {
            return Err(UrlError::MissingScheme);
        };
        match raw_scheme.to_ascii_lowercase().as_str() {
            "http" => {
                let rest = after_colon
                    .strip_prefix("//")
                    .ok_or(UrlError::MissingScheme)?;
                Self::parse_http(HttpScheme::Http, rest)
            }
            "https" => {
                let rest = after_colon
                    .strip_prefix("//")
                    .ok_or(UrlError::MissingScheme)?;
                Self::parse_http(HttpScheme::Https, rest)
            }
            "file" => {
                let path = after_colon
                    .strip_prefix("//")
                    .ok_or(UrlError::MissingScheme)?;
                Ok(Self::File(path.to_string()))
            }
            "data" => Self::parse_data(after_colon),
            "about" => Ok(Self::About(after_colon.to_string())),
            other => Err(UrlError::UnsupportedScheme(other.to_string())),
        }
    }

    pub fn origin(&self) -> Option<String> {
        match self {
            Self::Http {
                scheme, host, port, ..
            } => Some(format!("{}://{host}:{port}", scheme.as_str())),
            _ => None,
        }
    }

    pub fn resolve(&self, reference: &str) -> Result<Self, UrlError> {
        let reference = reference.trim();
        if reference.starts_with("http://")
            || reference.starts_with("https://")
            || reference.starts_with("file://")
            || reference.starts_with("data:")
            || reference.starts_with("about:")
        {
            return Self::parse(reference);
        }
        if reference.starts_with("//") {
            return match self {
                Self::Http { scheme, .. } => {
                    Self::parse(&format!("{}:{reference}", scheme.as_str()))
                }
                _ => Err(UrlError::CannotResolveRelative),
            };
        }
        let reference = reference
            .split_once('#')
            .map_or(reference, |(before, _)| before);
        if reference.is_empty() {
            return Ok(self.clone());
        }
        match self {
            Self::Http {
                scheme,
                host,
                port,
                path,
            } => {
                let resolved_path = if reference.starts_with('/') {
                    normalize_path(reference)
                } else if reference.starts_with('?') {
                    let base = path.split_once('?').map_or(path.as_str(), |(path, _)| path);
                    format!("{base}{reference}")
                } else {
                    let base = path.split_once('?').map_or(path.as_str(), |(path, _)| path);
                    let dir = base.rfind('/').map_or("/", |i| &base[..=i]);
                    normalize_path(&format!("{dir}{reference}"))
                };
                Ok(Self::Http {
                    scheme: *scheme,
                    host: host.clone(),
                    port: *port,
                    path: resolved_path,
                })
            }
            Self::File(path) => {
                let resolved_path = match reference.chars().next() {
                    Some('/') => normalize_path(reference),
                    _ => {
                        let dir = path.rfind('/').map_or("/", |i| &path[..=i]);
                        normalize_path(&format!("{dir}{reference}"))
                    }
                };
                Ok(Self::File(resolved_path))
            }
            Self::Data { .. } | Self::About(_) => Err(UrlError::CannotResolveRelative),
        }
    }

    fn parse_http(scheme: HttpScheme, rest: &str) -> Result<Self, UrlError> {
        let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], rest[i..].to_string()),
            Some(i) => (&rest[..i], format!("/{}", &rest[i..])),
            None => (rest, "/".to_string()),
        };
        let (raw_host, port) = match authority.split_once(':') {
            Some((host, port)) => {
                let port = port
                    .parse::<u16>()
                    .map_err(|_| UrlError::InvalidPort(port.to_string()))?;
                (host, port)
            }
            None => (authority, scheme.default_port()),
        };
        let host = raw_host.to_ascii_lowercase();
        if host.is_empty() {
            return Err(UrlError::EmptyHost);
        }
        Ok(Self::Http {
            scheme,
            host,
            port,
            path: normalize_path(&path),
        })
    }
    fn parse_data(rest: &str) -> Result<Self, UrlError> {
        let Some((media_type, body)) = rest.split_once(',') else {
            return Err(UrlError::InvalidDataUrl);
        };
        let media_type = match media_type {
            "" => "text/plain",
            other => other,
        };
        Ok(Self::Data {
            media_type: media_type.to_string(),
            body: body.to_string(),
        })
    }
}

fn normalize_path(raw: &str) -> String {
    let (path, query) = raw
        .split_once('?')
        .map_or((raw, None), |(path, query)| (path, Some(query)));
    let trailing_slash = path.ends_with('/');
    let mut segments: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let path = segments.join("/");
    let tail = if trailing_slash && !path.is_empty() {
        "/"
    } else {
        ""
    };
    let query = query.map_or(String::new(), |query| format!("?{query}"));
    format!("/{path}{tail}{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 HTTP/HTTPS 协议的基础解析：默认端口、显式端口、大小写规范化、查询串与锚点剥离。
    #[test]
    fn parses_http_and_https_urls() {
        let http = Url::parse("HTTP://Example.COM").unwrap();
        assert_eq!(
            http,
            Url::Http {
                scheme: HttpScheme::Http,
                host: "example.com".into(),
                port: 80,
                path: "/".into(),
            }
        );
        // 默认端口 80 在 Display 时省略，但在 origin() 中保留用于同源比对
        assert_eq!(http.to_string(), "http://example.com/");
        assert_eq!(http.origin().as_deref(), Some("http://example.com:80"));

        let https = Url::parse("https://Docs.Rust-Lang.org:8443/book/a/../b/?q=1#top").unwrap();
        assert_eq!(
            https,
            Url::Http {
                scheme: HttpScheme::Https,
                host: "docs.rust-lang.org".into(),
                port: 8443,
                path: "/book/b/?q=1".into(),
            }
        );
        // 非默认端口 8443 应在 Display 中保留
        assert_eq!(
            https.to_string(),
            "https://docs.rust-lang.org:8443/book/b/?q=1"
        );
        assert_eq!(
            https.origin().as_deref(),
            Some("https://docs.rust-lang.org:8443")
        );

        // 省略斜杠直接跟查询参数时，应自动补出前导 "/"
        let query_only = Url::parse("http://example.com?search=rust").unwrap();
        assert_eq!(query_only.to_string(), "http://example.com/?search=rust");
    }

    /// 验证 file://、data:、about: 三类非网络协议的解析、Display 与无 origin 特性。
    #[test]
    fn parses_file_data_and_about_urls() {
        let file = Url::parse("file:///tmp/index.html").unwrap();
        assert_eq!(file, Url::File("/tmp/index.html".into()));
        assert_eq!(file.to_string(), "file:///tmp/index.html");
        assert_eq!(file.origin(), None);

        let html_data = Url::parse("data:text/html,<h1>Hi</h1>").unwrap();
        assert_eq!(
            html_data,
            Url::Data {
                media_type: "text/html".into(),
                body: "<h1>Hi</h1>".into(),
            }
        );
        assert_eq!(html_data.to_string(), "data:text/html,<h1>Hi</h1>");
        assert_eq!(html_data.origin(), None);

        // data: 省略媒体类型时按规范回落为 text/plain
        let default_data = Url::parse("data:,hello").unwrap();
        assert_eq!(
            default_data,
            Url::Data {
                media_type: "text/plain".into(),
                body: "hello".into(),
            }
        );

        let about = Url::parse("about:blank").unwrap();
        assert_eq!(about, Url::About("blank".into()));
        assert_eq!(about.to_string(), "about:blank");
        assert_eq!(about.origin(), None);
    }

    /// 验证 HTTP 基准下的全部 6 种相对/绝对链接解析情况。
    #[test]
    fn resolves_all_relative_and_absolute_references() {
        let base = Url::parse("https://example.com/docs/guide.html?v=1").unwrap();

        // 1. 完整 URL 直接解析
        assert_eq!(
            base.resolve("http://other.test/a").unwrap().to_string(),
            "http://other.test/a"
        );
        // 2. 协议相对链接继承当前 https 协议
        assert_eq!(
            base.resolve("//cdn.example.com/app.css")
                .unwrap()
                .to_string(),
            "https://cdn.example.com/app.css"
        );
        // 3. 纯锚点停留在当前页面
        assert_eq!(base.resolve("#section-2").unwrap(), base);
        // 4. 根相对路径替换整条路径
        assert_eq!(
            base.resolve("/static/main.css").unwrap().to_string(),
            "https://example.com/static/main.css"
        );
        // 5. 纯查询串保留原路径，仅替换参数
        assert_eq!(
            base.resolve("?v=2").unwrap().to_string(),
            "https://example.com/docs/guide.html?v=2"
        );
        // 6. 目录相对路径与 .. 折叠（含退过根目录防逃逸）
        assert_eq!(
            base.resolve("../img/logo.png").unwrap().to_string(),
            "https://example.com/img/logo.png"
        );
        assert_eq!(
            base.resolve("../../../../safe.html").unwrap().to_string(),
            "https://example.com/safe.html"
        );
    }

    /// 验证 file:// 基准下的相对路径与根路径解析。
    #[test]
    fn resolves_file_urls() {
        let base = Url::parse("file:///Users/demo/site/index.html").unwrap();
        assert_eq!(
            base.resolve("css/style.css").unwrap(),
            Url::File("/Users/demo/site/css/style.css".into())
        );
        assert_eq!(
            base.resolve("/etc/hosts").unwrap(),
            Url::File("/etc/hosts".into())
        );
    }

    /// 验证非法 URL 输入返回对应的强类型 UrlError。
    #[test]
    fn rejects_invalid_urls_with_typed_errors() {
        assert_eq!(Url::parse("example.com"), Err(UrlError::MissingScheme));
        assert_eq!(Url::parse("http:example.com"), Err(UrlError::MissingScheme));
        assert_eq!(
            Url::parse("ftp://example.com/a"),
            Err(UrlError::UnsupportedScheme("ftp".into()))
        );
        assert_eq!(Url::parse("https:///path"), Err(UrlError::EmptyHost));
        assert_eq!(
            Url::parse("http://example.com:abc/"),
            Err(UrlError::InvalidPort("abc".into()))
        );
        assert_eq!(Url::parse("data:text/html"), Err(UrlError::InvalidDataUrl));

        let data_url = Url::parse("data:text/html,hi").unwrap();
        assert_eq!(
            data_url.resolve("style.css"),
            Err(UrlError::CannotResolveRelative)
        );
    }
}
