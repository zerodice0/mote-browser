use super::{FrameHost, FrameId, Hub};
use crate::net::{self, Chunk, Head, Mode, Request, RespKind};
use encoding_rs::{CoderResult, Encoding, UTF_8, WINDOWS_1252};
use html5ever::tokenizer::{
    BufferQueue, EndTag, StartTag, Tag, Token, TokenSink, TokenSinkResult, Tokenizer, states::RawKind,
};
use std::{cell::RefCell, collections::HashMap, fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt};
use url::Url;

pub(super) const LIMIT: usize = 64 * 1024 * 1024;

pub(super) fn cli_url(input: &str) -> Result<Url, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Empty URL".into());
    }
    if input.contains("://") && !input.starts_with("//") {
        return Url::parse(input).map_err(|e| e.to_string());
    }
    let (input, relative) = input.strip_prefix("//").map_or((input, false), |input| (input, true));
    let authority = input.split(['/', '?', '#']).next().unwrap_or(input);
    if authority.parse::<std::net::Ipv6Addr>().is_ok() {
        return Url::parse(&format!("http://[{authority}]{}", &input[authority.len()..])).map_err(|e| e.to_string());
    }
    let host = if authority.starts_with('[') {
        authority.split_once(']').map_or(authority, |(host, _)| &host[1..])
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    if host.eq_ignore_ascii_case("localhost")
        || host.ends_with(".localhost")
        || host.parse::<std::net::IpAddr>().is_ok()
    {
        return Url::parse(&format!("http://{input}")).map_err(|e| e.to_string());
    }
    if !relative
        && !authority.split_once(':').is_some_and(|(name, port)| {
            !matches!(name, "javascript" | "data" | "blob" | "file" | "about") && port.parse::<u16>().is_ok()
        })
        && let Ok(url) = Url::parse(input)
        && !url.scheme().contains('.')
    {
        return Ok(url);
    }
    Url::parse(&format!("https://{input}")).map_err(|e| e.to_string())
}

pub(super) fn resolve(href: &str, base: &Url) -> Result<Url, String> {
    base.join(href).map_err(|e| e.to_string())
}

pub(super) fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn charset(content_type: &str) -> Option<&'static Encoding> {
    content_type.split(';').skip(1).find_map(|param| {
        let (key, value) = param.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| Encoding::for_label(value.trim().trim_matches(['\'', '"']).as_bytes()))
            .flatten()
    })
}

#[derive(Default)]
pub(super) struct Decoder {
    pending: Vec<u8>,
    decoder: Option<encoding_rs::Decoder>,
}

impl Decoder {
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        mime: &str,
        html: bool,
        last: bool,
    ) -> (Option<&'static str>, String) {
        let mut label = None;
        let input = if self.decoder.is_none() {
            let data = if self.pending.is_empty() {
                bytes
            } else {
                self.pending.extend_from_slice(bytes);
                &self.pending
            };
            let enc = Encoding::for_bom(data)
                .map(|(enc, _)| enc)
                .or_else(|| (data.len() >= 3 || last).then(|| charset(mime)).flatten())
                .or_else(|| (!html && (data.len() >= 3 || last)).then_some(UTF_8))
                .or_else(|| {
                    if !html {
                        return None;
                    }
                    let sample = &data[..data.len().min(1024)];
                    let scan = Scanner::new();
                    let output = scan.feed(&String::from_utf8_lossy(sample));
                    output.encoding.or_else(|| {
                        (last || data.len() >= 1024 || output.body)
                            .then(|| if std::str::from_utf8(sample).is_ok() { UTF_8 } else { WINDOWS_1252 })
                    })
                });
            let Some(enc) = enc else {
                if self.pending.is_empty() {
                    self.pending.extend_from_slice(bytes);
                }
                return (None, String::new());
            };
            label = Some(enc.name());
            self.decoder = Some(enc.new_decoder_with_bom_removal());
            data
        } else {
            bytes
        };
        let decoder = self.decoder.as_mut().expect("encoding selected before decode");
        let mut out = String::with_capacity(if input.is_empty() && !last {
            0
        } else if decoder.encoding() == UTF_8 {
            input.len().saturating_add(4)
        } else {
            input.len().saturating_mul(3).saturating_add(4)
        });
        let mut remainder = input;
        loop {
            let (status, read, _) = decoder.decode_to_string(remainder, &mut out, last);
            if status == CoderResult::InputEmpty {
                break;
            }
            remainder = &remainder[read..];
            out.reserve(remainder.len().saturating_mul(3).saturating_add(4));
        }
        self.pending = Vec::new();
        (label, out)
    }
}

