use crate::page::{FetchOptions, FrameHost, PortOp, Stored, response_info};
use encoding_rs::Encoding;
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use rquickjs::{
    Array, ArrayBuffer, Ctx, Exception, Function, IntoJs, Object, Value, function::Opt, object::Property, qjs,
};
use std::rc::Rc;
use url::{Url, quirks};

pub fn install<'js>(ctx: &Ctx<'js>, n: &Object<'js>, host: Rc<dyn super::Host>) -> rquickjs::Result<()> {
    let host = host.any().downcast::<FrameHost>().map_err(|_| Exception::throw_internal(ctx, "Expected frame host"))?;
    host.bind_context(ctx);
    macro_rules! native {
        ($name:literal, |$host:ident| $callback:expr) => {{
            let $host = host.clone();
            n.prop($name, Property::from(Function::new(ctx.clone(), $callback)?))?;
        }};
        ($name:literal, $callback:expr) => {
            n.prop($name, Property::from(Function::new(ctx.clone(), $callback)?))?;
        };
    }

    native!("now", |host| move || host.now());
    native!("timeOrigin", |host| move || host.time_origin());
    native!("userAgent", |host| move || host.user_agent());
    native!("timer", |host| move |id: u32, ms: f64, Opt(kind): Opt<u8>, Opt(callback): Opt<u32>| {
        host.timer_kind(id, ms, kind.unwrap_or_default(), callback.map(|id| id as usize));
    });
    native!("untimer", |host| move |id: u32| host.untimer(id));
    native!("task", |host| move |id: u32| host.timer_kind(id, 0.0, 3, None));

    native!("fetch", |host| move |ctx: Ctx<'js>, options: Object<'js>| {
        host.fetch(fetch_options(&ctx, &options)?).map_err(|error| Exception::throw_type(&ctx, &error))
    });
    native!("syncFetch", |host| move |ctx: Ctx<'js>, options: Object<'js>| {
        let (head, bytes) =
            host.sync_fetch(fetch_options(&ctx, &options)?).map_err(|error| Exception::throw_type(&ctx, &error))?;
        let response =
            ctx.json_parse(response_info(&head).to_string())?.into_object().ok_or(rquickjs::Error::Unknown)?;
        let body = if matches!(head.kind, crate::net::RespKind::Opaque | crate::net::RespKind::OpaqueRedirect) {
            &[]
        } else {
            bytes.as_slice()
        };
        response.set("body", ArrayBuffer::new_copy(ctx, body)?)?;
        Ok::<_, rquickjs::Error>(response)
    });
    native!("abort", |host| move |id: u32| host.abort(id));
    native!("wsOpen", |host| move |ctx: Ctx<'js>, url: String, protocols: Vec<String>| {
        host.ws_open(&url, protocols).map_err(|error| Exception::throw_dom(&ctx, "SyntaxError", &error))
    });
    native!("wsSend", |host| move |ctx: Ctx<'js>, id: u32, payload: Value<'js>| {
        host.ws_send(id, string_or_bytes(&ctx, &payload)?).map_err(|error| Exception::throw_message(&ctx, &error))
    });
    native!("wsClose", |host| move |id: u32, Opt(code): Opt<u16>, Opt(reason): Opt<String>| host.ws_close(
        id,
        code.unwrap_or(1000),
        reason.unwrap_or_default()
    ));

    native!("url", |ctx: Ctx<'js>, href: String, Opt(base): Opt<String>| nullable(
        &ctx,
        parse_url(&href, base.as_deref().unwrap_or("")).map(parts)
    ));
    native!("urlSet", |ctx: Ctx<'js>, href: String, part: String, value: String| nullable(
        &ctx,
        set_url(&href, &part, &value).map(parts)
    ));
    native!("store", |host| move |ctx: Ctx<'js>,
                                  area: String,
                                  op: String,
                                  Opt(key): Opt<String>,
                                  Opt(value): Opt<String>| {
        match host.store(&area, &op, key.unwrap_or_default(), value.unwrap_or_default()) {
            Ok(Stored::Empty) => Ok(Value::new_undefined(ctx)),
            Ok(Stored::Value(value)) => nullable(&ctx, value),
            Ok(Stored::Keys(keys)) => keys.into_js(&ctx),
            Err("QuotaExceededError") => {
                Err(Exception::throw_dom(&ctx, "QuotaExceededError", "Storage quota exceeded"))
            }
            Err("SecurityError") => {
                Err(Exception::throw_dom(&ctx, "SecurityError", "Storage requires a non-opaque origin"))
            }
            Err(error) => Err(Exception::throw_type(&ctx, error)),
        }
    });
    native!("cookie", |host| move || host.cookie());
    native!("setCookie", |host| move |cookie: String| host.set_cookie(&cookie));
    native!("loc", |host| move || host.loc());
    native!("base", |host| move || host.base().to_string());
    native!("origin", |host| move || host.origin());
    native!("referrer", |host| move || host.referrer().to_owned());
    native!("charset", |host| move || host.charset().to_owned());
    native!("lastModified", |host| move || host.last_modified());
    native!("nav", |host| move |ctx: Ctx<'js>, url: String, Opt(options): Opt<Object<'js>>| {
        let (replace, method, body, content_type, target, form) = if let Some(options) = options {
            let body: Option<ArrayBuffer> = options.get("body")?;
            (
                options.get::<_, Option<bool>>("replace")?.unwrap_or(false),
                options.get::<_, Option<String>>("method")?.filter(|v| !v.is_empty()).unwrap_or_else(|| "GET".into()),
                body.as_ref().map(|body| copy_bytes(&ctx, body)).transpose()?,
                options.get::<_, Option<String>>("contentType")?.filter(|v| !v.is_empty()),
                options.get::<_, Option<String>>("target")?,
                options.get::<_, Option<bool>>("form")?.unwrap_or(false),
            )
        } else {
            (false, "GET".into(), None, None, None, false)
        };
        let nav = crate::page::Nav { url, method, body, content_type, replace, initiator: None };
        host.nav(nav, target, form).map_err(|error| Exception::throw_dom(&ctx, "SecurityError", &error))
    });
    native!("reload", |host| move || host.reload());
    native!("histGo", |host| move |delta: i32| host.hist_go(delta));
    native!("histLen", |host| move || host.hist_len());
    native!("histState", |host| move |ctx: Ctx<'js>| ctx.json_parse(host.hist_state()));
    native!("histPush", |host| move |ctx: Ctx<'js>, state: String, href: Option<String>, replace: bool| {
        host.hist_push(state, href, replace).map_err(|error| Exception::throw_dom(&ctx, "SecurityError", &error))
    });
    native!("log", |host| move |level: String, message: String| super::Host::log(host.as_ref(), &level, &message));

    native!("random", |ctx: Ctx<'js>, len: u32| {
        if len > 65_536 {
            return Err(Exception::throw_dom(&ctx, "QuotaExceededError", "Random request exceeds 65536 bytes"));
        }
        let mut bytes = vec![0u8; len as usize];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| Exception::throw_internal(&ctx, "System random source failed"))?;
        ArrayBuffer::new_copy(ctx, bytes)
    });
    native!("digest", |ctx: Ctx<'js>, algorithm: String, input: ArrayBuffer<'js>| {
        let algorithm = match algorithm.as_str() {
            "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-256" => &digest::SHA256,
            "SHA-384" => &digest::SHA384,
            "SHA-512" => &digest::SHA512,
            _ => return Err(Exception::throw_dom(&ctx, "NotSupportedError", "Unsupported digest algorithm")),
        };
        let output = digest::digest(algorithm, bytes(&ctx, &input)?);
        ArrayBuffer::new_copy(ctx, output.as_ref())
    });
    native!("hmac", |ctx: Ctx<'js>, algorithm: String, key: ArrayBuffer<'js>, input: ArrayBuffer<'js>| {
        let algorithm = match algorithm.as_str() {
            "SHA-1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-256" => hmac::HMAC_SHA256,
            "SHA-384" => hmac::HMAC_SHA384,
            "SHA-512" => hmac::HMAC_SHA512,
            _ => return Err(Exception::throw_dom(&ctx, "NotSupportedError", "Unsupported HMAC algorithm")),
        };
        let key = hmac::Key::new(algorithm, bytes(&ctx, &key)?);
        let output = hmac::sign(&key, bytes(&ctx, &input)?);
        ArrayBuffer::new_copy(ctx, output.as_ref())
    });
    native!("b64e", |ctx: Ctx<'js>, input: ArrayBuffer<'js>| Ok::<_, rquickjs::Error>(b64e(bytes(&ctx, &input)?)));
    native!("b64d", |ctx: Ctx<'js>, input: String| nullable(
        &ctx,
        b64d(&input).map(|bytes| ArrayBuffer::new_copy(ctx.clone(), bytes)).transpose()?
    ));
    native!("utf8e", |ctx: Ctx<'js>, input: rquickjs::String<'js>| encode_utf8(ctx, input));
    native!("utf8d", |ctx: Ctx<'js>, input: ArrayBuffer<'js>, label: String, fatal: bool| {
        let encoding = Encoding::for_label_no_replacement(label.as_bytes())
            .ok_or_else(|| Exception::throw_range(&ctx, "Unsupported encoding label"))?;
        let data = bytes(&ctx, &input)?;
        if fatal {
            encoding
                .decode_without_bom_handling_and_without_replacement(data)
                .map(|s| s.into_owned())
                .ok_or_else(|| Exception::throw_type(&ctx, "Invalid encoded sequence"))
        } else {
            Ok(encoding.decode_without_bom_handling(data).0.into_owned())
        }
    });

    native!("dialog", |host| move |ctx: Ctx<'js>, kind: String, message: String, Opt(default): Opt<Value<'js>>| {
        let allowed = host.dialog(&kind, &message);
        match kind.as_str() {
            "confirm" => Value::new_bool(ctx, allowed),
            "prompt" if allowed => default.unwrap_or_else(|| Value::new_null(ctx)),
            "prompt" => Value::new_null(ctx),
            _ => Value::new_undefined(ctx),
        }
    });
    native!("win", |host| move |ctx: Ctx<'js>, which: Value<'js>| nullable(&ctx, host.window(&ctx, &which)?));
    native!("post", |host| move |ctx: Ctx<'js>,
                                 frame: u32,
                                 value: Value<'js>,
                                 origin: String,
                                 Opt(ports): Opt<Vec<u32>>| {
        host.post(frame, serialize_message(&ctx, &value)?, origin, ports.unwrap_or_default())
            .map_err(|error| Exception::throw_dom(&ctx, "SyntaxError", &error))
    });
    native!("portRelay", |host| move |ctx: Ctx<'js>,
                                      frame: u32,
                                      token: u32,
                                      kind: String,
                                      value: Value<'js>,
                                      Opt(ports): Opt<Vec<u32>>| {
        let op = match kind.as_str() {
            "adopt" => {
                let local = value
                    .as_number()
                    .filter(|n| (0.0..=f64::from(u32::MAX)).contains(n) && n.fract() == 0.0)
                    .ok_or_else(|| Exception::throw_type(&ctx, "Invalid port token"))?;
                PortOp::Adopt(local as u32)
            }
            "send" => PortOp::Send(serialize_message(&ctx, &value)?),
            "deliver" => PortOp::Deliver(serialize_message(&ctx, &value)?),
            "close" => PortOp::Close,
            _ => return Err(Exception::throw_type(&ctx, "Invalid port relay operation")),
        };
        Ok::<_, rquickjs::Error>(host.port_relay(frame, token, op, ports.unwrap_or_default()))
    });
    native!("messageValue", |ctx: Ctx<'js>, wire: Value<'js>| {
        let bytes = super::message_bytes(&wire)?;
        deserialize_message(&ctx, &bytes)
    });
    native!("docWrite", |host| move |ctx: Ctx<'js>, source: String| {
        host.doc_write(&source).map_err(|error| Exception::throw_message(&ctx, &error))
    });
    native!("docOpen", |host| move || host.doc_open());
    native!("docClose", |host| move || host.doc_close());
    native!("blobPut", |host| move |ctx: Ctx<'js>, data: ArrayBuffer<'js>, mime: String| host
        .blob_put(bytes(&ctx, &data)?, mime)
        .map_err(|error| Exception::throw_type(&ctx, &error)));
    native!("blobDel", |host| move |url: String| host.blob_del(&url));
    native!("download", |host| move |ctx: Ctx<'js>, name: String, payload: Value<'js>| host
        .download(name, string_or_bytes(&ctx, &payload)?)
        .map_err(|error| Exception::throw_type(&ctx, &error)));
    Ok(())
}

