use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::time::Instant as UInstant;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, ShutdownHandle, Transport,
};
use ureq::{Error, Timeout};
use url::Url;

use super::{ABORTED, IDLE, MAX_PER_HOST, TIMEOUT, lock, loopback_addresses, loopback_name, tls};

const MAX_IDLE: usize = 8;
const MAX_IDLE_PER_HOST: usize = 2;
const MAX_IDLE_AGE: Duration = Duration::from_secs(30);
const DNS_AGE: Duration = Duration::from_secs(60);
const DNS_WORKERS: usize = 2;
const MAX_DNS_QUEUE: usize = 16;

type Shutdown = Weak<dyn ShutdownHandle>;

#[derive(Default)]
pub(super) struct Stop {
    aborted: AtomicBool,
    current: Mutex<Option<Arc<Attempt>>>,
}

impl Stop {
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        if let Some(attempt) = lock(&self.current).take() {
            attempt.cancel();
        }
    }

    pub fn aborted(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.aborted() { Err(ABORTED.into()) } else { Ok(()) }
    }

    pub fn begin(&self, force_fresh: bool, credentials: bool, dial_budget: Duration) -> Result<Arc<Attempt>, String> {
        let mut current = lock(&self.current);
        self.check()?;
        let attempt = Arc::new(Attempt {
            force_fresh,
            credentials,
            dial_deadline: Instant::now() + dial_budget,
            state: Mutex::default(),
        });
        *current = Some(attempt.clone());
        Ok(attempt)
    }

    pub fn finish(&self) {
        lock(&self.current).take();
    }
}

pub(super) struct Attempt {
    force_fresh: bool,
    credentials: bool,
    dial_deadline: Instant,
    state: Mutex<AttemptState>,
}

#[derive(Default)]
struct AttemptState {
    shutdown: Option<Shutdown>,
    cancelled: bool,
    reused: bool,
    wrote: bool,
    received: bool,
    reuse_age: Option<Duration>,
    reusable: Option<Reusable>,
}

thread_local! { static CURRENT: RefCell<Option<Arc<Attempt>>> = const { RefCell::new(None) }; }

impl Attempt {
    pub fn run<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
        CURRENT.with(|current| {
            struct Restore<'a>(&'a RefCell<Option<Arc<Attempt>>>, Option<Arc<Attempt>>);
            impl Drop for Restore<'_> {
                fn drop(&mut self) {
                    self.0.replace(self.1.take());
                }
            }
            let _restore = Restore(current, current.replace(Some(self.clone())));
            f()
        })
    }

    fn current() -> Option<Arc<Self>> {
        CURRENT.with(|current| current.borrow().clone())
    }

    fn install(&self, shutdown: Option<Shutdown>, reused: bool) -> Result<(), Error> {
        let mut state = lock(&self.state);
        if state.cancelled {
            return Err(aborted_io());
        }
        state.reused = reused;
        state.shutdown = shutdown;
        Ok(())
    }

    fn release(&self) -> bool {
        let mut state = lock(&self.state);
        state.shutdown = None;
        !state.cancelled
    }

    fn cancel(&self) {
        let mut state = lock(&self.state);
        state.cancelled = true;
        if let Some(handle) = state.shutdown.take().and_then(|handle| handle.upgrade()) {
            handle.shutdown();
        }
    }

    fn timeout(&self, mut timeout: NextTimeout, phase: Timeout) -> Result<NextTimeout, Error> {
        if lock(&self.state).cancelled {
            return Err(aborted_io());
        }
        let left = self.dial_deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout(phase));
        }
        if *timeout.after >= left {
            timeout.after = left.into();
            timeout.reason = phase;
        }
        Ok(timeout)
    }

    pub fn response_headers(&self, headers: &ureq::http::HeaderMap) {
        let age = headers
            .get_all("keep-alive")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split([',', ';']))
            .filter_map(|directive| {
                let (name, value) = directive.split_once('=')?;
                if !name.trim().eq_ignore_ascii_case("timeout") {
                    return None;
                }
                value.trim().trim_matches('"').parse::<u64>().ok().map(Duration::from_secs)
            })
            .min()
            .unwrap_or(MAX_IDLE_AGE)
            .min(MAX_IDLE_AGE);
        let mut state = lock(&self.state);
        state.reuse_age = Some(age);
        if let Some(reusable) = state.reusable.take() {
            drop(state);
            reusable.save(age, false);
        }
    }

    pub fn can_retry(&self, error: &Error, method: &str) -> bool {
        let stale = matches!(error, Error::Io(e) if matches!(e.kind(), io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NotConnected));
        let state = lock(&self.state);
        stale
            && state.reused
            && !state.received
            && !state.cancelled
            && (!state.wrote || matches!(method, "DELETE" | "GET" | "HEAD" | "OPTIONS" | "PUT"))
    }
}