pub(super) fn allows_frame(head: &Head, hub: &Hub, parent: FrameId) -> bool {
    let mut csp = false;
    for (name, value) in &head.headers {
        if !name.eq_ignore_ascii_case("content-security-policy") {
            continue;
        }
        for policy in value.split(',') {
            let Some(sources) = policy.split(';').find_map(|directive| {
                let mut words = directive.split_ascii_whitespace();
                words.next().filter(|name| name.eq_ignore_ascii_case("frame-ancestors")).map(|_| words)
            }) else {
                continue;
            };
            csp = true;
            if !ancestors_match(hub, parent, |ancestor| {
                sources.clone().any(|source| matches_ancestor(source, &head.url, ancestor))
            }) {
                return false;
            }
        }
    }
    if csp {
        return true;
    }
    for (name, value) in &head.headers {
        if !name.eq_ignore_ascii_case("x-frame-options") {
            continue;
        }
        for directive in value.split(',').map(str::trim) {
            if directive.eq_ignore_ascii_case("deny") {
                return false;
            }
            if directive.eq_ignore_ascii_case("sameorigin") {
                let origin = head.url.origin().ascii_serialization();
                if origin == "null" || !ancestors_match(hub, parent, |ancestor| ancestor == origin) {
                    return false;
                }
            }
        }
    }
    true
}

fn ancestors_match(hub: &Hub, parent: FrameId, mut matches: impl FnMut(&str) -> bool) -> bool {
    let mut id = parent;
    for _ in 0..64 {
        let Some(host) = hub.host(id) else {
            return false;
        };
        if !matches(host.origin.borrow().serial()) {
            return false;
        }
        let Some(parent) = host.parent else {
            return true;
        };
        id = parent;
    }
    false
}

fn matches_ancestor(source: &str, resource: &Url, ancestor: &str) -> bool {
    if source.eq_ignore_ascii_case("'self'") {
        return ancestor != "null" && ancestor == resource.origin().ascii_serialization();
    }
    let Ok(url) = Url::parse(ancestor) else {
        return false;
    };
    if source == "*" {
        return matches!(url.scheme(), "http" | "https");
    }
    let scheme_matches = |scheme: &str| {
        scheme.eq_ignore_ascii_case(url.scheme()) || scheme.eq_ignore_ascii_case("http") && url.scheme() == "https"
    };
    if let Some(scheme) = source.strip_suffix(':') {
        return scheme_matches(scheme);
    }
    let (scheme, authority) = source.split_once("://").unwrap_or((resource.scheme(), source));
    if !scheme_matches(scheme) {
        return false;
    }
    let (host_port, path) = authority.split_once('/').unwrap_or((authority, ""));
    if !path.is_empty() {
        return false;
    }
    let (host, port) = if let Some(close) = host_port.find(']').filter(|_| host_port.starts_with('[')) {
        let tail = &host_port[close + 1..];
        if !tail.is_empty() && !tail.starts_with(':') {
            return false;
        }
        (&host_port[..=close], tail.strip_prefix(':'))
    } else {
        host_port.rsplit_once(':').map_or((host_port, None), |(host, port)| (host, Some(port)))
    };
    let Some(actual) = url.host_str() else {
        return false;
    };
    let matches = if host == "*" {
        true
    } else if let Some(suffix) = host.strip_prefix("*.") {
        actual.len() > suffix.len()
            && actual.as_bytes()[actual.len() - suffix.len() - 1] == b'.'
            && actual.get(actual.len() - suffix.len()..).is_some_and(|end| end.eq_ignore_ascii_case(suffix))
    } else {
        actual.eq_ignore_ascii_case(host)
    };
    matches
        && match port {
            Some("*") => true,
            Some(port) => port.parse::<u16>().ok().zip(url.port_or_known_default()).is_some_and(|(a, b)| a == b),
            None => url.port().is_none(),
        }
}

