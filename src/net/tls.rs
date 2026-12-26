use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, HandshakeKind, StreamOwned};
use ureq::unversioned::transport::{Buffers, ConnectionDetails, NextTimeout, ShutdownHandle, Transport};
use ureq::{Error, Timeout};

use super::{IO_BUFFER, MAX_RESPONSE_HEADER};

#[derive(Default)]
pub(super) struct Sessions {
    authenticated: OnceLock<Result<Arc<ClientConfig>, rustls::Error>>,
    anonymous: OnceLock<Result<Arc<ClientConfig>, rustls::Error>>,
}

impl Sessions {
    fn config(&self, credentials: bool) -> Result<Arc<ClientConfig>, Error> {
        let slot = if credentials { &self.authenticated } else { &self.anonymous };
        Ok(slot
            .get_or_init(|| {
                Ok(Arc::new(
                    ClientConfig::builder_with_provider(super::tls_provider())
                        .with_safe_default_protocol_versions()?
                        .with_root_certificates(super::tls_roots())
                        .with_no_client_auth(),
                ))
            })
            .as_ref()
            .map_err(Clone::clone)?
            .clone())
    }

    pub fn open(
        &self,
        details: &ConnectionDetails<'_>,
        credentials: bool,
    ) -> Result<(Box<dyn Transport>, bool), Error> {
        let start = Instant::now();
        let budget =
            if details.timeout.after.is_not_happening() { Duration::from_secs(15) } else { *details.timeout.after };
        let reason = details.timeout.reason;
        let deadline = start + budget;
        let tcp = connect_tcp(&details.addrs, deadline, reason)?;
        tcp.set_nodelay(details.config.no_delay())?;
        let tcp = Arc::new(tcp);
        let shutdown: Arc<dyn ShutdownHandle> = tcp.clone();
        (details.register_shutdown)(Arc::downgrade(&shutdown))?;
        let host = details.uri.host().ok_or(Error::HostNotFound)?;
        let host = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(host);
        let name = ServerName::try_from(host.to_owned()).map_err(|_| Error::Tls("invalid TLS server name"))?;
        let mut conn = ClientConnection::new(self.config(credentials)?, name)?;
        let mut socket = TimedTcp::new(tcp);
        socket.deadline = Some(deadline);
        conn.complete_io(&mut socket).map_err(|e| timed(e, reason))?;
        let resumed = conn.handshake_kind() == Some(HandshakeKind::Resumed);
        let transport = TlsTransport {
            stream: StreamOwned::new(conn, socket),
            buffers: HttpBuffers::new(details.config.output_buffer_size()),
        };
        Ok((Box::new(transport), resumed))
    }
}

fn connect_tcp(addresses: &[SocketAddr], deadline: Instant, reason: Timeout) -> Result<TcpStream, Error> {
    let mut last = Error::ConnectionFailed;
    for (i, address) in addresses.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Timeout(reason));
        }
        let share = (remaining / (addresses.len() - i) as u32).max(Duration::from_millis(1)).min(remaining);
        match TcpStream::connect_timeout(address, share) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last = timed(e, reason),
        }
    }
    Err(last)
}

fn timed(error: io::Error, phase: Timeout) -> Error {
    if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) {
        Error::Timeout(phase)
    } else {
        Error::Io(error)
    }
}

struct TimedTcp {
    socket: Arc<TcpStream>,
    deadline: Option<Instant>,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    probe_reads: Option<u8>,
}

impl TimedTcp {
    fn new(socket: Arc<TcpStream>) -> Self {
        Self { socket, deadline: None, read_timeout: None, write_timeout: None, probe_reads: None }
    }

    fn timeout(&self) -> io::Result<Option<Duration>> {
        let Some(deadline) = self.deadline else { return Ok(None) };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(Duration::from_millis(remaining.as_millis().clamp(1, u64::MAX as u128) as u64)))
    }

    fn use_timeout(&mut self, timeout: NextTimeout) {
        self.deadline =
            if timeout.after.is_not_happening() { None } else { Instant::now().checked_add(*timeout.after) };
    }
}