pub(crate) fn serialize_message(ctx: &Ctx<'_>, message: &Value<'_>) -> rquickjs::Result<Vec<u8>> {
    let mut len = 0;
    let raw = ctx.as_raw().as_ptr();
    // Use data-only serialization; function bytecode and shared buffers are not allowed.
    let wire = unsafe { qjs::JS_WriteObject(raw, &mut len, message.as_raw(), qjs::JS_WRITE_OBJ_REFERENCE as i32) };
    if wire.is_null() {
        let _ = ctx.catch();
        return Err(Exception::throw_dom(ctx, "DataCloneError", "Value cannot be cloned"));
    }
    let result = if len <= 64 * 1024 * 1024 {
        Some(unsafe { std::slice::from_raw_parts(wire, len as usize) }.to_vec())
    } else {
        None
    };
    unsafe { qjs::js_free(raw, wire.cast()) };
    result.ok_or_else(|| Exception::throw_dom(ctx, "DataCloneError", "Message exceeds 64 MB"))
}

fn encode_utf8<'js>(ctx: Ctx<'js>, input: rquickjs::String<'js>) -> rquickjs::Result<ArrayBuffer<'js>> {
    let input = input.to_cstring()?;
    let bytes = input.as_bytes();
    let Err(invalid) = std::str::from_utf8(bytes) else {
        return ArrayBuffer::new_copy(ctx, bytes);
    };
    // QuickJS returns WTF-8, whose only invalid UTF-8 sequences are lone surrogates.
    let mut utf8 = bytes.to_vec();
    for i in invalid.valid_up_to()..utf8.len().saturating_sub(2) {
        if matches!(utf8[i..], [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..]) {
            utf8[i..i + 3].copy_from_slice("\u{fffd}".as_bytes());
        }
    }
    ArrayBuffer::new_copy(ctx, utf8)
}