pub(super) fn start_local(host: &FrameHost, req: &Request) -> Result<(Head, Vec<u8>), String> {
    let url = &req.url;
    let file_fetch = url.scheme() == "file" && req.dest == "empty";
    if (url.scheme() == "data" || file_fetch) && matches!(req.mode, Mode::SameOrigin)
        || file_fetch && matches!(req.mode, Mode::Cors)
    {
        return Err("Cross-origin request blocked".into());
    }
    if file_fetch && matches!(req.mode, Mode::NoCors) && host.can_read_file() {
        return Ok((
            Head {
                status: 0,
                status_text: String::new(),
                url: url.clone(),
                headers: Vec::new(),
                kind: RespKind::Opaque,
                redirected: false,
            },
            Vec::new(),
        ));
    }
    let (mime, body) = match url.scheme() {
        "file" => {
            if !host.can_read_file() {
                return Err("This document cannot access file URLs".into());
            }
            let path =
                url.to_file_path().map_err(|_| "Invalid file URL")?.canonicalize().map_err(|err| err.to_string())?;
            if !host.allows_file_path(&path) {
                return Err("File is outside the document directory".into());
            }
            let mime = match path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref() {
                Some("html" | "htm") => "text/html",
                Some("js" | "mjs") => "text/javascript",
                Some("css") => "text/css",
                Some("json") => "application/json",
                Some("svg") => "image/svg+xml",
                Some("xml") => "application/xml",
                Some("txt" | "md" | "csv") => "text/plain",
                _ if req.dest == "document" || req.dest == "iframe" => "application/octet-stream",
                _ => "text/plain",
            };
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .map_err(|err| err.to_string())?;
            if !file.metadata().map_err(|err| err.to_string())?.is_file() {
                return Err("Not a regular file".into());
            }
            let mut bytes = Vec::new();
            file.take((LIMIT + 1) as u64).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
            (mime.into(), bytes)
        }
        "data" => net::parse_data_url(url.as_str()).ok_or("Invalid data URL")?,
        "about" if matches!(url.path(), "blank" | "srcdoc") => ("text/html; charset=utf-8".into(), Vec::new()),
        "blob" => host.blob_bytes(url).ok_or("Blob URL is unavailable")?,
        _ => return Err(format!("Unsupported URL scheme: {}", url.scheme())),
    };
    if body.len() > LIMIT {
        return Err("Response exceeds 64 MB".into());
    }
    let head = Head {
        status: 200,
        status_text: "OK".into(),
        url: url.clone(),
        headers: vec![("content-type".into(), mime)],
        kind: RespKind::Basic,
        redirected: false,
    };
    Ok((head, body))
}

