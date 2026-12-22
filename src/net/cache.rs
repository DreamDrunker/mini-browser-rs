use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::net::{HttpMethod, HttpResponse, Url};

struct CacheEntry {
    response: HttpResponse,
    expires_at: Instant,
}

#[derive(Default)]
pub(super) struct HttpCache {
    entries: HashMap<Url, CacheEntry>,
}

impl HttpCache {
    pub(super) fn get(&mut self, url: &Url, method: &HttpMethod) -> Option<HttpResponse> {
        if !matches!((url, method), (Url::Http { .. }, HttpMethod::Get)) {
            return None;
        }
        let entry = self.entries.get(url)?;
        match Instant::now() < entry.expires_at {
            true => Some(entry.response.clone()),
            false => {
                self.entries.remove(url);
                None
            }
        }
    }
    pub(super) fn store(&mut self, method: &HttpMethod, response: &HttpResponse) {
        let Url::Http { .. } = &response.final_url else {
            return;
        };
        if !matches!(method, HttpMethod::Get) {
            self.entries.remove(&response.final_url);
            return;
        }
        if response.status != 200 {
            return;
        }
        let Some(max_age) = parse_max_age(response.header_all("cache-control")) else {
            self.entries.remove(&response.final_url);
            return;
        };
        let Some(expires_at) = Instant::now().checked_add(max_age) else {
            return;
        };
        self.entries.insert(
            response.final_url.clone(),
            CacheEntry {
                response: response.clone(),
                expires_at,
            },
        );
    }
}