fn aborted_io() -> Error {
    io::Error::new(io::ErrorKind::Interrupted, ABORTED).into()
}

pub(super) fn format_error(error: Error, host: &str) -> String {
    let phase = match &error {
        Error::Timeout(phase) => Some(*phase),
        Error::Io(io) => match io.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            Some(Error::Timeout(phase)) => Some(*phase),
            _ => None,
        },
        _ => None,
    };
    match phase {
        Some(Timeout::Resolve) => format!("DNS timeout for {host}"),
        Some(Timeout::Connect) => format!("connection timeout for {host}"),
        Some(Timeout::Global) => format!("{TIMEOUT} for {host}"),
        _ => error.to_string(),
    }
}

pub(super) struct Connections {
    id: usize,
    generation: AtomicUsize,
    dns: SharedResolver,
    tls: tls::Sessions,
    opened: AtomicUsize,
    reused: AtomicUsize,
    preconnected: AtomicUsize,
    tls_handshakes: AtomicUsize,
    tls_resumed: AtomicUsize,
}

impl Default for Connections {
    fn default() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            generation: AtomicUsize::new(0),
            dns: SharedResolver::default(),
            tls: tls::Sessions::default(),
            opened: AtomicUsize::new(0),
            reused: AtomicUsize::new(0),
            preconnected: AtomicUsize::new(0),
            tls_handshakes: AtomicUsize::new(0),
            tls_resumed: AtomicUsize::new(0),
        }
    }
}

#[derive(Default)]
struct Idle {
    sockets: VecDeque<IdleSocket>,
}

static IDLE_SOCKETS: LazyLock<Mutex<Idle>> = LazyLock::new(Mutex::default);

#[derive(PartialEq, Eq)]
struct Endpoint {
    profile: usize,
    credentials: bool,
    tls: bool,
    authority: ureq::http::uri::Authority,
    proxy: Option<ureq::Proxy>,
}

impl Endpoint {
    fn from(details: &ConnectionDetails<'_>, profile: usize, credentials: bool) -> Option<Self> {
        Some(Self {
            profile,
            credentials,
            tls: details.needs_tls(),
            authority: details.uri.authority()?.clone(),
            proxy: details.config.proxy().filter(|proxy| !proxy.is_no_proxy(details.uri)).cloned(),
        })
    }

    fn host(&self) -> &str {
        self.authority.host().trim_end_matches('.')
    }
}

struct Socket {
    transport: Box<dyn Transport>,
    shutdown: Option<Shutdown>,
    _live: LiveSocket,
}

static LIVE_SOCKETS: Mutex<Vec<(Arc<str>, usize)>> = Mutex::new(Vec::new());

struct LiveSocket(Arc<str>);

impl LiveSocket {
    fn claim(host: &str, hint: bool) -> Result<Self, Error> {
        let mut idle = lock(&IDLE_SOCKETS);
        loop {
            let mut live = lock(&LIVE_SOCKETS);
            if let Some((name, count)) = live.iter_mut().find(|(name, _)| name.as_ref() == host) {
                if *count < MAX_PER_HOST {
                    *count += 1;
                    return Ok(Self(name.clone()));
                }
            } else {
                let host: Arc<str> = host.into();
                live.push((host.clone(), 1));
                return Ok(Self(host));
            }
            drop(live);
            if hint {
                return Err(Error::ConnectionFailed);
            }
            let i =
                idle.sockets.iter().position(|entry| entry.endpoint.host() == host).ok_or(Error::ConnectionFailed)?;
            idle.sockets.remove(i);
        }
    }
}

