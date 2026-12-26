use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use tungstenite::client::{IntoClientRequest, client_with_config};
use tungstenite::http::HeaderValue;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Error, Message, WebSocket};
use url::Url;

const MAX_MESSAGE: usize = 4 * 1024 * 1024;
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const OVERFLOW: u8 = 1;
const DROPPED: u8 = 2;

type Sink = Box<dyn FnMut(WsEvent) -> bool + Send>;

#[derive(Debug)]
pub enum WsEvent {
    Open { protocol: String },
    Text(String),
    Binary(Vec<u8>),
    Close { code: u16, reason: String, clean: bool },
    Error(String),
}

pub struct WsHandle {
    commands: Option<Commands>,
}

struct Commands {
    tx: SyncSender<Message>,
    wake: UnixStream,
    state: Arc<AtomicU8>,
    closing: AtomicBool,
}

impl Commands {
    fn enqueue(&self, message: Message) {
        if message.len() > MAX_MESSAGE || matches!(self.tx.try_send(message), Err(TrySendError::Full(_))) {
            self.state.store(OVERFLOW, Ordering::Release);
        }
        self.wake();
    }

    fn wake(&self) {
        let _ = (&self.wake).write(&[1]);
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        self.state.store(DROPPED, Ordering::Release);
    }
}

impl WsHandle {
    pub fn send_text(&self, text: String) {
        self.send(Message::text(text));
    }
    pub fn send_binary(&self, data: Vec<u8>) {
        self.send(Message::binary(data));
    }

    fn send(&self, message: Message) {
        if let Some(commands) = &self.commands
            && !commands.closing.load(Ordering::Acquire)
        {
            commands.enqueue(message);
        }
    }

    pub fn close(&self, code: u16, reason: String) {
        let Some(commands) = &self.commands else { return };
        if reason.len() > 123 || (code != 1000 && !(3000..=4999).contains(&code)) {
            return;
        }
        if !commands.closing.swap(true, Ordering::AcqRel) {
            commands.enqueue(Message::Close(Some(CloseFrame { code: code.into(), reason: reason.into() })));
        }
    }
}

pub fn open(
    url: Url,
    origin: impl AsRef<str>,
    cookies: Option<String>,
    protocols: Vec<String>,
    mut sink: Sink,
) -> WsHandle {
    let make = || -> io::Result<_> {
        let (wake, reader) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        reader.set_nonblocking(true)?;
        Ok((wake, reader))
    };
    let (wake, reader) = match make() {
        Ok(pair) => pair,
        Err(err) => {
            failed(&mut sink, err.to_string());
            return WsHandle { commands: None };
        }
    };
    let (tx, rx) = mpsc::sync_channel(8);
    let state = Arc::new(AtomicU8::new(0));
    let worker_state = state.clone();
    let origin = origin.as_ref().to_owned();
    let sink = Arc::new(std::sync::Mutex::new(Some(sink)));
    let worker_sink = sink.clone();
    let worker = thread::Builder::new().name("mote-ws".into()).stack_size(256 * 1024).spawn(move || {
        let Some(mut sink) = worker_sink.lock().ok().and_then(|mut slot| slot.take()) else { return };
        let result = connect(url, &origin, cookies, protocols).and_then(|(mut ws, protocol)| {
            if !sink(WsEvent::Open { protocol }) {
                return Ok(());
            }
            exchange(&mut ws, &reader, &rx, &worker_state, &mut sink)
        });
        if let Err(error) = result {
            failed(&mut sink, error);
        }
    });
    match worker {
        Ok(_) => WsHandle { commands: Some(Commands { tx, wake, state, closing: AtomicBool::new(false) }) },
        Err(err) => {
            if let Some(mut sink) = sink.lock().ok().and_then(|mut slot| slot.take()) {
                failed(&mut sink, err.to_string());
            }
            WsHandle { commands: None }
        }
    }
}

fn failed(sink: &mut Sink, error: String) {
    if sink(WsEvent::Error(error)) {
        sink(WsEvent::Close { code: 1006, reason: String::new(), clean: false });
    }
}

struct Socket {
    tcp: TcpStream,
    deadline: Option<Instant>,
    reads_left: usize,
    yielded: bool,
}

type Ws = WebSocket<Wire>;

enum Wire {
    Plain(Socket),
    Tls(StreamOwned<ClientConnection, Socket>),
}