fn set_timeout(
    socket: &TcpStream,
    timeout: Option<Duration>,
    cached: &mut Option<Duration>,
    apply: fn(&TcpStream, Option<Duration>) -> io::Result<()>,
) -> io::Result<()> {
    if timeout != *cached {
        match apply(socket, timeout) {
            Ok(()) => *cached = timeout,
            // XNU can reject the update on a reset socket while received data is still readable.
            Err(error) if cfg!(target_os = "macos") && error.kind() == io::ErrorKind::InvalidInput => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Read for TimedTcp {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if let Some(left) = &mut self.probe_reads {
            if *left == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            *left -= 1;
            return (&*self.socket).read(bytes);
        }
        let timeout = self.timeout()?;
        set_timeout(&self.socket, timeout, &mut self.read_timeout, TcpStream::set_read_timeout)?;
        (&*self.socket).read(bytes)
    }
}

impl Write for TimedTcp {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.probe_reads.is_none() {
            let timeout = self.timeout()?;
            set_timeout(&self.socket, timeout, &mut self.write_timeout, TcpStream::set_write_timeout)?;
        }
        (&*self.socket).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct HttpBuffers {
    input: Vec<u8>,
    start: usize,
    end: usize,
    progressed: bool,
    output: Vec<u8>,
    output_size: usize,
    scratch: Vec<u8>,
}

impl HttpBuffers {
    fn new(output_size: usize) -> Self {
        Self {
            input: Vec::new(),
            start: 0,
            end: 0,
            progressed: false,
            output: Vec::new(),
            output_size,
            scratch: Vec::new(),
        }
    }

    fn make_input_room(&mut self) {
        if self.end < self.input.len() {
            return;
        }
        if self.start != 0 {
            self.input.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
        } else if self.end < MAX_RESPONSE_HEADER {
            self.input.resize((2 * self.end).clamp(IO_BUFFER, MAX_RESPONSE_HEADER), 0);
        }
    }
}

impl Buffers for HttpBuffers {
    fn output(&mut self) -> &mut [u8] {
        self.output.resize(self.output_size, 0);
        &mut self.output
    }

    fn input(&self) -> &[u8] {
        &self.input[self.start..self.end]
    }

    fn input_append_buf(&mut self) -> &mut [u8] {
        self.make_input_room();
        &mut self.input[self.end..]
    }

    fn input_appended(&mut self, amount: usize) {
        self.end += amount;
    }

    fn input_consume(&mut self, amount: usize) {
        self.start += amount;
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        self.progressed = amount != 0;
    }

    fn can_use_input(&self) -> bool {
        self.progressed && self.start != self.end
    }

    fn tmp_and_output(&mut self) -> (&mut [u8], &mut [u8]) {
        self.make_input_room();
        self.output.resize(self.output_size, 0);
        if self.end < self.input.len() {
            (&mut self.input[self.end..], &mut self.output)
        } else {
            self.scratch.resize(self.output_size, 0);
            (&mut self.scratch, &mut self.output)
        }
    }
}

struct TlsTransport {
    stream: StreamOwned<ClientConnection, TimedTcp>,
    buffers: HttpBuffers,
}

impl fmt::Debug for TlsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsTransport")
    }
}

impl Transport for TlsTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        let timeout = timeout.for_write();
        self.stream.sock.use_timeout(timeout);
        self.stream.write_all(&self.buffers.output()[..amount]).map_err(|e| timed(e, timeout.reason))
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let timeout = timeout.for_read();
        self.stream.sock.use_timeout(timeout);
        let input = self.buffers.input_append_buf();
        if input.is_empty() {
            return Err(Error::LargeResponseHeader(MAX_RESPONSE_HEADER + 1, MAX_RESPONSE_HEADER));
        }
        let read = self.stream.read(input).map_err(|e| timed(e, timeout.reason))?;
        self.buffers.input_appended(read);
        Ok(read != 0)
    }

    fn is_open(&mut self) -> bool {
        if self.stream.sock.socket.set_nonblocking(true).is_err() {
            return false;
        }
        // A TCP probe mistakes TLS session tickets for unsolicited HTTP data.
        // Let rustls process them before deciding whether the socket is reusable.
        self.stream.sock.probe_reads = Some(8);
        let result = self.stream.read(&mut [0u8; 1]);
        let exhausted = self.stream.sock.probe_reads.take() == Some(0);
        let reset = self.stream.sock.socket.set_nonblocking(false);
        reset.is_ok() && !exhausted && matches!(result, Err(error) if error.kind() == io::ErrorKind::WouldBlock)
    }

    fn is_tls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime, pem::PemObject};
    use rustls::time_provider::TimeProvider;
    use rustls::{RootCertStore, ServerConfig, ServerConnection};
    use std::net::TcpListener;
    use ureq::unversioned::{
        resolver::{DefaultResolver, Resolver},
        transport::time::Instant as UInstant,
    };

    const CERT: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIBbzCCARWgAwIBAgIUEb9vDzmgirhAdP14gmZH9AxeuEgwCgYIKoZIzj0EAwIw