impl Drop for LiveSocket {
    fn drop(&mut self) {
        let mut live = lock(&LIVE_SOCKETS);
        if let Some(i) = live.iter().position(|(host, _)| Arc::ptr_eq(host, &self.0)) {
            live[i].1 -= 1;
            if live[i].1 == 0 {
                live.swap_remove(i);
            }
        }
    }
}

struct IdleSocket {
    endpoint: Endpoint,
    socket: Socket,
    expires: Instant,
}

struct Reusable {
    connections: Arc<Connections>,
    generation: usize,
    endpoint: Endpoint,
    socket: Socket,
}

impl Reusable {
    fn save(self, age: Duration, hint: bool) -> bool {
        if age.is_zero() {
            return false;
        }
        let mut idle = lock(&IDLE_SOCKETS);
        self.connections.generation() == self.generation && idle.put(self.endpoint, self.socket, age, hint)
    }
}

impl Idle {
    fn expire(&mut self) {
        let now = Instant::now();
        self.sockets.retain(|entry| entry.expires > now);
    }

    fn put(&mut self, endpoint: Endpoint, socket: Socket, age: Duration, hint: bool) -> bool {
        self.expire();
        let host = |entry: &&IdleSocket| entry.endpoint.host() == endpoint.host();
        let host_full = self.sockets.iter().filter(host).count() >= MAX_IDLE_PER_HOST;
        if hint && (host_full || self.sockets.len() >= MAX_IDLE) {
            return false;
        }
        if host_full && let Some(i) = self.sockets.iter().position(|entry| host(&entry)) {
            self.sockets.remove(i);
        }
        if self.sockets.len() >= MAX_IDLE {
            self.sockets.pop_front();
        }
        self.sockets.push_back(IdleSocket { endpoint, socket, expires: Instant::now() + age });
        true
    }

    fn take(&mut self, endpoint: &Endpoint) -> Option<Socket> {
        while let Some(i) = self.sockets.iter().rposition(|entry| entry.endpoint == *endpoint) {
            let mut entry = self.sockets.remove(i)?;
            if entry.socket.transport.is_open() {
                return Some(entry.socket);
            }
        }
        None
    }
}

impl Connections {
    pub fn agent(self: &Arc<Self>) -> ureq::Agent {
        ureq::Agent::with_parts(default_config(), PoolConnector(self.clone()), self.dns.clone())
    }

    pub fn trim(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        lock(&IDLE_SOCKETS).sockets.retain(|entry| entry.endpoint.profile != self.id);
        self.dns.trim();
    }

    pub fn generation(&self) -> usize {
        self.generation.load(Ordering::Acquire)
    }

    pub fn stats(&self) -> (usize, usize, usize, usize, usize, usize) {
        let mut idle = lock(&IDLE_SOCKETS);
        idle.expire();
        (
            idle.sockets.iter().filter(|entry| entry.endpoint.profile == self.id).count(),
            self.opened.load(Ordering::Relaxed),
            self.reused.load(Ordering::Relaxed),
            self.preconnected.load(Ordering::Relaxed),
            self.tls_handshakes.load(Ordering::Relaxed),
            self.tls_resumed.load(Ordering::Relaxed),
        )
    }