impl Wire {
    fn socket(&mut self) -> &mut Socket {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => &mut stream.sock,
        }
    }

    fn wants_write(&self) -> bool {
        matches!(self, Self::Tls(stream) if stream.conn.wants_write())
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

fn time_left(deadline: Instant) -> io::Result<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        Err(io::Error::new(io::ErrorKind::TimedOut, "WebSocket deadline exceeded"))
    } else {
        Ok(remaining)
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            self.tcp.set_read_timeout(Some(time_left(deadline)?))?;
        } else if self.reads_left == 0 {
            self.yielded = true;
            return Err(io::ErrorKind::WouldBlock.into());
        } else {
            self.reads_left -= 1;
        }
        self.tcp.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(deadline) = self.deadline {
            self.tcp.set_write_timeout(Some(time_left(deadline)?))?;
        }
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn tls_socket(url: &Url, socket: Socket) -> Result<Wire, String> {
    static CONFIG: LazyLock<Result<Arc<ClientConfig>, rustls::Error>> = LazyLock::new(|| {
        ClientConfig::builder_with_provider(super::tls_provider())
            .with_safe_default_protocol_versions()
            .map(|builder| Arc::new(builder.with_root_certificates(super::tls_roots()).with_no_client_auth()))
    });
    let config = CONFIG.as_ref().map_err(|err| err.to_string())?.clone();
    let host = url.host_str().ok_or("WebSocket URL missing host")?;
    let host = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host);
    let name = ServerName::try_from(host.to_owned()).map_err(|err| err.to_string())?;
    let conn = ClientConnection::new(config, name).map_err(|err| err.to_string())?;
    Ok(Wire::Tls(StreamOwned::new(conn, socket)))
}

fn connect(url: Url, origin: &str, cookies: Option<String>, protocols: Vec<String>) -> Result<(Ws, String), String> {
    if !matches!(url.scheme(), "ws" | "wss")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid WebSocket URL".into());
    }
    if url.scheme() == "ws" && origin.starts_with("https://") && !super::loopback(&url) {
        return Err("insecure WebSocket blocked from HTTPS".into());
    }
    let mut seen = std::collections::HashSet::new();
    if protocols.iter().any(|p| !super::cors::token(p) || !seen.insert(p.as_str())) {
        return Err("invalid WebSocket subprotocol".into());
    }
    let mut request = url.as_str().into_client_request().map_err(|e| e.to_string())?;
    let headers = request.headers_mut();
    let origin = HeaderValue::from_str(origin).map_err(|e| e.to_string())?;
    headers.insert("origin", origin);
    headers.insert("user-agent", HeaderValue::from_static(super::USER_AGENT));
    if let Some(cookies) = cookies {
        headers.insert("cookie", HeaderValue::from_str(&cookies).map_err(|e| e.to_string())?);
    }
    if !protocols.is_empty() {
        headers
            .insert("sec-websocket-protocol", HeaderValue::from_str(&protocols.join(", ")).map_err(|e| e.to_string())?);
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    let local;
    let resolved;
    let addresses: &[std::net::SocketAddr] = if url.host_str().is_some_and(super::loopback_name) {
        local = super::loopback_addresses(url.port_or_known_default().ok_or("WebSocket URL missing port")?);
        &local
    } else {
        resolved = url.socket_addrs(|| None).map_err(|e| e.to_string())?;
        &resolved
    };
    let mut last_error = None;
    let mut tcp = None;
    for addr in addresses {
        let remaining = time_left(deadline).map_err(|e| e.to_string())?;
        match TcpStream::connect_timeout(addr, remaining.min(Duration::from_secs(5))) {
            Ok(sock) => {
                tcp = Some(sock);
                break;
            }
            Err(e) => last_error = Some(e),
        }
    }
    let tcp =
        tcp.ok_or_else(|| last_error.map_or_else(|| "WebSocket host has no addresses".into(), |e| e.to_string()))?;
    tcp.set_nodelay(true).map_err(|e| e.to_string())?;
    let sock = Socket { tcp, deadline: Some(deadline), reads_left: 0, yielded: false };
    let stream = if url.scheme() == "wss" { tls_socket(&url, sock)? } else { Wire::Plain(sock) };
    let config = WebSocketConfig::default()
        .read_buffer_size(8 * 1024)
        .write_buffer_size(8 * 1024)
        .max_write_buffer_size(MAX_MESSAGE + 1024)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (mut ws, response) = client_with_config(request, stream, Some(config)).map_err(|e| e.to_string())?;
    let headers = response.headers();
    if headers.get_all("sec-websocket-protocol").iter().count() > 1 || headers.contains_key("sec-websocket-extensions")
    {
        return Err("invalid WebSocket negotiation".into());
    }
    let protocol = headers.get("sec-websocket-protocol").and_then(|h| h.to_str().ok()).unwrap_or_default().to_owned();
    let sock = ws.get_mut().socket();
    sock.tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
    sock.deadline = None;
    Ok((ws, protocol))
}

fn blocked(error: &Error) -> bool {
    matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::WouldBlock)
}

