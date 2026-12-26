use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

const PER_DOMAIN: usize = 180;
const TOTAL: usize = 3000;
const MAX_COOKIE_SIZE: usize = 4096;
const MAX_AGE: i64 = 400 * 24 * 60 * 60;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum SameSite {
    Strict,
    #[default]
    Lax,
    None,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub expires: Option<i64>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    pub host_only: bool,
    #[serde(skip)]
    registrable_len: usize,
    #[serde(skip)]
    last_used: Cell<u64>,
}

pub struct CookieSnapshot(Vec<Cookie>);

impl CookieSnapshot {
    pub fn save(&self, path: impl AsRef<Path>) -> io::Result<()> {
        save_cookie_file(&self.0, path.as_ref())
    }
}

#[derive(Default)]
pub struct Jar {
    cookies: Vec<Cookie>,
    clock: Cell<u64>,
    pub dirty: bool,
}

impl Jar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn header_for(&self, url: &Url, top_site: Option<&Url>, is_navigation_get: bool) -> Option<String> {
        self.header_for_context(url, top_site.is_none_or(|site| same_site(site, url)), is_navigation_get)
    }

    pub(crate) fn header_for_context(&self, url: &Url, same_site: bool, navigation_get: bool) -> Option<String> {
        self.header(url, false, same_site, navigation_get)
    }

    pub fn document_cookie(&self, url: &Url) -> String {
        self.document_cookie_for_context(url, true)
    }

    pub(crate) fn document_cookie_for_context(&self, url: &Url, same_site: bool) -> String {
        self.header(url, true, same_site, false).unwrap_or_default()
    }

    fn header(&self, url: &Url, document: bool, same_site: bool, navigation_get: bool) -> Option<String> {
        let host = url.host_str()?;
        let secure = secure_url(url);
        let now = now();
        let mut selected: Vec<_> = self
            .cookies
            .iter()
            .filter(|cookie| {
                !cookie.expired(now)
                    && (!cookie.secure || secure)
                    && (!document || !cookie.http_only)
                    && (host == cookie.domain || (!cookie.host_only && domain_matches(host, &cookie.domain)))
                    && path_matches(url.path(), &cookie.path)
                    && (same_site
                        || cookie.same_site == SameSite::None
                        || (navigation_get && cookie.same_site == SameSite::Lax))
            })
            .collect();
        if selected.is_empty() {
            return None;
        }
        selected.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
        let tick = self.tick();
        let mut header = String::new();
        for cookie in selected {
            if !header.is_empty() {
                header.push_str("; ");
            }
            if !cookie.name.is_empty() {
                header.push_str(&cookie.name);
                header.push('=');
            }
            header.push_str(&cookie.value);
            cookie.last_used.set(tick);
        }
        Some(header)
    }

    pub fn set(&mut self, url: &Url, set_cookie: &str, from_http: bool, same_site_ok: bool) {
        let Some(host) = url.host_str() else { return };
        if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return;
        }
        let mut parts = set_cookie.split(';');
        let first = parts.next().unwrap_or_default();
        let (name, value) = first.split_once('=').unwrap_or(("", first));
        let (name, value) = (trim(name), trim(value));
        if !valid_pair(name, value) {
            return;
        }
        let mut domain = None;
        let mut domain_attribute = false;
        let mut path = None;
        let mut secure = false;
        let mut http_only = false;
        let mut site = SameSite::Lax;
        let mut expires = None;
        let mut age = None;
        for attr in parts {
            let (key, val) = attr.split_once('=').unwrap_or((attr, ""));
            let (key, val) = (trim(key), trim(val));
            if val.len() > 1024 {
                continue;
            }
            if key.eq_ignore_ascii_case("domain") {
                domain_attribute = true;
                if !val.is_empty() {
                    domain = Some(val);
                }
            } else if key.eq_ignore_ascii_case("path") {
                path = Some(val);
            } else if key.eq_ignore_ascii_case("secure") {
                secure = true;
            } else if key.eq_ignore_ascii_case("httponly") {
                http_only = true;
            } else if key.eq_ignore_ascii_case("samesite") {
                site = parse_same_site(val);
            } else if key.eq_ignore_ascii_case("expires") {
                expires = cookie_date(val).or(expires);
            } else if key.eq_ignore_ascii_case("max-age") {
                age = max_age(val).or(age);
            }
        }
        if (secure && !secure_url(url))
            || (!from_http && http_only)
            || (site == SameSite::None && !secure)
            || (!same_site_ok && site != SameSite::None)
        {
            return;
        }
        if !prefix_ok(name, value, secure, !domain_attribute, path == Some("/")) {
            return;
        }
        let (domain, host_only) = if let Some(raw) = domain {
            let Some(domain) = canonical_domain(raw) else { return };
            if !domain_matches(host, &domain) {
                return;
            }
            if public_suffix(&domain) {
                if domain != host {
                    return;
                }
                (domain, true)
            } else {
                (domain, false)
            }
        } else {
            (host.to_owned(), true)
        };
        let path = path.filter(|p| p.starts_with('/')).unwrap_or_else(|| default_path(url.path()));
        let now = now();
        let expires = age.map(|age| now.saturating_add(age)).or(expires).map(|t| t.min(now + MAX_AGE));
        self.store(
            Cookie {
                name: name.into(),
                value: value.into(),
                domain,
                path: path.into(),
                expires,
                secure,
                http_only,
                same_site: site,
                host_only,
                registrable_len: 0,
                last_used: Cell::new(0),
            },
            from_http,
            secure_url(url),
            now,
        );
    }

    fn store(&mut self, mut cookie: Cookie, from_http: bool, secure_source: bool, now: i64) -> bool {
        self.retain(|c| !c.expired(now));
        if !secure_source
            && !cookie.secure
            && self.cookies.iter().any(|c| {
                c.secure
                    && c.name == cookie.name
                    && path_matches(&cookie.path, &c.path)
                    && (domain_matches(&c.domain, &cookie.domain) || domain_matches(&cookie.domain, &c.domain))
            })
        {
            return false;
        }
        let index = self.cookies.iter().position(|c| {
            c.name == cookie.name
                && c.domain == cookie.domain
                && c.path == cookie.path
                && c.host_only == cookie.host_only
        });
        if !from_http && index.is_some_and(|i| self.cookies[i].http_only) {
            return false;
        }
        if cookie.expired(now) {
            if let Some(i) = index {
                self.cookies.remove(i);
                self.dirty = true;
            }
            return true;
        }
        cookie.registrable_len = registrable_domain(&cookie.domain).len();
        cookie.last_used.set(self.tick());
        if let Some(i) = index {
            self.cookies[i] = cookie;
        } else {
            let registrable = cookie.registrable_domain();
            let matching = self.cookies.iter().enumerate().filter(|(_, c)| c.registrable_domain() == registrable);
            if matching.clone().count() >= PER_DOMAIN
                && let Some((i, _)) = matching.min_by_key(|(_, c)| (c.secure, c.last_used.get()))
            {
                self.cookies.remove(i);
            }
            self.cookies.push(cookie);
            if self.cookies.len() > TOTAL {
                self.evict_overflow();
            }
        }
        self.dirty = true;
        true
    }

    fn evict_overflow(&mut self) {
        let mut groups = HashMap::<&str, (usize, u64, usize)>::new();
        for (index, cookie) in self.cookies.iter().enumerate() {
            let age = cookie.last_used.get();
            let group = groups.entry(cookie.registrable_domain()).or_insert((0, age, index));
            group.0 += 1;
            if age < group.1 {
                (group.1, group.2) = (age, index);
            }
        }
        if let Some((_, _, index)) = groups
            .into_values()
            .max_by_key(|&(count, age, index)| (count, std::cmp::Reverse(age), std::cmp::Reverse(index)))
        {
            self.cookies.remove(index);
        }
    }

    fn tick(&self) -> u64 {
        let tick = self.clock.get().saturating_add(1);
        self.clock.set(tick);
        tick
    }

    fn retain(&mut self, f: impl FnMut(&Cookie) -> bool) {
        let old = self.cookies.len();
        self.cookies.retain(f);
        self.dirty |= old != self.cookies.len();
    }

    pub fn all(&self) -> &[Cookie] {
        &self.cookies
    }

    pub fn remove(&mut self, domain: &str, name: &str) {
        if let Some(domain) = canonical_domain(domain) {
            self.retain(|c| c.domain != domain || c.name != name);
        }
    }

    pub fn clear(&mut self, domain: Option<&str>) {
        match domain {
            Some(domain) => {
                if let Some(domain) = canonical_domain(domain) {
                    self.retain(|c| !domain_matches(&c.domain, &domain));
                }
            }
            None => self.retain(|_| false),
        }
    }

    pub fn clear_site(&mut self, host: Option<&str>) {
        let Some(host) = host else {
            self.retain(|_| false);
            return;
        };
        let host =
            canonical_domain(host).or_else(|| host.parse::<std::net::Ipv6Addr>().ok().map(|ip| format!("[{ip}]")));
        let Some(host) = host else { return };
        let site = registrable_domain(&host);
        self.retain(|cookie| cookie.registrable_domain() != site);
    }

    /// Mark the live jar dirty again if this snapshot cannot be queued or saved.
    pub fn take_dirty_snapshot(&mut self) -> Option<CookieSnapshot> {
        if !self.dirty {
            return None;
        }
        let now = now();
        self.retain(|cookie| !cookie.expired(now));
        let snapshot = CookieSnapshot(self.cookies.clone());
        self.dirty = false;
        Some(snapshot)
    }

    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(e) => return Err(e),
        };
        let cookies = read_cookie_file(BufReader::new(file))?;
        let mut jar = Self::new();
        let now = now();
        for cookie in cookies {
            jar.store_imported(cookie, now);
        }
        jar.dirty = false;
        Ok(jar)
    }

    pub fn save(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let now = now();
        self.retain(|c| !c.expired(now));
        save_cookie_file(&self.cookies, path.as_ref())?;
        self.dirty = false;
        Ok(())
    }

    pub fn import(&mut self, text: &str) -> Result<usize, String> {
        let now = now();
        let mut count = 0;
        if text.trim_start().starts_with('[') {
            let entries: Vec<ImportCookie> = serde_json::from_str(text).map_err(|e| cookie_json_error(&e))?;
            for entry in entries {
                let host_only = entry.host_only.unwrap_or_else(|| !entry.domain.starts_with('.'));
                let expires = entry
                    .expires
                    .and_then(|e| match e {
                        ImportExpiry::Number(value) => Some(value as i64),
                        ImportExpiry::Text(value) => value.parse().ok().or_else(|| cookie_date(&value)),
                    })
                    .filter(|&value| value != -1 && value != 0);
                if self.store_imported(
                    Cookie {
                        name: entry.name,
                        value: entry.value,
                        domain: entry.domain,
                        path: entry.path,
                        expires,
                        secure: entry.secure,
                        http_only: entry.http_only,
                        host_only,
                        same_site: entry.same_site.as_deref().map_or(SameSite::Lax, parse_same_site),
                        registrable_len: 0,
                        last_used: Cell::new(0),
                    },
                    now,
                ) {
                    count += 1;
                }
            }
        } else {
            let mut entries = Vec::new();
            for (i, original) in text.lines().enumerate() {
                let (line, http_only) = if let Some(line) = original.strip_prefix("#HttpOnly_") {
                    (line, true)
                } else if original.starts_with('#') || original.trim().is_empty() {
                    continue;
                } else {
                    (original, false)
                };
                let mut fields = line.splitn(7, '\t');
                let (Some(domain), Some(subdomains), Some(path), Some(secure), Some(expires), Some(name), Some(value)) = (
                    fields.next(),
                    fields.next(),
                    fields.next(),
                    fields.next(),
                    fields.next(),
                    fields.next(),
                    fields.next(),
                ) else {
                    return Err(format!(
                        "Netscape cookie field count at line {}, column {}",
                        i + 1,
                        original.len() + 1
                    ));
                };
                let expires_column =
                    original.len() - line.len() + domain.len() + subdomains.len() + path.len() + secure.len() + 5;
                let expires: i64 = expires.parse().map_err(|_| {
                    format!("Netscape cookie invalid expiry at line {}, column {expires_column}", i + 1)
                })?;
                entries.push(Cookie {
                    name: name.into(),
                    value: value.into(),
                    domain: domain.into(),
                    path: path.into(),
                    expires: (expires != 0).then_some(expires),
                    secure: secure.eq_ignore_ascii_case("TRUE"),
                    http_only,
                    host_only: !subdomains.eq_ignore_ascii_case("TRUE"),
                    same_site: SameSite::Lax,
                    registrable_len: 0,
                    last_used: Cell::new(0),
                });
            }
            for entry in entries {
                if self.store_imported(entry, now) {
                    count += 1;
                }
            }
        }
        Ok(count)
    }

    fn store_imported(&mut self, mut cookie: Cookie, now: i64) -> bool {
        let Some(domain) = canonical_domain(&cookie.domain) else { return false };
        if (!cookie.host_only && public_suffix(&domain))
            || !valid_pair(&cookie.name, &cookie.value)
            || !cookie.path.starts_with('/')
            || cookie.path.len() > 1024
            || cookie.expired(now)
            || (cookie.same_site == SameSite::None && !cookie.secure)
            || !prefix_ok(&cookie.name, &cookie.value, cookie.secure, cookie.host_only, cookie.path == "/")
        {
            return false;
        }
        cookie.domain = domain;
        self.store(cookie, true, true, now)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ImportExpiry {
    Number(f64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportCookie {
    name: String,
    value: String,
    domain: String,
    #[serde(default = "root_path")]
    path: String,
    #[serde(alias = "expirationDate")]
    expires: Option<ImportExpiry>,
    #[serde(default)]
    http_only: bool,
    #[serde(default)]
    secure: bool,
    same_site: Option<String>,
    host_only: Option<bool>,
}

fn root_path() -> String {
    "/".into()
}

impl Cookie {
    fn registrable_domain(&self) -> &str {
        let domain = self.domain.trim_end_matches('.');
        &domain[domain.len() - self.registrable_len..]
    }

    fn expired(&self, now: i64) -> bool {
        self.expires.is_some_and(|expires| expires <= now)
    }
}

fn save_cookie_file(cookies: &[Cookie], path: &Path) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing cookie file name"))?);
    name.push(format!(".{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let tmp = path.with_file_name(name);
    let file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = (|| {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, cookies)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn read_cookie_file(reader: impl Read) -> io::Result<Vec<Cookie>> {
    serde_json::from_reader(reader).map_err(|error| {
        io::Error::new(error.io_error_kind().unwrap_or(io::ErrorKind::InvalidData), cookie_json_error(&error))
    })
}

fn cookie_json_error(error: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let kind = match error.classify() {
        Category::Io => "I/O failure",
        Category::Data => "invalid data",
        Category::Syntax => "invalid syntax",
        Category::Eof => "unexpected end",
    };
    format!("cookie JSON {kind} at line {}, column {}", error.line(), error.column())
}

fn trim(v: &str) -> &str {
    v.trim_matches([' ', '\t'])
}

fn valid_pair(name: &str, value: &str) -> bool {
    !(name.is_empty() && value.is_empty())
        && name.len().saturating_add(value.len()) <= MAX_COOKIE_SIZE
        && (name.is_empty() || super::cors::token(name))
        && !value.bytes().any(|c| c < 0x20 || c == 0x7f || c == b';')
}

fn prefix_ok(name: &str, value: &str, secure: bool, host_only: bool, root: bool) -> bool {
    fn starts(s: &str, prefix: &str) -> bool {
        s.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    }
    if name.is_empty() && (starts(value, "__Host-") || starts(value, "__Secure-")) {
        return false;
    }
    (!starts(name, "__Secure-") || secure) && (!starts(name, "__Host-") || (secure && host_only && root))
}

fn canonical_domain(raw: &str) -> Option<String> {
    let domain = raw.strip_prefix('.').unwrap_or(raw);
    if domain.is_empty() || domain.starts_with('.') || domain.bytes().any(|c| c.is_ascii_whitespace() || c == b'%') {
        return None;
    }
    Some(Host::parse(domain).ok()?.to_string())
}

fn ip(host: &str) -> bool {
    host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok()
}

fn public_suffix(domain: &str) -> bool {
    !ip(domain) && psl::suffix_str(domain).is_some_and(|suffix| suffix == domain.trim_end_matches('.'))
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain || (!ip(host) && host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))
}

fn path_matches(path: &str, cookie: &str) -> bool {
    path.strip_prefix(cookie).is_some_and(|tail| tail.is_empty() || cookie.ends_with('/') || tail.starts_with('/'))
}

fn default_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) if i > 0 && path.starts_with('/') => &path[..i],
        _ => "/",
    }
}

fn secure_url(url: &Url) -> bool {
    matches!(url.scheme(), "https" | "wss")
}

fn registrable_domain(host: &str) -> &str {
    let host = host.trim_end_matches('.');
    if ip(host) { host } else { psl::domain_str(host).unwrap_or(host) }
}

pub(crate) fn same_site_context(url: &Url, origin: Option<&str>, top_site: Option<&Url>) -> bool {
    if let Some(origin) = origin {
        let Ok(origin) = Url::parse(origin) else { return false };
        same_site_urls(url, Some(&origin), top_site)
    } else {
        same_site_urls(url, None, top_site)
    }
}

pub(super) fn same_site_urls(url: &Url, source: Option<&Url>, top_site: Option<&Url>) -> bool {
    source.is_none_or(|source| same_site(source, url)) && top_site.is_none_or(|top| same_site(top, url))
}

pub(super) fn same_site(a: &Url, b: &Url) -> bool {
    let scheme = |url: &Url| match url.scheme() {
        "https" | "wss" => Some(true),
        "http" | "ws" => Some(false),
        _ => None,
    };
    matches!((scheme(a), scheme(b), a.host_str(), b.host_str()),
        (Some(x), Some(y), Some(a), Some(b)) if x == y && registrable_domain(a) == registrable_domain(b))
}

fn parse_same_site(s: &str) -> SameSite {
    if s.eq_ignore_ascii_case("strict") {
        SameSite::Strict
    } else if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("no_restriction") {
        SameSite::None
    } else {
        SameSite::Lax
    }
}

pub(super) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64)
}

