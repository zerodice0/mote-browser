use std::time::{Duration, Instant};

use ureq::http::HeaderMap;
use url::Url;

use super::{Creds, Mode, RespKind};

pub(super) fn token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

pub(super) fn forbidden_method(method: &str) -> bool {
    ["CONNECT", "TRACE", "TRACK"].iter().any(|m| method.eq_ignore_ascii_case(m))
}

pub(super) fn forbidden_header(name: &str, value: &str) -> bool {
    name.starts_with("proxy-")
        || name.starts_with("sec-")
        || match name {
            "accept-charset"
            | "accept-encoding"
            | "access-control-request-headers"
            | "access-control-request-method"
            | "connection"
            | "content-length"
            | "cookie"
            | "cookie2"
            | "date"
            | "dnt"
            | "expect"
            | "host"
            | "keep-alive"
            | "origin"
            | "permissions-policy"
            | "referer"
            | "set-cookie"
            | "set-cookie2"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "user-agent"
            | "via" => true,
            "x-http-method" | "x-http-method-override" | "x-method-override" => {
                value.split(',').any(|m| forbidden_method(m.trim_matches([' ', '\t'])))
            }
            _ => false,
        }
}

pub(super) fn simple_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "POST")
}

fn unsafe_byte(b: u8) -> bool {
    (b < 0x20 && b != b'\t') || b == 0x7f || b"\"():<>?@[\\]{}".contains(&b)
}

fn simple_range(value: &str) -> bool {
    let Some((start, end)) = value.strip_prefix("bytes=").and_then(|s| s.split_once('-')) else { return false };
    if start.is_empty() || !start.bytes().chain(end.bytes()).all(|c| c.is_ascii_digit()) {
        return false;
    }
    if end.is_empty() {
        return true;
    }
    let (start, end) = (start.trim_start_matches('0'), end.trim_start_matches('0'));
    (start.len(), start) <= (end.len(), end)
}

pub(super) fn simple_header(name: &str, value: &str) -> bool {
    value.len() <= 128
        && match name {
            "accept" => !value.bytes().any(unsafe_byte),
            "accept-language" | "content-language" => {
                value.bytes().all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b))
            }
            "content-type" => {
                !value.bytes().any(unsafe_byte)
                    && value.split(';').next().is_some_and(|typ| {
                        ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"]
                            .iter()
                            .any(|safe| typ.trim_matches([' ', '\t']).eq_ignore_ascii_case(safe))
                    })
            }
            "range" => simple_range(value),
            _ => false,
        }
}

pub(super) fn unsafe_names(headers: &[(String, String)]) -> Vec<&str> {
    let mut unsafe_names = Vec::new();
    let mut safe_names = Vec::new();
    let mut safe_bytes = 0usize;
    for (name, value) in headers {
        if simple_header(name, value) {
            safe_names.push(name.as_str());
            safe_bytes = safe_bytes.saturating_add(value.len());
        } else {
            unsafe_names.push(name.as_str());
        }
    }
    if safe_bytes > 1024 {
        unsafe_names.extend(safe_names);
    }
    unsafe_names.sort_unstable();
    unsafe_names.dedup();
    unsafe_names
}

pub(super) fn origin_value(origin: Option<&str>) -> &str {
    origin.unwrap_or("null")
}

pub(super) fn matches_origin(origin: Option<&str>, url: &Url) -> bool {
    origin.is_some_and(|origin| origin != "null" && url.origin().ascii_serialization() == origin)
}

pub(super) fn kind(mode: Mode, cross_origin: bool) -> Result<RespKind, String> {
    Ok(match (mode, cross_origin) {
        (Mode::SameOrigin, true) => return Err("cross-origin request blocked by same-origin mode".into()),
        (Mode::Cors, true) => RespKind::Cors,
        (Mode::NoCors, true) => RespKind::Opaque,
        _ => RespKind::Basic,
    })
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let values = headers.get_all(name);
    let mut values = values.iter();
    let first = values.next()?.to_str().ok()?.trim_matches([' ', '\t']);
    if values.next().is_some() { None } else { Some(first) }
}

pub(super) fn check(headers: &HeaderMap, origin: Option<&str>, creds: Creds) -> Result<(), String> {
    let allowed = single_header(headers, "access-control-allow-origin");
    if !(allowed == Some(origin_value(origin)) || (allowed == Some("*") && creds != Creds::Include)) {
        return Err("CORS: origin is not allowed".into());
    }
    if creds == Creds::Include && single_header(headers, "access-control-allow-credentials") != Some("true") {
        return Err("CORS: credentials are not allowed".into());
    }
    Ok(())
}

fn header_list<'a>(headers: &'a HeaderMap, name: &str) -> Option<Vec<&'a str>> {
    let mut result = Vec::new();
    for value in headers.get_all(name).iter() {
        for item in value.to_str().ok()?.split(',') {
            let item = item.trim_matches([' ', '\t']);
            if !item.is_empty() {
                if !token(item) {
                    return None;
                }
                result.push(item);
            }
        }
    }
    Some(result)
}