fn parse_max_age(headers: &[String]) -> Option<Duration> {
    let directives = headers
        .iter()
        .flat_map(|header| header.split(','))
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .collect::<Vec<_>>();
    let forbidden = directives.iter().any(|dir| {
        let name = dir.split_once('=').map_or(*dir, |(key, _)| key.trim());
        name.eq_ignore_ascii_case("no-store") || name.eq_ignore_ascii_case("no-cache")
    });
    if forbidden {
        return None;
    }
    directives
        .iter()
        .filter_map(|dir| dir.split_once('='))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("max-age"))
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .filter(|&secs| secs > 0)
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 辅助方法：构造用于缓存测试的 HttpResponse。
    fn make_response(
        url: &Url,
        status: u16,
        headers: &[(&str, &str)],
        body: &str,
    ) -> HttpResponse {
        let mut map = HashMap::<String, Vec<String>>::new();
        for (name, value) in headers {
            map.entry(name.to_ascii_lowercase())
                .or_default()
                .push((*value).to_string());
        }
        HttpResponse {
            status,
            headers: map,
            body: body.to_string(),
            final_url: url.clone(),
        }
    }

    /// 验证 Cache-Control 指令解析矩阵：
    /// 覆盖单头/多头、逗号组合、大小写无关、no-store/no-cache 优先级及非法值过滤。
    #[test]
    fn parses_cache_control_directives_and_respects_no_store_and_no_cache() {
        // 合法 max-age：单头、逗号组合、私有缓存、多行同名头、大小写无关
        assert_eq!(
            parse_max_age(&["max-age=60".into()]),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            parse_max_age(&["public, max-age=120".into()]),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_max_age(&["private, MAX-AGE=30".into()]),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            parse_max_age(&["public".into(), "max-age=45".into()]),
            Some(Duration::from_secs(45))
        );

        // no-store 与 no-cache 优先级高于 max-age（无视顺序与大小写，含带值形式）
        assert_eq!(parse_max_age(&["no-store, max-age=60".into()]), None);
        assert_eq!(parse_max_age(&["max-age=60, NO-STORE".into()]), None);
        assert_eq!(
            parse_max_age(&["max-age=60".into(), "no-store".into()]),
            None
        );
        assert_eq!(parse_max_age(&["max-age=60, no-cache".into()]), None);
        assert_eq!(
            parse_max_age(&["no-cache=\"Set-Cookie\", max-age=60".into()]),
            None
        );

        // 0 秒、负数、非数字、缺失头、仅含共享缓存 s-maxage 均不写入缓存
        assert_eq!(parse_max_age(&["max-age=0".into()]), None);
        assert_eq!(parse_max_age(&["max-age=-10".into()]), None);
        assert_eq!(parse_max_age(&["max-age=abc".into()]), None);
        assert_eq!(parse_max_age(&["s-maxage=60".into()]), None);
        assert_eq!(parse_max_age(&[]), None);
    }

    /// 验证 HttpCache 存取规则、响应头保留（含 CSP）、防溢出保护与过期惰性清理。
    #[test]
    fn caches_get_200_preserving_headers_and_evicts_expired_entries() {
        let mut cache = HttpCache::default();
        let url = Url::parse("https://example.com/app").unwrap();
        let response = make_response(
            &url,
            200,
            &[
                ("Cache-Control", "public, max-age=60"),
                ("Content-Type", "text/html"),
                ("Content-Security-Policy", "default-src 'self'"),
            ],
            "<h1>Cached</h1>",
        );

        cache.store(&HttpMethod::Get, &response);

        // 1. GET 命中缓存且完整保留 CSP 与 Content-Type 等响应头
        let cached = cache.get(&url, &HttpMethod::Get).unwrap();
        assert_eq!(cached.body, "<h1>Cached</h1>");
        assert_eq!(cached.header("content-type"), Some("text/html"));
        assert_eq!(
            cached.header("content-security-policy"),
            Some("default-src 'self'")
        );
        // POST 永远不命中缓存
        assert!(cache.get(&url, &HttpMethod::Post("a=1".into())).is_none());

        // 2. 非 200、非 HTTP 协议与超大 max-age（防 Instant 加法溢出 panic）均不入缓存
        let not_found_url = Url::parse("https://example.com/404").unwrap();
        let not_found = make_response(
            &not_found_url,
            404,
            &[("Cache-Control", "max-age=60")],
            "missing",
        );
        cache.store(&HttpMethod::Get, &not_found);
        assert!(cache.get(&not_found_url, &HttpMethod::Get).is_none());

        let data_url = Url::parse("data:text/html,<p>local</p>").unwrap();
        let data_res = make_response(
            &data_url,
            200,
            &[("Cache-Control", "max-age=60")],
            "<p>local</p>",
        );
        cache.store(&HttpMethod::Get, &data_res);
        assert!(cache.get(&data_url, &HttpMethod::Get).is_none());

        let huge_url = Url::parse("https://example.com/huge").unwrap();
        let huge_max_age = format!("max-age={}", u64::MAX);
        let huge_res = make_response(
            &huge_url,
            200,
            &[("Cache-Control", huge_max_age.as_str())],
            "overflow-safe",
        );
        cache.store(&HttpMethod::Get, &huge_res);
        assert!(cache.get(&huge_url, &HttpMethod::Get).is_none());

        // 3. 将截止时间拨至当前时刻验证过期未命中与惰性删除
        cache.entries.get_mut(&url).unwrap().expires_at = Instant::now();
        assert!(cache.get(&url, &HttpMethod::Get).is_none());
        assert!(!cache.entries.contains_key(&url));
    }

    /// 验证已有缓存收到 POST 或 no-store 响应时会被立即失效移除。
    #[test]
    fn invalidates_cached_entry_on_post_or_no_store_response() {
        let mut cache = HttpCache::default();
        let url = Url::parse("https://example.com/posts").unwrap();
        let cached_res = make_response(&url, 200, &[("Cache-Control", "max-age=60")], "v1");

        // 1. POST（即便是 302 重定向）应立即清除同 URL 旧缓存
        cache.store(&HttpMethod::Get, &cached_res);
        assert!(cache.get(&url, &HttpMethod::Get).is_some());

        let post_redirect = make_response(&url, 302, &[("Location", "/posts")], "");
        cache.store(&HttpMethod::Post("body=1".into()), &post_redirect);
        assert!(cache.get(&url, &HttpMethod::Get).is_none());

        // 2. 再次缓存后，若回源拿到 no-store 响应，也应清除旧条目
        cache.store(&HttpMethod::Get, &cached_res);
        assert!(cache.get(&url, &HttpMethod::Get).is_some());

        let no_store_res = make_response(&url, 200, &[("Cache-Control", "no-store")], "v2");
        cache.store(&HttpMethod::Get, &no_store_res);
        assert!(cache.get(&url, &HttpMethod::Get).is_none());
    }
}
