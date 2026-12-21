use std::collections::HashMap;

use crate::net::{HttpMethod, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SameSite {
    Strict,
    Lax,
    None,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cookie {
    value: String,
    same_site: SameSite,
}
#[derive(Default)]
pub(super) struct CookieJar {
    store: HashMap<String, HashMap<String, Cookie>>,
}
impl CookieJar {
    pub(super) fn new() -> Self {
        Self::default()
    }
    pub(super) fn store_from_headers(&mut self, url: &Url, set_cookie_headers: &[String]) {
        let Url::Http { host, .. } = url else {
            return;
        };
        let host_jar = self.store.entry(host.clone()).or_default();
        for (name, cookie) in set_cookie_headers
            .iter()
            .filter_map(|raw| parse_set_cookie(raw))
        {
            host_jar.insert(name, cookie);
        }
    }
    pub(super) fn header_for(
        &self,
        url: &Url,
        method: &HttpMethod,
        top_level_origin: Option<&str>,
    ) -> Option<String> {
        let Url::Http { host, .. } = url else {
            return None;
        };
        let host_jar = self.store.get(host)?;
        let is_same_site =
            top_level_origin.map_or(true, |top| url.origin().as_deref() == Some(top));
        let mut pairs = host_jar
            .iter()
            .filter(|(_, cookie)| should_send(cookie.same_site, is_same_site, method))
            .map(|(name, cookie)| (name.as_str(), cookie.value.as_str()))
            .collect::<Vec<_>>();
        if pairs.is_empty() {
            return None;
        }
        pairs.sort_by_key(|(name, _)| *name);
        let joined = pairs
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        Some(joined)
    }
}

fn parse_set_cookie(raw: &str) -> Option<(String, Cookie)> {
    let mut segments = raw.split(';');
    let (name, value) = segments.next()?.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let same_site = segments
        .filter_map(|attr| attr.split_once('='))
        .find(|(key, _value)| key.trim().eq_ignore_ascii_case("samesite"))
        .map_or(SameSite::Lax, |(_key, value)| {
            match value.trim().to_ascii_lowercase().as_str() {
                "strict" => SameSite::Strict,
                "none" => SameSite::None,
                _ => SameSite::Lax,
            }
        });
    let value = value.trim().to_string();
    Some((name.to_string(), Cookie { value, same_site }))
}

fn should_send(same_site: SameSite, is_same_site: bool, method: &HttpMethod) -> bool {
    match (same_site, is_same_site, method) {
        (_, true, _) => true,
        (SameSite::None, _, _) => true,
        (SameSite::Lax, _, HttpMethod::Get) => true,
        (SameSite::Lax, _, HttpMethod::Post(_)) => false,
        (SameSite::Strict, _, _) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证 Set-Cookie 解析：保留值大小写、支持多条共存与同名覆盖、忽略非法空名头，并按域名隔离。
    #[test]
    fn stores_updates_and_isolates_cookies_by_host() {
        let mut jar = CookieJar::new();
        let bank = Url::parse("https://bank.com/login").unwrap();
        let other = Url::parse("https://other.com/").unwrap();

        jar.store_from_headers(
            &bank,
            &[
                "sid=AbC123; Path=/; HttpOnly".into(),
                "theme=Dark; SameSite=Lax".into(),
                "invalid-without-equals".into(),
                "=empty-name".into(),
            ],
        );
        // 同名 sid 应覆盖旧值，同时保留其他 Cookie
        jar.store_from_headers(&bank, &["sid=NewToken999".into()]);

        assert_eq!(
            jar.header_for(&bank, &HttpMethod::Get, bank.origin().as_deref()),
            Some("sid=NewToken999; theme=Dark".into())
        );
        // 不同域名隔离，不共享 Cookie
        assert_eq!(
            jar.header_for(&other, &HttpMethod::Get, other.origin().as_deref()),
            None
        );
    }

    /// 验证 SameSite（Strict / Lax / None）在同站与跨站 GET / POST 下的完整发送矩阵。
    #[test]
    fn enforces_samesite_policy_across_get_and_post() {
        let mut jar = CookieJar::new();
        let bank = Url::parse("https://bank.com/transfer").unwrap();
        let bank_origin = bank.origin();
        let evil_origin = Some("https://evil.com:443");

        jar.store_from_headers(
            &bank,
            &[
                "a_strict=S1; SameSite=Strict".into(),
                "b_lax=L1".into(), // 未指定时默认 Lax
                "c_none=N1; SameSite=None".into(),
            ],
        );

        // 1. 同站 GET / POST：三条全部放行
        assert_eq!(
            jar.header_for(&bank, &HttpMethod::Get, bank_origin.as_deref()),
            Some("a_strict=S1; b_lax=L1; c_none=N1".into())
        );
        assert_eq!(
            jar.header_for(
                &bank,
                &HttpMethod::Post("to=bob".into()),
                bank_origin.as_deref()
            ),
            Some("a_strict=S1; b_lax=L1; c_none=N1".into())
        );

        // 2. 跨站 GET（外链跳转）：Strict 拦截，Lax 与 None 放行
        assert_eq!(
            jar.header_for(&bank, &HttpMethod::Get, evil_origin),
            Some("b_lax=L1; c_none=N1".into())
        );

        // 3. 跨站 POST（CSRF 表单攻击）：Strict 与 Lax 均拦截，仅 None 放行
        assert_eq!(
            jar.header_for(&bank, &HttpMethod::Post("to=evil".into()), evil_origin),
            Some("c_none=N1".into())
        );

        // 4. 顶层直接导航（top_level_origin = None）：视为同站，全部放行
        assert_eq!(
            jar.header_for(&bank, &HttpMethod::Get, None),
            Some("a_strict=S1; b_lax=L1; c_none=N1".into())
        );
    }
}