pub(super) fn filter(headers: &HeaderMap, kind: RespKind, creds: Creds, script: bool) -> Vec<(String, String)> {
    if matches!(kind, RespKind::Opaque | RespKind::OpaqueRedirect) {
        return Vec::new();
    }
    let exposed = if kind == RespKind::Cors {
        header_list(headers, "access-control-expose-headers").unwrap_or_default()
    } else {
        Vec::new()
    };
    let all = kind == RespKind::Basic || (creds != Creds::Include && exposed.contains(&"*"));
    headers
        .iter()
        .filter_map(|(name, value)| {
            let name = name.as_str();
            if matches!(name, "set-cookie" | "set-cookie2") {
                return None;
            }
            if all
                || (script && name == "x-content-type-options")
                || matches!(
                    name,
                    "cache-control"
                        | "content-language"
                        | "content-length"
                        | "content-type"
                        | "expires"
                        | "last-modified"
                        | "pragma"
                )
                || exposed.iter().any(|h| h.eq_ignore_ascii_case(name))
            {
                Some((name.into(), String::from_utf8_lossy(value.as_bytes()).into_owned()))
            } else {
                None
            }
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Cache(Vec<Grant>);

struct Grant {
    origin: String,
    url: Url,
    partition: Option<String>,
    credentials: bool,
    expires: Instant,
    methods: Vec<String>,
    headers: Vec<String>,
}

impl Grant {
    fn allows(&self, creds: Creds, method: &str, names: &[&str]) -> bool {
        let wildcard = creds != Creds::Include;
        let method_ok = simple_method(method) || self.methods.iter().any(|m| m == method || (wildcard && m == "*"));
        method_ok
            && names.iter().all(|name| {
                self.headers.iter().any(|h| h.as_str() == *name || (wildcard && h == "*" && *name != "authorization"))
            })
    }

    fn matches(&self, origin: &str, url: &Url, partition: Option<&str>) -> bool {
        self.origin == origin && self.url == *url && self.partition.as_deref() == partition
    }
}

#[derive(Clone, Copy)]
pub(super) struct Preflight<'a> {
    pub origin: &'a str,
    pub url: &'a Url,
    pub partition: Option<&'a str>,
    pub creds: Creds,
    pub method: &'a str,
    pub names: &'a [&'a str],
}

impl Cache {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn allows(&mut self, request: Preflight<'_>) -> bool {
        let Preflight { origin, url, partition, creds, method, names } = request;
        let now = Instant::now();
        self.0.retain(|grant| grant.expires > now);
        self.0.iter().any(|grant| {
            grant.matches(origin, url, partition)
                && (creds != Creds::Include || grant.credentials)
                && grant.allows(creds, method, names)
        })
    }

    pub fn validate_and_cache(&mut self, headers: &HeaderMap, request: Preflight<'_>) -> Result<(), String> {
        let Preflight { origin, url, partition, creds, method, names } = request;
        check(headers, Some(origin), creds)?;
        let methods = header_list(headers, "access-control-allow-methods").ok_or("CORS: invalid allowed methods")?;
        let headers_allowed =
            header_list(headers, "access-control-allow-headers").ok_or("CORS: invalid allowed headers")?;
        let age =
            single_header(headers, "access-control-max-age").and_then(|s| s.parse::<u64>().ok()).unwrap_or(5).min(7200);
        let grant = Grant {
            origin: origin.into(),
            url: url.clone(),
            partition: partition.map(str::to_owned),
            credentials: creds == Creds::Include,
            expires: Instant::now() + Duration::from_secs(age),
            methods: methods.into_iter().map(str::to_owned).collect(),
            headers: headers_allowed.into_iter().map(str::to_ascii_lowercase).collect(),
        };
        if !grant.allows(creds, method, names) {
            return Err("CORS: requested method or headers are not allowed".into());
        }
        if age != 0 {
            self.0.retain(|g| !(g.matches(origin, url, partition) && g.credentials == grant.credentials));
            if self.0.len() >= 256 {
                self.0.remove(0);
            }
            self.0.push(grant);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ureq::http::HeaderValue;

    #[test]
    fn header_safelist_and_wildcard() {
        let mut headers = HeaderMap::new();
        headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
        headers.insert("access-control-allow-methods", HeaderValue::from_static("*"));
        headers.insert("access-control-allow-headers", HeaderValue::from_static("*"));
        let mut cache = Cache::default();
        let url = Url::parse("https://target.example/resource").unwrap();
        let origin = "https://source.example";
        let request =
            Preflight { origin, url: &url, partition: None, creds: Creds::Omit, method: "PUT", names: &["x-demo"] };
        assert!(cache.validate_and_cache(&headers, request).is_ok());
        assert!(cache.allows(Preflight { method: "DELETE", names: &["x-other"], ..request }));
        assert!(!cache.allows(Preflight { names: &["authorization"], ..request }));
        assert!(!cache.allows(Preflight { creds: Creds::Include, ..request }));
        assert!(check(&headers, Some(origin), Creds::Include).is_err());
        assert!(simple_header("range", "bytes=1-2"));
        assert!(!simple_header("range", "bytes=2-1"));
        assert!(!simple_header("range", "bytes=1-,2-"));
        assert!(!simple_header("content-type", "application/json"));
        assert!(!simple_header("content-type", "text/plain; char=\"utf-8\""));
        assert!(forbidden_header("sec-fetch-site", "same-origin"));
        assert!(forbidden_header("x-http-method-override", "GET, TRACE"));
    }
}