    pub fn preconnect(self: &Arc<Self>, url: &Url, stop: &Stop, budget: Duration, generation: usize) {
        let origin = url.origin().ascii_serialization();
        let Ok(uri) = origin.parse::<Uri>() else { return };
        let config = default_config();
        if config.proxy().is_some_and(|proxy| !proxy.is_no_proxy(&uri)) && !super::loopback(url) {
            return;
        }
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .tls_config(config.tls_config().clone())
            .input_buffer_size(config.input_buffer_size())
            .output_buffer_size(config.output_buffer_size())
            .build();
        let Some(authority) = uri.authority() else { return };
        let endpoint = Endpoint {
            profile: self.id,
            credentials: true,
            authority: authority.clone(),
            tls: url.scheme() == "https",
            proxy: None,
        };
        {
            let mut idle = lock(&IDLE_SOCKETS);
            idle.expire();
            if self.generation() != generation
                || idle.sockets.len() >= MAX_IDLE
                || idle.sockets.iter().any(|entry| entry.endpoint == endpoint)
                || idle.sockets.iter().filter(|entry| entry.endpoint.host() == endpoint.host()).count()
                    >= MAX_IDLE_PER_HOST
            {
                return;
            }
        }
        let Ok(attempt) = stop.begin(false, true, budget) else { return };
        let result = attempt.run(|| {
            let now = Arc::new(UInstant::now);
            let addrs = self.dns.resolve(&uri, &config, NextTimeout::default())?;
            let timeout = attempt.timeout(NextTimeout::default(), Timeout::Connect)?;
            let details = ConnectionDetails {
                uri: &uri,
                addrs,
                config: &config,
                request_level: false,
                resolver: &self.dns,
                now: now(),
                timeout,
                current_time: now,
                run_connector: Arc::new(raw_connector),
                register_shutdown: Arc::new(|_| Ok(())),
            };
            self.open(&details, &attempt, true)
        });
        if let Ok(mut socket) = result
            && attempt.release()
            && socket.transport.is_open()
        {
            let recycled =
                Reusable { connections: self.clone(), generation, endpoint, socket }.save(MAX_IDLE_AGE, true);
            if recycled {
                self.preconnected.fetch_add(1, Ordering::Relaxed);
            }
        }
        stop.finish();
    }

    fn open(&self, details: &ConnectionDetails<'_>, attempt: &Arc<Attempt>, hint: bool) -> Result<Socket, Error> {
        let timeout = attempt.timeout(details.timeout, Timeout::Connect)?;
        let registering = attempt.clone();
        let details = ConnectionDetails {
            uri: details.uri,
            addrs: details.addrs.clone(),
            config: details.config,
            request_level: false,
            resolver: details.resolver,
            now: (details.current_time)(),
            timeout,
            current_time: details.current_time.clone(),
            run_connector: Arc::new(raw_connector),
            register_shutdown: Arc::new(move |handle| registering.install(Some(handle), false)),
        };
        let host = details.uri.host().ok_or(Error::HostNotFound)?.trim_end_matches('.');
        let live = LiveSocket::claim(host, hint)?;
        let transport =
            if details.needs_tls() && details.config.proxy().is_none_or(|proxy| proxy.is_no_proxy(details.uri)) {
                let (transport, resumed) = self.tls.open(&details, attempt.credentials)?;
                self.tls_handshakes.fetch_add(1, Ordering::Relaxed);
                if resumed {
                    self.tls_resumed.fetch_add(1, Ordering::Relaxed);
                }
                transport
            } else {
                raw_connector(&details)?
            };
        self.opened.fetch_add(1, Ordering::Relaxed);
        Ok(Socket { transport, shutdown: lock(&attempt.state).shutdown.clone(), _live: live })
    }
}

impl Drop for Connections {
    fn drop(&mut self) {
        lock(&IDLE_SOCKETS).sockets.retain(|entry| entry.endpoint.profile != self.id);
    }
}

fn default_config() -> Config {
    static CONFIG: LazyLock<Config> = LazyLock::new(|| {
        let tls = ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(super::tls_provider()).build();
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .tls_config(tls)
            .user_agent(super::USER_AGENT)
            .allow_non_standard_methods(true)
            .max_idle_connections(0)
            .max_response_header_size(super::MAX_RESPONSE_HEADER)
            .input_buffer_size(super::MAX_RESPONSE_HEADER + 1)
            .output_buffer_size(super::IO_BUFFER)
            .build()
    });
    CONFIG.clone()
}

fn raw_connector(details: &ConnectionDetails<'_>) -> Result<Box<dyn Transport>, Error> {
    static CREDENTIALED: LazyLock<DefaultConnector> = LazyLock::new(DefaultConnector::default);
    static ANONYMOUS: LazyLock<DefaultConnector> = LazyLock::new(DefaultConnector::default);
    let connector =
        if Attempt::current().is_none_or(|attempt| attempt.credentials) { &CREDENTIALED } else { &ANONYMOUS };
    connector.connect(details, None)?.ok_or(Error::ConnectionFailed)
}

struct PoolConnector(Arc<Connections>);

impl fmt::Debug for PoolConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PoolConnector")
    }
}