fn deserialize_message<'js>(ctx: &Ctx<'js>, wire: &[u8]) -> rquickjs::Result<Value<'js>> {
    let raw = ctx.as_raw().as_ptr();
    let value = unsafe { qjs::JS_ReadObject(raw, wire.as_ptr(), wire.len() as _, qjs::JS_READ_OBJ_REFERENCE as i32) };
    if unsafe { qjs::JS_IsException(value) } {
        return Err(rquickjs::Error::Exception);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), value) })
}

fn nullable<'js>(ctx: &Ctx<'js>, value: Option<impl IntoJs<'js>>) -> rquickjs::Result<Value<'js>> {
    match value {
        Some(value) => value.into_js(ctx),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn fetch_options<'js>(ctx: &Ctx<'js>, options: &Object<'js>) -> rquickjs::Result<FetchOptions> {
    let headers: Option<Array> = options.get("headers")?;
    let mut pairs = Vec::new();
    if let Some(headers) = headers {
        if headers.len() % 2 != 0 {
            return Err(Exception::throw_type(ctx, "Invalid request headers"));
        }
        for idx in (0..headers.len()).step_by(2) {
            pairs.push((headers.get(idx)?, headers.get(idx + 1)?));
        }
    }
    let body: Option<ArrayBuffer> = options.get("body")?;
    Ok(FetchOptions {
        method: options.get::<_, Option<String>>("method")?.unwrap_or_else(|| "GET".into()),
        url: options.get("url")?,
        headers: pairs,
        body: body.as_ref().map(|body| copy_bytes(ctx, body)).transpose()?,
        mode: options.get::<_, Option<String>>("mode")?.unwrap_or_default(),
        creds: options.get::<_, Option<String>>("creds")?.unwrap_or_default(),
        redirect: options.get::<_, Option<String>>("redirect")?.unwrap_or_default(),
        referrer: options.get("referrer")?,
        keepalive: options.get::<_, Option<bool>>("keepalive")?.unwrap_or(false),
    })
}

fn bytes<'a>(ctx: &Ctx<'_>, data: &'a ArrayBuffer<'_>) -> rquickjs::Result<&'a [u8]> {
    // Callers consume the slice before invoking QuickJS again.
    unsafe { data.as_bytes() }.ok_or_else(|| Exception::throw_type(ctx, "ArrayBuffer is detached"))
}
fn copy_bytes(ctx: &Ctx<'_>, data: &ArrayBuffer<'_>) -> rquickjs::Result<Vec<u8>> {
    bytes(ctx, data).map(<[u8]>::to_vec)
}
fn string_or_bytes(ctx: &Ctx<'_>, data: &Value<'_>) -> rquickjs::Result<Result<String, Vec<u8>>> {
    if let Some(text) = data.as_string() {
        return text.to_string_lossy().map(Ok);
    }
    if let Some(buf) = data.as_object().and_then(Object::as_array_buffer) {
        return copy_bytes(ctx, buf).map(Err);
    }
    Err(Exception::throw_type(ctx, "Expected a string or ArrayBuffer"))
}