FDESMBAGA1UEAwwJbG9jYWxob3N0MB4XDTI2MTIyNjA3MjgxMloXDTI3MDEyNTA3
MjgxMlowFDESMBAGA1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0D
AQcDQgAEOtfzXTt0KVJjQi2tro8PW7BBEHBIPlka1198xc62Bk6/x6fpSAGMwAGi
ty9rIN8Yopo4lUS2dMv4wuvUoeF8AaNFMEMwHQYDVR0OBBYEFAiaz/G2DrRoCHX+
6HFDyxcVKRRSMBQGA1UdEQQNMAuCCWxvY2FsaG9zdDAMBgNVHRMBAf8EAjAAMAoG
CCqGSM49BAMCA0gAMEUCIQDfybz6aEw6ftXFZ85qObYfnBC/VehS9W6J3bmxjs/l
fwIgPi97RcSmjKixqUNx1usyOYccV46PXXOGaE8KqNjfjtQ=
-----END CERTIFICATE-----";
    const TEST_KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgvjV1NperfrYVOOhq
Mmau9tfz567cNIYF9ZqA6iCr3BGhRANCAAQ61/NdO3QpUmNCLa2ujw9bsEEQcEg+
WRrXX3zFzrYGTr/Hp+lIAYzAAaK3L2sg3xiimjiVRLZ0y/jC69Sh4XwB
-----END PRIVATE KEY-----";

    #[derive(Debug)]
    struct FixtureTime;

    impl TimeProvider for FixtureTime {
        fn current_time(&self) -> Option<UnixTime> {
            Some(UnixTime::since_unix_epoch(Duration::from_secs(1_798_300_000)))
        }
    }

    #[test]
    fn keeps_tls_sockets_and_resumes_only_in_the_same_credential_mode() {
        let cert = CertificateDer::from_pem_slice(CERT).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let server = Arc::new(
            ServerConfig::builder_with_provider(super::super::tls_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], PrivateKeyDer::from_pem_slice(TEST_KEY).unwrap())
                .unwrap(),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Security-Policy: {}\r\nContent-Length: 0\r\n\r\n",
            "x".repeat(IO_BUFFER + 512)
        );
        let len = response.len();
        let worker = std::thread::spawn(move || {
            for expected in [HandshakeKind::Full, HandshakeKind::Resumed, HandshakeKind::Full] {
                let (tcp, _) = listener.accept().unwrap();
                tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut wire = StreamOwned::new(ServerConnection::new(server.clone()).unwrap(), tcp);
                let mut bytes = [0; 2];
                wire.read_exact(&mut bytes).unwrap();
                assert_eq!(&bytes, b"go");
                assert_eq!(wire.conn.handshake_kind(), Some(expected));
                wire.write_all(response.as_bytes()).unwrap();
                assert_eq!(wire.read(&mut bytes).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
            }
        });

        let sessions = Sessions::default();
        let roots = Arc::new(roots);
        for slot in [&sessions.authenticated, &sessions.anonymous] {
            let client = ClientConfig::builder_with_details(super::super::tls_provider(), Arc::new(FixtureTime))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots.clone())
                .with_no_client_auth();
            slot.set(Ok(Arc::new(client))).unwrap();
        }
        let uri = format!("https://localhost:{}", addr.port()).parse().unwrap();
        let config = ureq::Agent::config_builder().proxy(None).build();
        let timeout = NextTimeout { after: Duration::from_secs(3).into(), ..NextTimeout::default() };
        let resolver = DefaultResolver::default();
        let mut addrs = resolver.empty();
        addrs.push(addr);
        let details = ConnectionDetails {
            uri: &uri,
            addrs,
            config: &config,
            request_level: false,
            resolver: &resolver,
            now: UInstant::now(),
            timeout,
            current_time: Arc::new(UInstant::now),
            run_connector: Arc::new(|_| Err(Error::ConnectionFailed)),
            register_shutdown: Arc::new(|_| Ok(())),
        };
        for (credentialed, should_resume) in [(true, false), (true, true), (false, false)] {
            let (mut wire, resumed) = sessions.open(&details, credentialed).unwrap();
            assert_eq!(resumed, should_resume);
            assert!(wire.is_open());
            wire.buffers().output()[..2].copy_from_slice(b"go");
            wire.transmit_output(2, timeout).unwrap();
            while wire.buffers().input().len() < len {
                assert!(wire.await_input(timeout).unwrap());
            }
            let input = wire.buffers().input();
            assert_eq!(input.len(), len);
            assert!(input.starts_with(b"HTTP/1.1 200 OK\r\n"));
            assert!(input.ends_with(b"\r\n\r\n"));
        }
        worker.join().unwrap();
    }
}
