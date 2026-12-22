use std::fmt;

use crate::net::{HttpResponse, Url};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecurityError {
    CrossOrigin { document: Url, target: Url },
    BlockedByCsp { target: Url },
}

impl fmt::Display for SecurityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CrossOrigin { document, target } => {
                write!(
                    f,
                    "blocked cross-origin request from {document} to {target}"
                )
            }
            Self::BlockedByCsp { target } => {
                write!(f, "blocked by Content-Security-Policy: {target}")
            }
        }
    }
}

impl std::error::Error for SecurityError {}

pub fn is_same_origin(a: &Url, b: &Url) -> bool {
    matches!((a.origin(), b.origin()), (Some(oa), Some(ob)) if oa == ob)
}

pub fn check_same_origin(document: &Url, target: &Url) -> Result<(), SecurityError> {
    match is_same_origin(document, target) {
        true => Ok(()),
        false => Err(SecurityError::CrossOrigin {
            document: document.clone(),
            target: target.clone(),
        }),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CspSource {
    SelfOrigin,
    Wildcard,
    Origin(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CspPolicy {
    default_src_rules: Vec<Vec<CspSource>>,
}

impl CspPolicy {
    pub fn from_response(response: &HttpResponse) -> Self {
        let default_src_rules = response
            .header_all("content-security-policy")
            .iter()
            .filter_map(|header| parse_default_src(header))
            .collect();
        Self { default_src_rules }
    }
    pub fn check_allowed(&self, document: &Url, target: &Url) -> Result<(), SecurityError> {
        let is_allowed = self.default_src_rules.iter().all(|allowed_rules| {
            allowed_rules
                .iter()
                .any(|source| source.matches(document, target))
        });
        match is_allowed {
            true => Ok(()),
            false => Err(SecurityError::BlockedByCsp {
                target: target.clone(),
            }),
        }
    }
}
impl CspSource {
    fn matches(&self, document: &Url, target: &Url) -> bool {
        match self {
            Self::SelfOrigin => is_same_origin(document, target),
            Self::Wildcard => matches!(target, Url::Http { .. }),
            Self::Origin(allowed) => target.origin().as_deref() == Some(allowed.as_str()),
        }
    }
}

fn parse_default_src(header: &str) -> Option<Vec<CspSource>> {
    let raw_sources = header.split(';').find_map(|directive| {
        let mut tokens = directive.split_whitespace();
        let name = tokens.next()?;
        name.eq_ignore_ascii_case("default-src")
            .then(|| tokens.collect::<Vec<_>>())
    })?;
    if raw_sources
        .iter()
        .any(|token| token.eq_ignore_ascii_case("'none'"))
    {
        return Some(Vec::new());
    }
    let sources = raw_sources.into_iter().filter_map(parse_source).collect();
    Some(sources)
}

fn parse_source(token: &str) -> Option<CspSource> {
    if token.eq_ignore_ascii_case("'self'") {
        return Some(CspSource::SelfOrigin);
    }
    if token == "*" {
        return Some(CspSource::Wildcard);
    }
    Url::parse(token).ok()?.origin().map(CspSource::Origin)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// 辅助方法：构造携带指定 Content-Security-Policy 响应头的 HttpResponse。
    fn response_with_csp(url: &Url, csp_headers: &[&str]) -> HttpResponse {
        let mut headers = HashMap::new();
        if !csp_headers.is_empty() {
            headers.insert(
                "content-security-policy".to_string(),
                csp_headers.iter().map(|s| (*s).to_string()).collect(),
            );
        }
        HttpResponse {
            status: 200,
            headers,
            body: String::new(),
            final_url: url.clone(),
        }
    }

    /// 验证同源策略矩阵：默认端口与大小写归一化等价，跨协议/端口/域名报错，不透明源永不同源。
    #[test]
    fn checks_same_origin_and_rejects_opaque_origins() {
        let doc = Url::parse("http://Example.COM/app/index.html").unwrap();
        let same_explicit_port = Url::parse("http://example.com:80/api/data").unwrap();
        let diff_scheme = Url::parse("https://example.com/api/data").unwrap();
        let diff_port = Url::parse("http://example.com:8080/api/data").unwrap();
        let diff_host = Url::parse("http://evil.com/api/data").unwrap();

        assert!(is_same_origin(&doc, &same_explicit_port));
        assert_eq!(check_same_origin(&doc, &same_explicit_port), Ok(()));

        assert!(!is_same_origin(&doc, &diff_scheme));
        assert!(!is_same_origin(&doc, &diff_port));
        assert!(!is_same_origin(&doc, &diff_host));
        assert_eq!(
            check_same_origin(&doc, &diff_host),
            Err(SecurityError::CrossOrigin {
                document: doc.clone(),
                target: diff_host,
            })
        );

        // file://、data:、about: 为不透明源（origin() == None），即使与自身比较也不算同源
        let file = Url::parse("file:///tmp/index.html").unwrap();
        let data = Url::parse("data:text/html,<p>hi</p>").unwrap();
        let about = Url::parse("about:blank").unwrap();
        assert!(!is_same_origin(&file, &file));
        assert!(!is_same_origin(&data, &data));
        assert!(!is_same_origin(&about, &about));
        assert!(!is_same_origin(&file, &data));
    }

    /// 验证 CSP default-src 核心规则：无头放行、具体源、'self'、通配符 *（拦截 data:/file:）与 'none'。
    #[test]
    fn enforces_csp_default_src_sources_and_none() {
        let doc = Url::parse("http://localhost:8000/").unwrap();
        let self_script = Url::parse("http://localhost:8000/comment.js").unwrap();
        let cdn_https = Url::parse("https://cdn.example.com/lib.js").unwrap();
        let cdn_http = Url::parse("http://cdn.example.com/lib.js").unwrap();
        let evil = Url::parse("http://evil.com/steal.js").unwrap();
        let data_js = Url::parse("data:text/javascript,alert(1)").unwrap();
        let local_file = Url::parse("file:///etc/hosts").unwrap();

        // 1. 无 CSP 头或仅含非 default-src 指令时默认放行
        let no_csp = CspPolicy::from_response(&response_with_csp(&doc, &[]));
        assert_eq!(no_csp.check_allowed(&doc, &evil), Ok(()));
        let img_only = CspPolicy::from_response(&response_with_csp(&doc, &["img-src *"]));
        assert_eq!(img_only.check_allowed(&doc, &evil), Ok(()));

        // 2. 靶场 server.py 真实头：default-src http://localhost:8000
        let guestbook = CspPolicy::from_response(&response_with_csp(
            &doc,
            &["default-src http://localhost:8000"],
        ));
        assert_eq!(guestbook.check_allowed(&doc, &self_script), Ok(()));
        assert_eq!(
            guestbook.check_allowed(&doc, &evil),
            Err(SecurityError::BlockedByCsp {
                target: evil.clone()
            })
        );

        // 3. 'self' + 省略端口且大写的具体源 + 跳过不认识的 'unsafe-inline'
        let mixed = CspPolicy::from_response(&response_with_csp(
            &doc,
            &["img-src *; DEFAULT-SRC 'SELF' https://CDN.Example.com 'unsafe-inline'"],
        ));
        assert_eq!(mixed.check_allowed(&doc, &self_script), Ok(()));
        assert_eq!(mixed.check_allowed(&doc, &cdn_https), Ok(()));
        // 协议降级（http != https）必须拦截
        assert!(mixed.check_allowed(&doc, &cdn_http).is_err());
        assert!(mixed.check_allowed(&doc, &evil).is_err());

        // 4. 通配符 * 放行任意 http/https，但不能放行 data: 和 file://
        let wildcard = CspPolicy::from_response(&response_with_csp(&doc, &["default-src *"]));
        assert_eq!(wildcard.check_allowed(&doc, &evil), Ok(()));
        assert!(wildcard.check_allowed(&doc, &data_js).is_err());
        assert!(wildcard.check_allowed(&doc, &local_file).is_err());

        // 5. 'none' 拦截一切（包括同源，以及混写其他源时也拒绝）
        let deny_all = CspPolicy::from_response(&response_with_csp(&doc, &["default-src 'none'"]));
        assert!(deny_all.check_allowed(&doc, &self_script).is_err());
        let deny_mixed = CspPolicy::from_response(&response_with_csp(
            &doc,
            &["default-src 'none' http://localhost:8000"],
        ));
        assert!(deny_mixed.check_allowed(&doc, &self_script).is_err());
    }

    /// 验证多条 CSP 响应头取交集，以及单条头内重复 default-src 仅第一条生效。
    #[test]
    fn intersects_multiple_csp_headers_and_prefers_first_duplicate_directive() {
        let doc = Url::parse("https://app.example.com/").unwrap();
        let self_res = Url::parse("https://app.example.com/main.js").unwrap();
        let cdn_res = Url::parse("https://cdn.example.com/a.js").unwrap();
        let evil_res = Url::parse("https://evil.com/x.js").unwrap();

        // 1. 两条 CSP 响应头同时存在：必须两条都通过（取交集）
        let multi = CspPolicy::from_response(&response_with_csp(
            &doc,
            &[
                "default-src 'self' https://cdn.example.com",
                "default-src 'self'",
            ],
        ));
        assert_eq!(multi.check_allowed(&doc, &self_res), Ok(()));
        assert!(multi.check_allowed(&doc, &cdn_res).is_err());
        assert!(multi.check_allowed(&doc, &evil_res).is_err());

        // 2. 同一条响应头里重复出现 default-src：只认第一条，后拼的 * 不会把策略变松
        let duplicate = CspPolicy::from_response(&response_with_csp(
            &doc,
            &["default-src 'self'; default-src *"],
        ));
        assert_eq!(duplicate.check_allowed(&doc, &self_res), Ok(()));
        assert!(duplicate.check_allowed(&doc, &evil_res).is_err());
    }
}