fn max_age(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if s.starts_with('-') { Some(0) } else { Some(s.parse::<i64>().unwrap_or(MAX_AGE).min(MAX_AGE)) }
}

pub(super) fn cookie_date(s: &str) -> Option<i64> {
    fn number(s: &[u8], min: usize, max: usize) -> Option<i64> {
        let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
        if !(min..=max).contains(&len) {
            return None;
        }
        Some(s[..len].iter().fold(0, |n, &c| n * 10 + i64::from(c - b'0')))
    }
    let mut time = None;
    let mut day = None;
    let mut month = None;
    let mut year = None;
    for token in s.as_bytes().split(|&c| matches!(c, b'\t' | 0x20..=0x2f | 0x3b..=0x40 | 0x5b..=0x60 | 0x7b..=0x7e)) {
        if time.is_none() {
            let mut parts = token.split(|&c| c == b':');
            if let (Some(h), Some(m), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next())
                && h.iter().chain(m).all(|c| c.is_ascii_digit())
                && let (Some(h), Some(m), Some(s)) = (number(h, 1, 2), number(m, 1, 2), number(s, 1, 2))
            {
                time = Some((h, m, s));
                continue;
            }
        }
        if day.is_none()
            && let Some(value) = number(token, 1, 2)
        {
            day = Some(value);
            continue;
        }
        if month.is_none()
            && let Some(prefix) = token.get(..3)
            && let Some(i) =
                [b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec"]
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(prefix))
        {
            month = Some(i as i64 + 1);
            continue;
        }
        if year.is_none() {
            year = number(token, 2, 4);
        }
    }
    let (h, min, sec) = time?;
    let (y, m, d) = (year?, month?, day?);
    let y = match y {
        70..=99 => y + 1900,
        0..=69 => y + 2000,
        _ => y,
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let last_day = match m {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if y < 1601 || !(1..=last_day).contains(&d) || h > 23 || min > 59 || sec > 59 {
        return None;
    }
    let years = y - 1;
    let days = years * 365 + years / 4 - years / 100
        + years / 400
        + [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][m as usize - 1]
        + i64::from(leap && m > 2)
        + d
        - 1
        - 719_162;
    Some(days * 86400 + h * 3600 + min * 60 + sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_rules() {
        let url = Url::parse("https://a.example.com/dir/page").unwrap();
        let matched = Url::parse("https://b.example.com/dir/page").unwrap();
        let insecure = Url::parse("http://a.example.com/dir/page").unwrap();
        let foreign = Url::parse("https://other.net/").unwrap();
        for (line, http, accepted, visible, sibling, insecure_sent, cross) in [
            ("a=1; Domain=.example.com", true, true, true, true, true, false),
            ("a=1; Domain=com", true, false, false, false, false, false),
            ("a=1; Domain=ple.com", true, false, false, false, false, false),
            ("a=1; HttpOnly", true, true, false, false, true, false),
            ("a=1; HttpOnly", false, false, false, false, false, false),
            ("a=1; SameSite=None", true, false, false, false, false, false),
            ("a=1; SameSite=None; Secure", true, true, true, false, false, true),
            ("__Host-a=1; Secure; Path=/", true, true, true, false, false, false),
            ("__host-a=1; Secure; Domain=a.example.com; Path=/", true, false, false, false, false, false),
            ("__Host-a=1; Secure", true, false, false, false, false, false),
            ("__Secure-a=1; Path=/", true, false, false, false, false, false),
            ("a=1; Max-Age=0", true, false, false, false, false, false),
        ] {
            let mut jar = Jar::new();
            jar.set(&url, line, http, true);
            assert_eq!(jar.header_for(&url, None, false).is_some(), accepted, "{line}");
            assert_eq!(!jar.document_cookie(&url).is_empty(), visible, "{line}");
            assert_eq!(jar.header_for(&matched, None, false).is_some(), sibling, "{line}");
            assert_eq!(jar.header_for(&insecure, None, false).is_some(), insecure_sent, "{line}");
            assert_eq!(jar.header_for(&url, Some(&foreign), false).is_some(), cross, "{line}");
        }
    }

    #[test]
    fn same_site_paths_and_http_only_replacement() {
        let mut jar = Jar::new();
        let url = Url::parse("https://a.example.com/dir/a").unwrap();
        let different_path = Url::parse("https://a.example.com/directory").unwrap();
        let foreign = Url::parse("https://example.net/").unwrap();
        jar.set(&url, "a=protected; HttpOnly; SameSite=Strict", true, true);
        jar.set(&url, "a=deleted; Max-Age=0", false, true);
        jar.set(&url, "a=wide; Path=/", true, true);
        assert_eq!(jar.document_cookie(&url), "a=wide");
        assert_eq!(jar.header_for(&url, None, false).as_deref(), Some("a=protected; a=wide"));
        assert_eq!(jar.header_for(&different_path, None, false).as_deref(), Some("a=wide"));
        assert_eq!(jar.header_for(&url, Some(&foreign), true).as_deref(), Some("a=wide"));
    }

    #[test]
    fn cross_site_document_and_websocket_omit_lax_and_strict_cookies() {
        let mut jar = Jar::new();
        let document = Url::parse("https://sub.example.com/").unwrap();
        let websocket = Url::parse("wss://socket.sub.example.com/").unwrap();
        let top = Url::parse("https://example.net/").unwrap();
        jar.set(&document, "lax=yes; Domain=example.com", true, true);
        jar.set(&document, "strict=yes; Domain=example.com; SameSite=Strict", true, true);
        jar.set(&document, "explicit=yes; Domain=example.com; SameSite=None; Secure", true, true);
        assert!(same_site_context(&websocket, Some("https://sub.example.com"), Some(&document)));
        assert!(!same_site_context(&websocket, Some("null"), Some(&document)));
        let same_site = same_site_context(&websocket, Some("https://sub.example.com"), Some(&top));
        assert_eq!(jar.header_for_context(&websocket, same_site, false).as_deref(), Some("explicit=yes"));
        assert_eq!(jar.document_cookie_for_context(&document, same_site), "explicit=yes");
    }

    #[test]
    fn evicts_from_registrable_domains_without_displacing_other_logins() {
        let mut jar = Jar::new();
        let login = Url::parse("https://portal.example.org/").unwrap();
        jar.set(&login, "session=keep; Secure", true, true);
        for i in 0..=PER_DOMAIN {
            let host = Url::parse(&format!("https://h{i}.test.co.uk/")).unwrap();
            jar.set(&host, "entry=1", true, true);
        }
        let evicted = Url::parse("https://h0.test.co.uk/").unwrap();
        assert!(jar.header_for(&evicted, None, false).is_none());
        for i in 0..TOTAL - PER_DOMAIN {
            let host = Url::parse(&format!("https://site{i}.example/")).unwrap();
            jar.set(&host, "entry=1", true, true);
        }
        let old_heavy_site = Url::parse("https://h1.test.co.uk/").unwrap();
        assert!(jar.header_for(&old_heavy_site, None, false).is_none());
        assert_eq!(jar.header_for(&login, None, false).as_deref(), Some("session=keep"));
    }

    #[test]
    fn clear_site_does_not_cross_public_suffix_ip_or_single_label_boundaries() {
        let mut jar = Jar::new();
        let urls = [
            "https://a.shop.co.uk/",
            "https://b.shop.co.uk/",
            "https://another.co.uk/",
            "https://co.uk/",
            "http://localhost/",
            "http://dev.localhost/",
            "http://[::1]/",
            "http://[::2]/",
            "http://127.0.0.1/",
            "http://127.0.0.2/",
        ]
        .map(|url| Url::parse(url).unwrap());
        for url in &urls {
            jar.set(url, "session=present", true, true);
        }

        jar.clear_site(Some("CO.UK"));
        assert_eq!(jar.document_cookie(&urls[0]), "session=present");
        assert_eq!(jar.document_cookie(&urls[3]), "");
        jar.clear_site(Some("A.Shop.CO.UK."));
        assert_eq!(jar.document_cookie(&urls[0]), "");
        assert_eq!(jar.document_cookie(&urls[1]), "");
        assert_eq!(jar.document_cookie(&urls[2]), "session=present");

        jar.clear_site(Some("localhost"));
        jar.clear_site(Some("::1"));
        jar.clear_site(Some("127.0.0.1"));
        for pair in urls[4..].as_chunks::<2>().0 {
            assert_eq!(jar.document_cookie(&pair[0]), "");
            assert_eq!(jar.document_cookie(&pair[1]), "session=present");
        }
        jar.clear_site(None);
        assert!(urls.iter().all(|url| jar.document_cookie(url).is_empty()));
    }

    #[test]
    fn cookie_snapshot_omits_expired_entries_and_survives_later_changes() {
        let mut jar = Jar::new();
        let url = Url::parse("https://example.org/").unwrap();
        jar.set(&url, "live=first", true, true);
        jar.set(&url, "expired=skip", true, true);
        jar.cookies.iter_mut().find(|cookie| cookie.name == "expired").unwrap().expires = Some(0);

        let snapshot = jar.take_dirty_snapshot().unwrap();
        jar.set(&url, "live=updated", true, true);
        let newer = jar.take_dirty_snapshot().unwrap();
        jar.clear_site(None);
        let cleared = jar.take_dirty_snapshot().unwrap();

        assert_eq!(
            snapshot.0.iter().map(|c| (c.name.as_str(), c.value.as_str())).collect::<Vec<_>>(),
            [("live", "first")]
        );
        assert_eq!(newer.0[0].value, "updated");
        assert!(cleared.0.is_empty());
        assert!(jar.take_dirty_snapshot().is_none());
    }

    #[test]
    fn malformed_cookie_files_never_disclose_values() {
        let untrusted = "secret-do-not-print";
        let import = format!(r#"[{{"name":"a","value":"b","domain":"example.org","secure":"{untrusted}"}}]"#);
        let saved = format!(r#"[{{"name":"a","value":"b","domain":"example.org","path":"/","secure":"{untrusted}"}}]"#);
        let netscape = format!("example.org\tFALSE\t/\tTRUE\t{untrusted}\ta\tb");
        let mut jar = Jar::new();
        let load_error = read_cookie_file(saved.as_bytes()).unwrap_err().to_string();
        for error in [jar.import(&import).unwrap_err(), load_error, jar.import(&netscape).unwrap_err()] {
            assert!(!error.contains(untrusted));
            assert!(error.contains("line 1, column"));
        }
    }

    #[test]
    fn dates_and_import() {
        for date in ["Wed, 09 Jun 2021 10:18:14 GMT", "Wednesday, 09-Jun-21 10:18:14 GMT", "Wed Jun 9 10:18:14 2021"] {
            assert_eq!(cookie_date(date), Some(1_623_233_894), "{date}");
        }
        assert_eq!(cookie_date("Fri, 30 Feb 2024 00:00:00 GMT"), None);
        let mut jar = Jar::new();
        assert_eq!(jar.import("#HttpOnly_.example.com\tTRUE\t/\tTRUE\t0\tsid\tsecret").unwrap(), 1);
        assert_eq!(
            jar.import(r#"[{"name":"a","value":"1","domain":"a.example.com","expirationDate":4102444800.5}]"#).unwrap(),
            1
        );
        let url = Url::parse("https://a.example.com/").unwrap();
        assert_eq!(jar.header_for(&url, None, false).as_deref(), Some("sid=secret; a=1"));
        assert_eq!(jar.document_cookie(&url), "a=1");
    }
}