impl Connector for PoolConnector {
    type Out = Tracked;

    fn connect(&self, details: &ConnectionDetails<'_>, _: Option<()>) -> Result<Option<Self::Out>, Error> {
        let attempt = Attempt::current().ok_or(Error::ConnectionFailed)?;
        let endpoint = Endpoint::from(details, self.0.id, attempt.credentials).ok_or(Error::ConnectionFailed)?;
        let (generation, socket) = {
            let mut idle = lock(&IDLE_SOCKETS);
            idle.expire();
            (self.0.generation(), if attempt.force_fresh { None } else { idle.take(&endpoint) })
        };
        let socket = if let Some(socket) = socket {
            attempt.install(socket.shutdown.clone(), true)?;
            self.0.reused.fetch_add(1, Ordering::Relaxed);
            socket
        } else {
            self.0.open(details, &attempt, false)?
        };
        Ok(Some(Tracked {
            socket: Some(socket),
            endpoint: Some(endpoint),
            generation,
            recycle: false,
            connections: self.0.clone(),
            attempt,
        }))
    }
}

struct Tracked {
    socket: Option<Socket>,
    endpoint: Option<Endpoint>,
    generation: usize,
    recycle: bool,
    connections: Arc<Connections>,
    attempt: Arc<Attempt>,
}

impl fmt::Debug for Tracked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Tracked")
    }
}

impl Tracked {
    fn inner(&mut self) -> &mut dyn Transport {
        self.socket.as_mut().unwrap().transport.as_mut()
    }

    fn noted(&mut self, timeout: NextTimeout, maybe: bool) -> Result<bool, Error> {
        let before = self.inner().buffers().input().len();
        let result = if maybe { self.inner().maybe_await_input(timeout) } else { self.inner().await_input(timeout) };
        if before > 0 || !self.inner().buffers().input().is_empty() || matches!(result, Ok(true)) {
            lock(&self.attempt.state).received = true;
        }
        result
    }
}

impl Transport for Tracked {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner().buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        if amount != 0 {
            // Once a write is attempted the OS may have sent bytes, even if write_all fails.
            lock(&self.attempt.state).wrote = true;
        }
        self.inner().transmit_output(amount, timeout)
    }

    fn maybe_await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        self.noted(timeout, true)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        self.noted(timeout, false)
    }

    fn is_open(&mut self) -> bool {
        // ureq's own idle capacity is zero. It probes here only when its HTTP parser
        // says the exchange can reuse the connection, then drops the wrapper.
        let open = self.inner().is_open();
        self.recycle = open;
        open
    }

    fn is_tls(&self) -> bool {
        self.socket.as_ref().is_some_and(|socket| socket.transport.is_tls())
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        let mut state = lock(&self.attempt.state);
        state.shutdown = None;
        if state.cancelled || !self.recycle {
            return;
        }
        let (Some(endpoint), Some(socket)) = (self.endpoint.take(), self.socket.take()) else { return };
        let reusable =
            Reusable { connections: self.connections.clone(), generation: self.generation, endpoint, socket };
        if let Some(age) = state.reuse_age {
            drop(state);
            reusable.save(age, false);
        } else {
            state.reusable = Some(reusable);
        }
    }
}

#[derive(Clone, Default)]
struct SharedResolver(Arc<Mutex<DnsCache>>);

#[derive(Default)]
struct DnsCache {
    generation: u64,
    entries: VecDeque<DnsEntry>,
}

struct DnsEntry {
    host: Box<str>,
    port: u16,
    at: Instant,
    addrs: ResolvedSocketAddrs,
}

impl fmt::Debug for SharedResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedResolver")
    }
}

impl SharedResolver {
    fn trim(&self) {
        let mut dns = lock(&self.0);
        dns.generation = dns.generation.wrapping_add(1);
        dns.entries.clear();
    }
}

