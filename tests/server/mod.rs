use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const LIMIT: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub target: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub struct Fixture {
    mime: &'static str,
    body: String,
    headers: Vec<(&'static str, String)>,
}

impl Fixture {
    #[allow(dead_code)]
    pub fn new(mime: &'static str, body: impl Into<String>) -> Self {
        Self { mime, body: body.into(), headers: Vec::new() }
    }

    #[allow(dead_code)]
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

#[derive(Default)]
struct State {
    fixtures: HashMap<&'static str, Fixture>,
    records: Mutex<Vec<Request>>,
    gate: Mutex<Gate>,
    changed: Condvar,
}

#[derive(Default)]
struct Gate {
    stop: bool,
    released: bool,
}

pub struct Server {
    address: SocketAddr,
    state: Arc<State>,
    accept: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start() -> Self {
        Self::with_routes([])
    }

    pub fn with_routes(routes: impl IntoIterator<Item = (&'static str, Fixture)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(State { fixtures: routes.into_iter().collect(), ..State::default() });
        let shared = Arc::clone(&state);
        let accept = thread::spawn(move || {
            let mut workers: Vec<(TcpStream, JoinHandle<()>)> = Vec::new();
            for connection in listener.incoming() {
                let Ok(stream) = connection else { break };
                if shared.gate.lock().unwrap().stop {
                    break;
                }
                let mut i = 0;
                while i < workers.len() {
                    if workers[i].1.is_finished() {
                        let _ = workers.swap_remove(i).1.join();
                    } else {
                        i += 1;
                    }
                }
                let state = Arc::clone(&shared);
                let Ok(cancel) = stream.try_clone() else { continue };
                workers.push((
                    cancel,
                    thread::spawn(move || {
                        let mut socket = BufReader::new(stream);
                        let _ = socket.get_ref().set_read_timeout(Some(Duration::from_secs(15)));
                        let _ = socket.get_ref().set_write_timeout(Some(Duration::from_secs(15)));
                        let _ = serve(&mut socket, &state);
                        let _ = socket.get_ref().shutdown(Shutdown::Both);
                    }),
                ));
            }
            for (socket, _) in &workers {
                let _ = socket.shutdown(Shutdown::Both);
            }
            for (_, worker) in workers {
                let _ = worker.join();
            }
        });
        Self { address, state, accept: Some(accept) }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.state.records.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.state.gate.lock().unwrap().stop = true;
        self.state.changed.notify_all();
        let _ = TcpStream::connect(self.address);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP or WebSocket frame")
}

fn line(input: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    input.take(8192).read_line(&mut line)?;
    if !line.ends_with("\r\n") {
        return Err(invalid());
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

fn request(input: &mut impl BufRead) -> io::Result<Request> {
    let first = line(input)?;
    let mut parts = first.split_ascii_whitespace();
    let (Some(method), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    let mut req = Request { method: method.into(), target: target.into(), headers: Vec::new(), body: Vec::new() };
    loop {
        let header = line(input)?;
        if header.is_empty() {
            break;
        }
        let (key, value) = header.split_once(':').ok_or_else(invalid)?;
        if req.headers.len() == 100 {
            return Err(invalid());
        }
        req.headers.push((key.into(), value.trim().into()));
    }
    if req.header("Transfer-Encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let size = line(input)?;
            let n = usize::from_str_radix(size.split(';').next().ok_or_else(invalid)?, 16).map_err(|_| invalid())?;
            if n == 0 {
                for _ in 0..100 {
                    if line(input)?.is_empty() {
                        return Ok(req);
                    }
                }
                return Err(invalid());
            }
            let off = req.body.len();
            if n > LIMIT - off {
                return Err(invalid());
            }
            req.body.resize(off + n, 0);
            input.read_exact(&mut req.body[off..])?;
            if !line(input)?.is_empty() {
                return Err(invalid());
            }
        }
    } else if let Some(value) = req.header("Content-Length") {
        let n: usize = value.parse().map_err(|_| invalid())?;
        if n > LIMIT {
            return Err(invalid());
        }
        req.body.resize(n, 0);
        input.read_exact(&mut req.body)?;
    }
    Ok(req)
}

fn response(out: &mut impl Write, status: &str, mime: &str, headers: &[(&str, &str)], body: &[u8]) -> io::Result<()> {
    write_response(out, status, mime, headers.iter().copied(), body)
}

fn write_response<'a>(
    out: &mut impl Write,
    status: &str,
    mime: &str,
    headers: impl IntoIterator<Item = (&'a str, &'a str)>,
    body: &[u8],
) -> io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n",
        body.len()
    )?;
    for (k, v) in headers {
        write!(out, "{k}: {v}\r\n")?;
    }
    out.write_all(b"\r\n")?;
    out.write_all(body)
}

fn text(out: &mut impl Write, body: &str) -> io::Result<()> {
    response(out, "200 OK", "text/plain; charset=utf-8", &[], body.as_bytes())
}

fn chunk(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    write!(out, "{:x}\r\n", data.len())?;
    out.write_all(data)?;
    out.write_all(b"\r\n")?;
    out.flush()
}

fn serve(socket: &mut BufReader<TcpStream>, state: &State) -> io::Result<()> {
    let mut req = request(socket)?;
    let login_ok = req.body.as_slice() == b"user=ada&password=fixture";
    let body = std::mem::take(&mut req.body);
    state.records.lock().unwrap().push(Request { body, ..req.clone() });
    let path = req.target.split('?').next().unwrap_or_default();
    if path == "/ws" {
        return websocket(socket, &req);
    }
    let out = socket.get_mut();
    if req.method == "GET"
        && let Some(fixture) = state.fixtures.get(path)
    {
        let headers = fixture.headers.iter().map(|(name, value)| (*name, value.as_str()));
        return write_response(out, "200 OK", fixture.mime, headers, fixture.body.as_bytes());
    }
    match (req.method.as_str(), path) {
        ("POST", "/login") if login_ok => response(
            out,
            "302 Found",
            "text/plain",
            &[("Set-Cookie", "mote_auth=fixture; Path=/; HttpOnly; SameSite=Lax"), ("Location", "/protected")],
            b"",
        ),
        ("POST", "/login") => response(out, "403 Forbidden", "text/plain", &[], b"invalid credentials"),
        ("GET", "/protected") => {
            let body = if req.header("Cookie").is_some_and(|v| v.split(';').any(|c| c.trim() == "mote_auth=fixture")) {
                b"<!doctype html><title>Private account</title><h1>Private account</h1>".as_slice()
            } else {
                b"<!doctype html><title>Sign in required</title><h1>Sign in required</h1>".as_slice()
            };
            response(out, "200 OK", "text/html; charset=utf-8", &[], body)
        }
        ("POST", "/upload") => {
            response(out, "200 OK", "text/html; charset=utf-8", &[], b"<!doctype html><h1>Upload received</h1>")
        }
        ("GET", "/redirect-loop") => {
            let next = if req.target.contains('?') { "/redirect-loop" } else { "/redirect-loop?hop=1" };
            response(out, "302 Found", "text/plain", &[("Location", next)], b"")
        }
        ("GET", "/delayed") => {
            let gate = state.gate.lock().unwrap();
            let (gate, _) = state.changed.wait_timeout_while(gate, Duration::from_millis(100), |g| !g.stop).unwrap();
            if gate.stop {
                return Ok(());
            }
            text(out, "delayed response")
        }
        ("GET", "/chunks") => {
            out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
            chunk(out, b"first")?;
            let gate = state.gate.lock().unwrap();
            let (gate, _) =
                state.changed.wait_timeout_while(gate, Duration::from_secs(10), |g| !g.stop && !g.released).unwrap();
            if !gate.released || gate.stop {
                return Ok(());
            }
            chunk(out, b"second")?;
            chunk(out, b"")
        }
        ("POST", "/release") => {
            state.gate.lock().unwrap().released = true;
            state.changed.notify_all();
            text(out, "released")
        }
        ("GET", "/sse") => {
            out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")?;
            chunk(out, b"data: fixture event\n\n")?;
            chunk(out, b"")
        }
        ("OPTIONS", "/cors/allowed") => response(
            out,
            "204 No Content",
            "text/plain",
            &[
                ("Access-Control-Allow-Origin", "*"),
                ("Access-Control-Allow-Methods", "GET"),
                ("Access-Control-Allow-Headers", "X-Fixture"),
            ],
            b"",
        ),
        ("GET", "/cors/allowed") => {
            response(out, "200 OK", "text/plain", &[("Access-Control-Allow-Origin", "*")], b"cors allowed")
        }
        ("GET", "/cors/denied") => text(out, "cors private"),
        ("GET", "/euc-kr") => response(
            out,
            "200 OK",
            "text/html; charset=EUC-KR",
            &[],
            b"<!doctype html><title>Encoding fixture</title><h1>\xbe\xc8\xb3\xe7\xc7\xcf\xbc\xbc\xbf\xe4</h1>",
        ),
        ("GET", "/requests") => {
            let records = state.records.lock().unwrap();
            let body: String = records.iter().map(|r| format!("{} {}\n", r.method, r.target)).collect();
            text(out, &body)
        }
        ("GET", _) => {
            let file = Path::new(if path == "/" { "snapshot.html" } else { path.trim_start_matches('/') });
            if file.components().all(|c| matches!(c, Component::Normal(_)))
                && let Ok(bytes) = fs::read(Path::new(FIXTURES).join(file))
            {
                let mime = match file.extension().and_then(|p| p.to_str()) {
                    Some("html") => "text/html; charset=utf-8",
                    Some("js" | "mjs") => "text/javascript; charset=utf-8",
                    _ => "application/octet-stream",
                };
                return response(out, "200 OK", mime, &[], &bytes);
            }
            response(out, "404 Not Found", "text/plain", &[], b"fixture not found")
        }
        _ => response(out, "404 Not Found", "text/plain", &[], b"fixture not found"),
    }
}

fn websocket(socket: &mut BufReader<TcpStream>, req: &Request) -> io::Result<()> {
    let key = req.header("Sec-WebSocket-Key").filter(|k| k.len() == 24).ok_or_else(invalid)?;
    if !req.header("Upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket")) {
        return Err(invalid());
    }
    let accept = ws_accept(key);
    write!(
        socket.get_mut(),
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    )?;
    loop {
        let mut head = [0u8; 2];
        socket.read_exact(&mut head)?;
        if head[0] & 0xf0 != 0x80 || head[1] & 0x80 == 0 {
            return Err(invalid());
        }
        let len = match head[1] & 0x7f {
            126 => {
                let mut extended = [0; 2];
                socket.read_exact(&mut extended)?;
                u16::from_be_bytes(extended) as usize
            }
            127 => return Err(invalid()),
            n => n as usize,
        };
        let mut mask = [0; 4];
        socket.read_exact(&mut mask)?;
        let mut body = vec![0; len];
        socket.read_exact(&mut body)?;
        for (i, byte) in body.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
        let reply = match head[0] {
            0x81 | 0x82 | 0x88 => head[0],
            0x89 => 0x8a,
            0x8a => continue,
            _ => return Err(invalid()),
        };
        let out = socket.get_mut();
        if len >= 126 {
            out.write_all(&[reply, 126])?;
            out.write_all(&(len as u16).to_be_bytes())?;
        } else {
            out.write_all(&[reply, len as u8])?;
        }
        out.write_all(&body)?;
        if reply == 0x88 {
            return Ok(());
        }
    }
}

fn ws_accept(key: &str) -> String {
    // RFC 6455 uses SHA-1 over a fixed 60-byte challenge.
    let mut message = [0u8; 128];
    message[..24].copy_from_slice(key.as_bytes());
    message[24..60].copy_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    message[60] = 0x80;
    message[120..].copy_from_slice(&480u64.to_be_bytes());
    let mut hash = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (slot, &word) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = hash;
        for (i, word) in w.into_iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            (a, b, c, d, e) = (
                a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(word),
                a,
                b.rotate_left(30),
                c,
                d,
            );
        }
        for (h, v) in hash.iter_mut().zip([a, b, c, d, e]) {
            *h = h.wrapping_add(v);
        }
    }
    let mut bytes = [0; 20];
    for (chunk, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(hash) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(28);
    for b in bytes.chunks(3) {
        let y = b.get(1).copied().unwrap_or(0);
        let z = b.get(2).copied().unwrap_or(0);
        encoded.push(alphabet[(b[0] >> 2) as usize] as char);
        encoded.push(alphabet[((b[0] & 3) << 4 | y >> 4) as usize] as char);
        encoded.push(alphabet[((y & 15) << 2 | z >> 6) as usize] as char);
        encoded.push(if b.len() == 3 { alphabet[(z & 63) as usize] as char } else { '=' });
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_extensions_and_trailers_do_not_enter_body() {
        let mut raw = &b"POST /upload HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3;test=1\r\nabc\r\n2\r\nde\r\n0\r\nX-Test: trailer\r\n\r\n"[..];
        assert_eq!(request(&mut raw).unwrap().body.as_slice(), b"abcde");
    }

    #[test]
    fn websocket_handshake_matches_rfc_example() {
        assert_eq!(ws_accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }
}