pub(super) fn local_chunks(result: Result<(Head, Vec<u8>), String>, mut deliver: impl FnMut(Chunk) -> bool) {
    match result {
        Ok((head, data)) => {
            if deliver(Chunk::Head(head)) && (data.is_empty() || deliver(Chunk::Data(data))) {
                deliver(Chunk::End);
            }
        }
        Err(error) => {
            deliver(Chunk::Error(error));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum ResourceKind {
    Script,
    Module,
    Style,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ResourceKey {
    pub(super) url: Url,
    pub(super) kind: ResourceKind,
    pub(super) cross: Option<bool>,
}

impl ResourceKey {
    pub(super) fn new(mut url: Url, kind: ResourceKind, cross: Option<bool>) -> Self {
        url.set_fragment(None);
        let cross = if kind == ResourceKind::Module { Some(cross.unwrap_or(false)) } else { cross };
        Self { url, kind, cross }
    }
}

#[derive(Default)]
struct ScannerState {
    template: usize,
    output: Scan,
}

#[derive(Default)]
pub(super) struct Scan {
    pub(super) tags: Vec<PreloadTag>,
    encoding: Option<&'static Encoding>,
    body: bool,
}

pub(super) enum PreloadTag {
    Base(String),
    Preconnect(String),
    Resource { href: String, kind: ResourceKind, cross: Option<bool> },
}

struct Sink(RefCell<ScannerState>);

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs.iter().find(|attr| &*attr.name.local == name).map(|attr| &*attr.value)
}

pub(super) fn script_kind(value: &str) -> Option<ResourceKind> {
    match value.trim().to_ascii_lowercase().as_str() {
        "module" => Some(ResourceKind::Module),
        ""
        | "text/javascript"
        | "application/javascript"
        | "application/ecmascript"
        | "text/ecmascript"
        | "application/x-ecmascript"
        | "application/x-javascript"
        | "text/javascript1.0"
        | "text/javascript1.1"
        | "text/javascript1.2"
        | "text/javascript1.3"
        | "text/javascript1.4"
        | "text/javascript1.5"
        | "text/jscript"
        | "text/livescript"
        | "text/x-ecmascript"
        | "text/x-javascript" => Some(ResourceKind::Script),
        _ => None,
    }
}

pub(super) fn check_resource_type(head: &Head, kind: ResourceKind, cross: bool) -> Result<(), String> {
    let mime =
        header(&head.headers, "content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let nosniff =
        header(&head.headers, "x-content-type-options").is_some_and(|v| v.trim().eq_ignore_ascii_case("nosniff"));
    let allowed = match kind {
        ResourceKind::Style => !(cross || nosniff) || mime == "text/css",
        ResourceKind::Script => {
            let blocked = matches!(mime.as_str(), "text/html" | "text/csv")
                || mime.starts_with("image/")
                || mime.starts_with("audio/")
                || mime.starts_with("video/")
                || mime.starts_with("font/");
            !blocked && (!nosniff || !mime.is_empty() && script_kind(&mime) == Some(ResourceKind::Script))
        }
        ResourceKind::Module => true,
    };
    allowed.then_some(()).ok_or_else(|| format!("Blocked resource MIME type {mime}: {}", head.url))
}

impl TokenSink for Sink {
    type Handle = ();
    fn process_token(&self, tok: Token, _: u64) -> TokenSinkResult<()> {
        let Token::TagToken(tag) = tok else { return TokenSinkResult::Continue };
        let mut state = self.0.borrow_mut();
        let name = &*tag.name;
        if tag.kind == EndTag {
            if name == "template" {
                state.template = state.template.saturating_sub(1);
            }
            if name == "head" {
                state.output.body = true;
            }
            return TokenSinkResult::Continue;
        }
        if tag.kind != StartTag {
            return TokenSinkResult::Continue;
        }
        if name == "template" {
            state.template = state.template.saturating_add(1);
        }
        if state.template == 0 {
            let cross = attribute(&tag, "crossorigin").map(|cross| cross.eq_ignore_ascii_case("use-credentials"));
            match name {
                "script" => {
                    if let (Some(href), Some(kind)) =
                        (attribute(&tag, "src"), script_kind(attribute(&tag, "type").unwrap_or("")))
                        && (kind == ResourceKind::Module || attribute(&tag, "nomodule").is_none())
                    {
                        state.output.tags.push(PreloadTag::Resource { href: href.to_owned(), kind, cross });
                    }
                }
                "link" => {
                    if let Some(href) = attribute(&tag, "href") {
                        let rel = attribute(&tag, "rel").unwrap_or("");
                        let has =
                            |value: &str| rel.split_ascii_whitespace().any(|word| word.eq_ignore_ascii_case(value));
                        let kind = if has("stylesheet") && attribute(&tag, "disabled").is_none() {
                            Some(ResourceKind::Style)
                        } else if has("modulepreload") {
                            Some(ResourceKind::Module)
                        } else if has("preload") {
                            match attribute(&tag, "as") {
                                Some(v) if v.eq_ignore_ascii_case("script") => Some(ResourceKind::Script),
                                Some(v) if v.eq_ignore_ascii_case("style") => Some(ResourceKind::Style),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        if has("preconnect") {
                            state.output.tags.push(PreloadTag::Preconnect(href.to_owned()));
                        }
                        if let Some(kind) = kind {
                            state.output.tags.push(PreloadTag::Resource { href: href.to_owned(), kind, cross });
                        }
                    }
                }
                "base" => {
                    if let Some(href) = attribute(&tag, "href") {
                        state.output.tags.push(PreloadTag::Base(href.to_owned()));
                    }
                }
                "body" => state.output.body = true,
                "meta" if state.output.encoding.is_none() => {
                    state.output.encoding = attribute(&tag, "charset")
                        .and_then(|value| Encoding::for_label(value.as_bytes()))
                        .or_else(|| {
                            attribute(&tag, "http-equiv")
                                .filter(|v| v.eq_ignore_ascii_case("content-type"))
                                .and_then(|_| attribute(&tag, "content"))
                                .and_then(charset)
                        })
                        .map(|encoding| match encoding.name() {
                            "UTF-16LE" | "UTF-16BE" => UTF_8,
                            "x-user-defined" => WINDOWS_1252,
                            _ => encoding,
                        });
                }
                _ => {}
            }
        }
        match name {
            "script" => TokenSinkResult::RawData(RawKind::ScriptData),
            "style" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => {
                TokenSinkResult::RawData(RawKind::Rawtext)
            }
            "title" | "textarea" => TokenSinkResult::RawData(RawKind::Rcdata),
            "plaintext" => TokenSinkResult::Plaintext,
            _ => TokenSinkResult::Continue,
        }
    }
}

pub(super) struct Scanner(Tokenizer<Sink>);
impl Scanner {
    pub(super) fn new() -> Self {
        Self(Tokenizer::new(Sink(RefCell::new(ScannerState::default())), Default::default()))
    }
    pub(super) fn feed(&self, text: &str) -> Scan {
        let input = BufferQueue::default();
        input.push_back(text.into());
        let _ = self.0.feed(&input);
        std::mem::take(&mut self.0.sink.0.borrow_mut().output)
    }
}

#[derive(Default)]
pub(super) struct ImportMap {
    imports: HashMap<String, Option<Url>>,
    scopes: Vec<(String, HashMap<String, Option<Url>>)>,
}

impl ImportMap {
    pub(super) fn merge(&mut self, src: &str, base: &Url) -> Result<(), String> {
        let map: serde_json::Value = serde_json::from_str(src).map_err(|e| e.to_string())?;
        let object = map.as_object().ok_or("Import map must be an object")?;
        if let Some(imports) = object.get("imports") {
            Self::parse_entries(&mut self.imports, imports, base)?;
        }
        if let Some(scopes) = object.get("scopes") {
            let entries = scopes.as_object().ok_or("Import map scopes must be an object")?;
            for (prefix, imports) in entries {
                let Ok(prefix) = base.join(prefix) else { continue };
                if let Some((_, existing)) = self.scopes.iter_mut().find(|(scope, _)| scope == prefix.as_str()) {
                    Self::parse_entries(existing, imports, base)?;
                } else {
                    let mut table = HashMap::new();
                    Self::parse_entries(&mut table, imports, base)?;
                    self.scopes.push((prefix.into(), table));
                }
            }
            self.scopes.sort_unstable_by_key(|(scope, _)| std::cmp::Reverse(scope.len()));
        }
        Ok(())
    }

    fn parse_entries(
        out: &mut HashMap<String, Option<Url>>,
        value: &serde_json::Value,
        base: &Url,
    ) -> Result<(), String> {
        let entries = value.as_object().ok_or("Import map entries must be an object")?;
        for (key, value) in entries {
            if key.is_empty() {
                continue;
            }
            let normalized = module_url(key, base).map_or_else(|| key.clone(), Into::into);
            let target = value
                .as_str()
                .and_then(|value| base.join(value).ok())
                .filter(|target| !normalized.ends_with('/') || target.as_str().ends_with('/'));
            out.entry(normalized).or_insert(target);
        }
        Ok(())
    }

    pub(super) fn resolve(&self, spec: &str, base: &Url) -> Result<Url, String> {
        let normalized = module_url(spec, base);
        let key = normalized.as_ref().map_or(spec, Url::as_str);
        for (scope, entries) in &self.scopes {
            if (scope == base.as_str() || scope.ends_with('/') && base.as_str().starts_with(scope))
                && let Some(result) = mapped(entries, key)
            {
                return result;
            }
        }
        if let Some(result) = mapped(&self.imports, key) {
            return result;
        }
        normalized.ok_or_else(|| format!("Unmapped module specifier: {spec}"))
    }
}

fn module_url(spec: &str, base: &Url) -> Option<Url> {
    if spec.starts_with('/') || spec.starts_with("./") || spec.starts_with("../") {
        base.join(spec).ok()
    } else {
        Url::parse(spec).ok()
    }
}

fn mapped(entries: &HashMap<String, Option<Url>>, key: &str) -> Option<Result<Url, String>> {
    let blocked = || format!("Blocked module specifier: {key}");
    if let Some(target) = entries.get(key) {
        return Some(target.clone().ok_or_else(blocked));
    }
    let (prefix, target) = entries
        .iter()
        .filter(|(prefix, _)| prefix.ends_with('/') && key.starts_with(prefix.as_str()))
        .max_by_key(|(prefix, _)| prefix.len())?;
    Some(
        target
            .as_ref()
            .and_then(|url| {
                url.join(&key[prefix.len()..]).ok().filter(|joined| joined.as_str().starts_with(url.as_str()))
            })
            .ok_or_else(blocked),
    )
}

#[derive(Clone, Copy)]
enum Lex<'a> {
    Word(&'a str),
    String(&'a str),
    Punct(u8),
    Other,
}

fn lex<'a>(src: &mut &'a str) -> Option<Lex<'a>> {
    loop {
        *src = src.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if src.starts_with("//") || src.starts_with("#!") {
            *src = src.find(['\n', '\r']).map_or("", |i| &src[i..]);
        } else if let Some(rest) = src.strip_prefix("/*") {
            *src = rest.find("*/").map_or("", |i| &rest[i + 2..]);
        } else {
            break;
        }
    }
    let first = *src.as_bytes().first()?;
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    if word(src.chars().next()?) {
        let end = src.find(|c| !word(c)).unwrap_or(src.len());
        let (token, rest) = src.split_at(end);
        *src = rest;
        return Some(Lex::Word(token));
    }
    if matches!(first, b'\'' | b'"' | b'`') {
        let mut escape = false;
        let mut plain = first != b'`';
        let start = *src;
        for (i, &byte) in start.as_bytes().iter().enumerate().skip(1) {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
                plain = false;
            } else if byte == first {
                *src = &start[i + 1..];
                return Some(if plain { Lex::String(&start[1..i]) } else { Lex::Other });
            }
        }
        *src = "";
        return Some(Lex::Other);
    }
    *src = &src[src.chars().next()?.len_utf8()..];
    Some(Lex::Punct(first))
}

pub(super) fn import_ranges(src: &str) -> Vec<std::ops::Range<usize>> {
    let base = src.as_ptr().addr();
    imports(src)
        .into_iter()
        .map(|path| {
            let start = path.as_ptr().addr() - base;
            start..start + path.len()
        })
        .collect()
}

fn imports(mut src: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut last = None;
    while let Some(token) = lex(&mut src) {
        if matches!(token, Lex::Punct(b'/'))
            && matches!(
                last,
                None | Some(Lex::Punct(
                    b'(' | b'{' | b'[' | b'=' | b';' | b':' | b',' | b'!' | b'?' | b'&' | b'|' | b'>' | b'~'
                )) | Some(Lex::Word("return" | "throw" | "case" | "yield"))
            )
        {
            let mut class = false;
            let mut escape = false;
            for (idx, byte) in src.bytes().enumerate() {
                if escape {
                    escape = false;
                    continue;
                }
                match byte {
                    b'\\' => escape = true,
                    b'[' => class = true,
                    b']' => class = false,
                    b'/' if !class => {
                        src = &src[idx + 1..];
                        break;
                    }
                    b'\r' | b'\n' => break,
                    _ => {}
                }
            }
            last = Some(Lex::Other);
            continue;
        }
        if depth == 0 && !matches!(last, Some(Lex::Punct(b'.'))) && matches!(token, Lex::Word("import" | "export")) {
            let importing = matches!(token, Lex::Word("import"));
            let mut rest = src;
            let first = lex(&mut rest);
            if let Some(Lex::String(name)) = first {
                if importing {
                    found.push(name);
                    src = rest;
                }
            } else if (importing && matches!(first, Some(Lex::Word(_) | Lex::Punct(b'{' | b'*'))))
                || matches!(first, Some(Lex::Punct(b'{' | b'*')))
            {
                let mut brace = usize::from(matches!(first, Some(Lex::Punct(b'{'))));
                while let Some(next) = lex(&mut rest) {
                    match next {
                        Lex::Punct(b'{') => brace += 1,
                        Lex::Punct(b'}') if brace > 0 => brace -= 1,
                        Lex::Word("from") if brace == 0 => {
                            if let Some(Lex::String(name)) = lex(&mut rest) {
                                found.push(name);
                                src = rest;
                            }
                            break;
                        }
                        Lex::Word(_) | Lex::Punct(b'*' | b',') => {}
                        _ => break,
                    }
                }
            }
        }
        match token {
            Lex::Punct(b'{' | b'[' | b'(') => depth += 1,
            Lex::Punct(b'}' | b']' | b')') => depth = depth.saturating_sub(1),
            _ => {}
        }
        last = Some(token);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_ancestor_sources_match_aligned_domains_and_ports() {
        let resource = Url::parse("https://docs.example.com/").unwrap();
        assert!(matches_ancestor("'self'", &resource, "https://docs.example.com"));
        assert!(matches_ancestor("https://*.example.com:8443", &resource, "https://docs.example.com:8443"));
        assert!(!matches_ancestor("https://*.example.com:8443", &resource, "https://docs.example.com"));
        assert!(!matches_ancestor("https://*.example.com", &resource, "https://example.com"));
        assert!(!matches_ancestor("*", &resource, "null"));
    }

    #[test]
    fn adds_navigation_schemes_without_losing_ports() {
        for (input, expected) in [
            ("example.org:8000/a", "https://example.org:8000/a"),
            ("localhost:8080", "http://localhost:8080/"),
            ("[::1]:8080/a", "http://[::1]:8080/a"),
            ("https://localhost/a", "https://localhost/a"),
            ("about:blank", "about:blank"),
        ] {
            assert_eq!(cli_url(input).unwrap().as_str(), expected);
        }
    }

    #[test]
    fn map_scopes_prefixes_and_rejects_escape() {
        let base = Url::parse("https://x.test/app/main.js").unwrap();
        let mut map = ImportMap::default();
        map.merge(
            r#"{"imports":{"dep/":"../pkg/","block":null,"lib":"./normal.js"},"scopes":{"./":{"lib":"./scoped.js"}}}"#,
            &base,
        )
        .unwrap();
        assert_eq!(map.resolve("lib", &base).unwrap().as_str(), "https://x.test/app/scoped.js");
        assert_eq!(map.resolve("dep/sub/a.js", &base).unwrap().as_str(), "https://x.test/pkg/sub/a.js");
        assert!(map.resolve("dep/../secret", &base).is_err());
        assert!(map.resolve("block", &base).is_err());
        assert!(map.resolve("unknown", &base).is_err());
    }

    #[test]
    fn static_scan_ignores_dynamic_import_comments_and_strings() {
        let src = r#"/* import 'no' */ import x, { cls as a } from './a.js';
            export { x } from "./b.js"; export * as k from './c.js';
            import './d.js'; import('./dynamic.js'); import.meta.url;
            let text = `import 'no'`, re = /import 'no'/; function f() { return "import 'no'"; }
        "#;
        assert_eq!(imports(src), ["./a.js", "./b.js", "./c.js", "./d.js"]);
    }

    #[test]
    fn preload_scans_split_tags_but_skips_script_text_and_template_contents() {
        let scan = Scanner::new();
        assert!(scan.feed("<script>let x = '<link href=a rel=stylesheet>';</script><template><script src=no></script></template><scr").tags.is_empty());
        assert!(
            matches!(scan.feed("ipt src='next.js'></script>").tags.as_slice(), [PreloadTag::Resource { href, kind: ResourceKind::Script, .. }] if href == "next.js")
        );
    }
}