impl Resolver for SharedResolver {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, Error> {
        let host = uri.host().ok_or(Error::HostNotFound)?;
        let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("https") { 443 } else { 80 });
        if loopback_name(host) {
            let mut addrs = self.empty();
            for address in loopback_addresses(port) {
                addrs.push(address);
            }
            return Ok(addrs);
        }
        let host_ip = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        if let Ok(ip) = host_ip.parse::<std::net::IpAddr>() {
            let mut addrs = self.empty();
            addrs.push((ip, port).into());
            return Ok(addrs);
        }
        let timeout = match Attempt::current() {
            Some(attempt) => attempt.timeout(timeout, Timeout::Resolve)?,
            None => timeout,
        };
        let generation = {
            let mut dns = lock(&self.0);
            dns.entries.retain(|entry| entry.at.elapsed() < DNS_AGE);
            if let Some(i) = dns.entries.iter().position(|entry| *entry.host == *host && entry.port == port) {
                let entry = dns.entries.remove(i).unwrap();
                let addrs = entry.addrs.clone();
                dns.entries.push_back(entry);
                return Ok(addrs);
            }
            dns.generation
        };
        let saved_uri = uri.clone();
        let saved_config = config.clone();
        let budget = if timeout.after.is_not_happening() { Duration::from_secs(15) } else { *timeout.after };
        let addrs = dns_lookup(budget, move || {
            DefaultResolver::default().resolve(&saved_uri, &saved_config, NextTimeout::default())
        })?;
        let mut dns = lock(&self.0);
        if dns.generation == generation {
            dns.entries.retain(|entry| *entry.host != *host || entry.port != port);
            if dns.entries.len() >= 32 {
                dns.entries.pop_front();
            }
            dns.entries.push_back(DnsEntry { host: host.into(), port, at: Instant::now(), addrs: addrs.clone() });
        }
        Ok(addrs)
    }
}

struct DnsQueue {
    ready: Condvar,
    state: Mutex<DnsQueueState>,
}

#[derive(Default)]
struct DnsQueueState {
    jobs: VecDeque<DnsJob>,
    workers: usize,
    active: usize,
}

struct DnsJob {
    deadline: Instant,
    run: Box<dyn FnOnce() + Send>,
}

fn dns_lookup(
    budget: Duration,
    resolver: impl FnOnce() -> Result<ResolvedSocketAddrs, Error> + Send + 'static,
) -> Result<ResolvedSocketAddrs, Error> {
    static DNS: LazyLock<DnsQueue> = LazyLock::new(|| DnsQueue { ready: Condvar::new(), state: Mutex::default() });
    let deadline = Instant::now() + budget;
    let (tx, rx) = mpsc::sync_channel(1);
    DNS.enqueue(DnsJob {
        deadline,
        run: Box::new(move || {
            let _ = tx.send(resolver());
        }),
    })?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_| Error::Timeout(Timeout::Resolve))?
}

impl DnsQueue {
    fn enqueue(&'static self, job: DnsJob) -> Result<(), Error> {
        let mut state = lock(&self.state);
        state.jobs.retain(|job| job.deadline > Instant::now());
        if state.jobs.len() >= MAX_DNS_QUEUE {
            return Err(Error::Timeout(Timeout::Resolve));
        }
        if state.workers < DNS_WORKERS && state.workers == state.active {
            thread::Builder::new().name("mote-dns".into()).stack_size(128 * 1024).spawn(move || self.work())?;
            state.workers += 1;
        }
        state.jobs.push_back(job);
        self.ready.notify_one();
        Ok(())
    }

    fn work(&self) {
        let mut state = lock(&self.state);
        let mut idle = Instant::now();
        loop {
            if let Some(job) = state.jobs.pop_front() {
                if job.deadline <= Instant::now() {
                    continue;
                }
                state.active += 1;
                drop(state);
                (job.run)();
                state = lock(&self.state);
                state.active -= 1;
                idle = Instant::now();
            } else {
                let wait = IDLE.saturating_sub(idle.elapsed());
                if wait.is_zero() {
                    state.workers -= 1;
                    return;
                }
                (state, _) = self.ready.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_lookup_does_not_hold_request_past_deadline() {
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        let error = dns_lookup(Duration::from_millis(30), move || {
            let _ = rx.recv_timeout(Duration::from_secs(2));
            Err(Error::HostNotFound)
        })
        .unwrap_err();
        assert_eq!(format_error(error, "example.com"), "DNS timeout for example.com");
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = tx.send(());
    }
}