fn parse_url(href: &str, base: &str) -> Option<Url> {
    if base.is_empty() { Url::parse(href).ok() } else { Url::parse(base).ok()?.join(href).ok() }
}
fn parts(url: Url) -> Vec<String> {
    let components = [
        quirks::href(&url),
        quirks::protocol(&url),
        quirks::username(&url),
        quirks::password(&url),
        quirks::host(&url),
        quirks::hostname(&url),
        quirks::port(&url),
        quirks::pathname(&url),
        quirks::search(&url),
        quirks::hash(&url),
    ];
    components.into_iter().map(str::to_owned).chain(std::iter::once(quirks::origin(&url))).collect()
}
fn set_url(href: &str, part: &str, value: &str) -> Option<Url> {
    let mut url = Url::parse(href).ok()?;
    match part {
        "href" => quirks::set_href(&mut url, value).ok()?,
        "protocol" => quirks::set_protocol(&mut url, value).ok()?,
        "username" => quirks::set_username(&mut url, value).ok()?,
        "password" => quirks::set_password(&mut url, value).ok()?,
        "host" => quirks::set_host(&mut url, value).ok()?,
        "hostname" => quirks::set_hostname(&mut url, value).ok()?,
        "port" => quirks::set_port(&mut url, value).ok()?,
        "pathname" => quirks::set_pathname(&mut url, value),
        "search" => quirks::set_search(&mut url, value),
        "hash" => quirks::set_hash(&mut url, value),
        _ => return None,
    }
    Some(url)
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
fn b64e(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(B64[(a >> 2) as usize] as char);
        out.push(B64[((a & 3) << 4 | b >> 4) as usize] as char);
        out.push(if chunk.len() > 1 { B64[((b & 15) << 2 | c >> 6) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[(c & 63) as usize] as char } else { '=' });
    }
    out
}
fn b64d(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut padding = 0;
    let mut count = 0;
    let mut acc = 0u16;
    let mut bits = 0;
    for c in text.bytes() {
        let value = match c {
            b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' => continue,
            b'=' => {
                padding += 1;
                if padding > 2 {
                    return None;
                }
                continue;
            }
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        if padding != 0 {
            return None;
        }
        count += 1;
        acc = (acc << 6) | value as u16;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    if count % 4 == 1 || padding != 0 && (count + padding) % 4 != 0 { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_encoder_output_counts_against_the_runtime_budget() {
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let input = rquickjs::String::from_str(ctx.clone(), &"x".repeat(128 * 1024)).unwrap();
            ctx.globals().set("input", input).unwrap();
        });
        let baseline = runtime.memory_usage().malloc_size as usize;
        runtime.set_memory_limit(baseline + 64 * 1024);
        context.with(|ctx| {
            let input: rquickjs::String = ctx.globals().get("input").unwrap();
            assert_eq!(input.clone().to_cstring().unwrap().as_bytes().len(), 128 * 1024);
            assert!(encode_utf8(ctx.clone(), input).is_err());
            let _ = ctx.catch();
            let input = ctx.eval(r#"'\ud800a'"#).unwrap();
            let encoded = encode_utf8(ctx, input).unwrap();
            assert_eq!(unsafe { encoded.as_bytes() }.unwrap(), "\u{fffd}a".as_bytes());
        });
    }

    #[test]
    fn url_updates_preserve_authority_and_encode_path_and_query() {
        let base = parse_url("../c?a#b", "https://user:pw@[::1]:444/a/b").unwrap();
        assert_eq!(
            parts(base.clone()),
            [
                "https://user:pw@[::1]:444/c?a#b",
                "https:",
                "user",
                "pw",
                "[::1]:444",
                "[::1]",
                "444",
                "/c",
                "?a",
                "#b",
                "https://[::1]:444"
            ]
        );
        let new = set_url(base.as_str(), "pathname", "/한 글").unwrap();
        assert_eq!(new.path(), "/%ED%95%9C%20%EA%B8%80");
        assert_eq!(set_url(new.as_str(), "search", "?").unwrap().query(), Some(""));
        assert!(parse_url("/relative", "").is_none());
    }

    #[test]
    fn message_data_clones_cycles_and_non_json_values() {
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        let to = rquickjs::Context::full(&runtime).unwrap();
        let wire = context.with(|ctx| {
            let value = ctx.eval::<Value, _>("let a=[1n,new Uint8Array([12])]; a.push(a); a").unwrap();
            serialize_message(&ctx, &value).unwrap()
        });
        to.with(|ctx| {
            let value = deserialize_message(&ctx, &wire).unwrap();
            ctx.globals().set("data", value).unwrap();
            assert!(
                ctx.eval::<bool, _>(
                    "data[0] === 1n && data[1] instanceof Uint8Array && data[1][0] === 12 && data[2] === data"
                )
                .unwrap()
            );
        });
    }

    #[test]
    fn base64_accepts_only_forgiving_standard_input() {
        assert_eq!(b64e(&[0, 255, 127, 42]), "AP9/Kg==");
        assert_eq!(b64d(" AP9/\nKg "), Some(vec![0, 255, 127, 42]));
        for malformed in ["=AAA", "Z", "Zg=", "a-_a", "Zg===", "Zg==\x0b"] {
            assert_eq!(b64d(malformed), None);
        }
    }
}