fn exchange(
    ws: &mut Ws,
    mut wake: &UnixStream,
    rx: &Receiver<Message>,
    state: &AtomicU8,
    sink: &mut Sink,
) -> Result<(), String> {
    let tcp = ws.get_mut().socket().tcp.as_raw_fd();
    let mut close_deadline = None;
    let mut peer_close = None;
    let mut output_pending = false;
    loop {
        match state.load(Ordering::Acquire) {
            OVERFLOW => return Err("WebSocket send queue limit exceeded".into()),
            DROPPED => return Ok(()),
            _ => {}
        }
        if close_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("WebSocket close timed out".into());
        }
        if output_pending {
            output_pending = flush(ws)?;
        }
        if !output_pending && close_deadline.is_none() {
            for _ in 0..8 {
                let msg = match rx.try_recv() {
                    Ok(msg) => msg,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return Ok(()),
                };
                if msg.is_close() {
                    close_deadline = Some(Instant::now() + CLOSE_TIMEOUT);
                }
                match ws.send(msg) {
                    Ok(()) => {}
                    Err(e) if blocked(&e) => {
                        output_pending = true;
                        break;
                    }
                    Err(e) => return Err(e.to_string()),
                }
                if close_deadline.is_some() {
                    break;
                }
            }
        }
        // Drain already-decoded TLS and WebSocket data before blocking on descriptors.
        let mut drained = false;
        for _ in 0..16 {
            let sock = ws.get_mut().socket();
            sock.reads_left = 32;
            sock.yielded = false;
            match ws.read() {
                Ok(Message::Text(text)) => {
                    if !sink(WsEvent::Text(
                        String::from_utf8(Vec::from(tungstenite::Bytes::from(text))).map_err(|e| e.to_string())?,
                    )) {
                        return Ok(());
                    }
                }
                Ok(Message::Binary(data)) => {
                    if !sink(WsEvent::Binary(data.into())) {
                        return Ok(());
                    }
                }
                Ok(Message::Ping(_)) => {
                    output_pending = flush(ws)?;
                }
                Ok(Message::Close(frame)) => {
                    peer_close = Some(frame);
                    close_deadline.get_or_insert_with(|| Instant::now() + CLOSE_TIMEOUT);
                    output_pending = flush(ws)?;
                }
                Ok(_) => {}
                Err(e) if blocked(&e) => {
                    drained = !ws.get_mut().socket().yielded;
                    break;
                }
                Err(Error::ConnectionClosed) => {
                    let (code, reason) =
                        peer_close.flatten().map_or((1005, String::new()), |f| (f.code.into(), f.reason.to_string()));
                    sink(WsEvent::Close { code, reason, clean: true });
                    return Ok(());
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        if !drained {
            continue;
        }
        let tls_write = ws.get_ref().wants_write();
        let mut fds = [
            libc::pollfd {
                fd: tcp,
                events: libc::POLLIN | if output_pending || tls_write { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd { fd: wake.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let timeout = close_deadline
            .map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_millis().clamp(1, i32::MAX as u128) as i32);
        // Both descriptors are borrowed for the lifetime of the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err.to_string());
            }
        } else if fds[1].revents != 0 {
            let mut bytes = [0; 64];
            match wake.read(&mut bytes) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

fn flush(ws: &mut Ws) -> Result<bool, String> {
    match ws.flush() {
        Ok(()) => Ok(false),
        Err(e) if blocked(&e) => Ok(true),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use tungstenite::handshake::server::{Request, Response};

    #[test]
    fn sends_while_the_server_is_waiting_and_receives_close() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("ws://{}", listener.local_addr().unwrap())).unwrap();
        let server = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut ws = tungstenite::accept_hdr(tcp, |req: &Request, mut res: Response| {
                assert_eq!(req.headers()["origin"], "http://example.test");
                assert_eq!(req.headers()["cookie"], "session=demo");
                res.headers_mut().insert("sec-websocket-protocol", HeaderValue::from_static("demo"));
                Ok(res)
            })
            .unwrap();
            assert_eq!(ws.read().unwrap(), Message::text("hello"));
            ws.send(Message::binary(vec![1, 2])).unwrap();
            ws.close(Some(CloseFrame { code: 1000.into(), reason: "done".into() })).unwrap();
            assert!(matches!(ws.read(), Ok(Message::Close(_)) | Err(Error::ConnectionClosed)));
        });
        let (tx, rx) = mpsc::channel();
        let handle = open(
            url,
            "http://example.test",
            Some("session=demo".into()),
            vec!["demo".into()],
            Box::new(move |event| tx.send(event).is_ok()),
        );
        let next = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(next(), WsEvent::Open { protocol } if protocol == "demo"));
        handle.send_text("hello".into());
        assert!(matches!(next(), WsEvent::Binary(data) if data == [1, 2]));
        assert!(matches!(next(), WsEvent::Close { code: 1000, reason, clean: true } if reason == "done"));
        server.join().unwrap();
    }
}
