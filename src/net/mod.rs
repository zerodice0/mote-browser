pub mod cookies;
mod cors;
mod tls;
mod transport;
pub mod ws;

use std::collections::VecDeque;
use std::io::{self, Read};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use ureq::http::{HeaderMap, HeaderName, HeaderValue, Method, Response};
use url::{Host, Url};

use self::transport::{Connections, Stop};

const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_RESPONSE_HEADER: usize = 64 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
const MAX_CACHE: usize = 4 * 1024 * 1024;
const MAX_ACTIVE: usize = 8;
const MAX_PER_HOST: usize = 6;
const MAX_QUEUED: usize = 256;
const MAX_HINTS: usize = 4;
const IO_BUFFER: usize = 8 * 1024;
const IDLE: Duration = Duration::from_secs(2);
const NAVIGATION_DIAL: Duration = Duration::from_secs(8);
const ABORTED: &str = "request aborted";
const TIMEOUT: &str = "request timed out";

macro_rules! user_agent {
    ($platform:literal) => {
        concat!(
            "Mozilla/5.0 (",
            $platform,
            ") AppleWebKit/537.36 (KHTML, like Gecko) mote/",
            env!("CARGO_PKG_VERSION"),
            " Safari/537.36"
        )
    };
}
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const USER_AGENT: &str = user_agent!("X11; Linux x86_64");
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const USER_AGENT: &str = user_agent!("X11; Linux aarch64");
#[cfg(all(target_os = "linux", not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub const USER_AGENT: &str = user_agent!("X11; Linux");
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const USER_AGENT: &str = user_agent!("Macintosh; ARM Mac OS X");
#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
pub const USER_AGENT: &str = user_agent!("Macintosh; Intel Mac OS X");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Navigate,
    NoCors,
    Cors,
    SameOrigin,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Creds {
    Omit,
    SameOrigin,
    Include,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirect {
    Follow,
    Manual,
    Error,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RespKind {
    Basic,
    Cors,
    Opaque,
    OpaqueRedirect,
}

pub struct Request {
    pub method: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub mode: Mode,
    pub creds: Creds,
    pub redirect: Redirect,
    pub origin: Option<String>,
    pub top_site: Option<Url>,
    pub referrer: Option<Url>,
    pub dest: &'static str,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct Head {
    pub status: u16,
    pub status_text: String,
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub kind: RespKind,
    pub redirected: bool,
}

#[derive(Debug)]
pub enum Chunk {
    Head(Head),
    Data(Vec<u8>),
    End,
    Error(String),
}

type Sink = Box<dyn FnMut(Chunk) -> bool + Send>;

#[derive(Clone)]
pub struct Client(Arc<ClientState>);

#[derive(Clone, Copy, Debug, Default)]
pub struct CacheStats {
    pub http_entries: usize,
    pub http_bytes: usize,
    pub preflight_entries: usize,
    pub idle_connections: usize,
    pub connections_opened: usize,
    pub connections_reused: usize,
    pub preconnected: usize,
    pub tls_handshakes: usize,
    pub tls_resumed: usize,
    pub request_workers: usize,
}

struct Network {
    connections: Arc<Connections>,
    agent: ureq::Agent,
}

struct ClientState {
    jar: Arc<Mutex<cookies::Jar>>,
    cors: Mutex<cors::Cache>,
    cache: Mutex<HttpCache>,
    network: OnceLock<Network>,
}

impl ClientState {
    fn network(&self) -> &Network {
        self.network.get_or_init(|| {
            let connections = Arc::new(Connections::default());
            let agent = connections.agent();
            Network { connections, agent }
        })
    }
}

impl Client {
    pub fn new(jar: Arc<Mutex<cookies::Jar>>) -> Self {
        Self(Arc::new(ClientState { jar, cors: Mutex::default(), cache: Mutex::default(), network: OnceLock::new() }))
    }

    pub fn start(&self, req: Request, sink: Box<dyn FnMut(Chunk) -> bool + Send>) -> Abort {
        self.enqueue(req, sink, false)
    }

    pub fn start_speculative(&self, req: Request, sink: Box<dyn FnMut(Chunk) -> bool + Send>) -> Abort {
        self.enqueue(req, sink, true)
    }

    fn enqueue(&self, req: Request, sink: Sink, speculative: bool) -> Abort {
        let control = Arc::new(JobControl { speculative: AtomicBool::new(speculative), stop: Stop::default() });
        Pool::global().submit(Job {
            client: self.clone(),
            state: Transfer::new(req),
            control: control.clone(),
            op: JobOp::Request(sink),
        });
        Abort(control)
    }

    pub fn fetch(&self, req: Request) -> Result<(Head, Vec<u8>), String> {
        let mut state = Transfer::new(req);
        let stop = Stop::default();
        let mut output = Collected::default();
        loop {
            let host = state.ready(&stop)?;
            let mut slot = Pool::global().reserve(host, state.started, state.req.timeout)?;
            let hop = state.hop(&self.0, &stop, &mut slot, &mut output);
            stop.finish();
            if !matches!(hop?, Hop::Redirect) {
                return Ok((output.head.ok_or("response missing headers")?, output.body));
            }
        }
    }

    pub fn preconnect(&self, url: Url) {
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return;
        }
        self.enqueue_preconnect(url);
    }

    fn enqueue_preconnect(&self, url: Url) {
        let generation = self.0.network().connections.generation();
        let state = Transfer::new(Request {
            method: "GET".into(),
            url,
            headers: Vec::new(),
            body: None,
            mode: Mode::NoCors,
            creds: Creds::Include,
            redirect: Redirect::Error,
            origin: None,
            top_site: None,
            referrer: None,
            dest: "empty",
            timeout: NAVIGATION_DIAL,
        });
        Pool::global().submit(Job {
            client: self.clone(),
            state,
            control: Arc::default(),
            op: JobOp::Preconnect(generation),
        });
    }

    pub fn trim(&self) {
        *lock(&self.0.cache) = HttpCache::default();
        *lock(&self.0.cors) = cors::Cache::default();
        if let Some(network) = self.0.network.get() {
            network.connections.trim();
        }
    }

    pub fn cache_stats(&self) -> CacheStats {
        let (http_entries, http_bytes) = {
            let cache = lock(&self.0.cache);
            (cache.list.len(), cache.size)
        };
        let (idle_connections, connections_opened, connections_reused, preconnected, tls_handshakes, tls_resumed) =
            self.0.network.get().map_or((0, 0, 0, 0, 0, 0), |net| net.connections.stats());
        CacheStats {
            http_entries,
            http_bytes,
            idle_connections,
            connections_opened,
            connections_reused,
            preconnected,
            tls_handshakes,
            tls_resumed,
            preflight_entries: lock(&self.0.cors).len(),
            request_workers: lock(&Pool::global().state).workers,
        }
    }

    pub fn jar(&self) -> &Arc<Mutex<cookies::Jar>> {
        &self.0.jar
    }
}

pub struct Abort(Arc<JobControl>);

impl Abort {
    pub fn abort(&self) {
        self.0.stop.abort();
        Pool::global().ready.notify_all();
    }

    pub fn promote(&self) {
        if !self.0.speculative() {
            return;
        }
        let pool = Pool::global();
        let mut state = lock(&pool.state);
        self.0.promote();
        let _ = pool.maybe_start(&mut state);
        pool.ready.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// aws-lc is the non-deprecated provider but it doubles the binary; ring is already linked for WebCrypto.
#[allow(deprecated)]
fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
        LazyLock::new(|| Arc::new(rustls::crypto::ring::default_provider()));
    PROVIDER.clone()
}

fn tls_roots() -> Arc<rustls::RootCertStore> {
    static ROOTS: LazyLock<Arc<rustls::RootCertStore>> =
        LazyLock::new(|| Arc::new(webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect()));
    ROOTS.clone()
}

#[derive(Default)]
struct JobControl {
    stop: Stop,
    speculative: AtomicBool,
}

impl JobControl {
    fn speculative(&self) -> bool {
        self.speculative.load(Ordering::Relaxed)
    }
    fn promote(&self) {
        self.speculative.store(false, Ordering::Relaxed);
    }
}

struct Job {
    client: Client,
    state: Transfer,
    control: Arc<JobControl>,
    op: JobOp,
}

enum JobOp {
    Request(Sink),
    Preconnect(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Demand,
    Speculative,
    Preconnect,
}

impl Job {
    fn priority(&self) -> Priority {
        match self.op {
            JobOp::Preconnect(_) => Priority::Preconnect,
            JobOp::Request(_) if self.control.speculative() => Priority::Speculative,
            JobOp::Request(_) => Priority::Demand,
        }
    }

    fn fail(&mut self, error: String) {
        if let JobOp::Request(sink) = &mut self.op {
            sink(Chunk::Error(error));
        }
    }
}

struct Pool {
    state: Mutex<PoolState>,
    ready: Condvar,
}

#[derive(Default)]
struct PoolState {
    queue: VecDeque<Job>,
    hosts: Vec<HostUse>,
    active: usize,
    streams: usize,
    workers: usize,
    busy: usize,
    background: bool,
}

struct HostUse {
    name: Arc<str>,
    active: usize,
    streams: usize,
}

struct Slot {
    pool: &'static Pool,
    host: Option<Arc<str>>,
    async_worker: bool,
    stream: bool,
    background: bool,
}

impl PoolState {
    fn host(&self, name: &str) -> Option<usize> {
        self.hosts.iter().position(|host| host.name.as_ref() == name)
    }

    fn eligible(&self, host: &str, background: bool) -> bool {
        let spare = usize::from(background);
        self.active < MAX_ACTIVE - spare && self.host(host).is_none_or(|i| self.hosts[i].active < MAX_PER_HOST - spare)
    }

    fn ready_index(&self) -> Option<usize> {
        let mut candidate: Option<(Priority, usize)> = None;
        for (i, job) in self.queue.iter().enumerate() {
            if job.control.stop.aborted() || job.state.invalid.is_some() || job.state.remaining().is_zero() {
                return Some(i);
            }
            let priority = job.priority();
            let background = priority != Priority::Demand;
            if (background && self.background)
                || !job
                    .state
                    .req
                    .url
                    .host_str()
                    .is_some_and(|host| self.eligible(host.trim_end_matches('.'), background))
            {
                continue;
            }
            if !background {
                return Some(i);
            }
            if candidate.is_none_or(|(best, _)| priority < best) {
                candidate = Some((priority, i));
            }
        }
        candidate.map(|(_, i)| i)
    }

    fn take_host(&mut self, name: &str) -> Arc<str> {
        self.active += 1;
        if let Some(i) = self.host(name) {
            let host = &mut self.hosts[i];
            host.active += 1;
            return host.name.clone();
        }
        let name: Arc<str> = name.into();
        self.hosts.push(HostUse { name: name.clone(), active: 1, streams: 0 });
        name
    }
}

impl Pool {
    fn global() -> &'static Pool {
        static POOL: LazyLock<Pool> = LazyLock::new(|| Pool { state: Mutex::default(), ready: Condvar::new() });
        &POOL
    }

    fn submit(&'static self, mut job: Job) {
        let mut state = lock(&self.state);
        let priority = job.priority();
        let limit = if priority == Priority::Demand { MAX_QUEUED } else { MAX_QUEUED / 2 };
        if state.queue.len() >= limit {
            drop(state);
            job.fail("request queue is full".into());
            return;
        }
        if priority == Priority::Preconnect {
            let hints = state.queue.iter().filter(|queued| queued.priority() == Priority::Preconnect);
            if hints.clone().count() >= MAX_HINTS
                || hints.clone().any(|queued| {
                    Arc::ptr_eq(&job.client.0, &queued.client.0)
                        && job.state.req.url.origin() == queued.state.req.url.origin()
                })
            {
                return;
            }
        }
        state.queue.push_back(job);
        if let Err(error) = self.maybe_start(&mut state)
            && state.workers == 0
        {
            let jobs = std::mem::take(&mut state.queue);
            drop(state);
            for mut job in jobs {
                job.fail(error.to_string());
            }
            return;
        }
        self.ready.notify_all();
    }

    fn maybe_start(&'static self, state: &mut PoolState) -> io::Result<()> {
        if state.workers < MAX_ACTIVE && state.workers == state.busy && state.ready_index().is_some() {
            thread::Builder::new().name("mote-http".into()).stack_size(256 * 1024).spawn(move || self.work())?;
            state.workers += 1;
        }
        Ok(())
    }

    fn work(&'static self) {
        while let Some((mut job, mut slot)) = self.next() {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &mut job.op {
                JobOp::Preconnect(generation) => {
                    if job.state.ready(&job.control.stop).is_ok() {
                        job.client.0.network().connections.preconnect(
                            &job.state.req.url,
                            &job.control.stop,
                            job.state.remaining(),
                            *generation,
                        );
                    }
                    false
                }
                JobOp::Request(sink) => {
                    let stop = &job.control.stop;
                    let status = job
                        .state
                        .ready(stop)
                        .map(|_| ())
                        .and_then(|()| job.state.hop(&job.client.0, stop, &mut slot, &mut Streaming(sink)));
                    stop.finish();
                    match status {
                        Ok(Hop::Redirect) => true,
                        Ok(Hop::Done) => {
                            sink(Chunk::End);
                            false
                        }
                        Ok(Hop::Stopped) => false,
                        Err(error) => {
                            sink(Chunk::Error(error));
                            false
                        }
                    }
                }
            }));
            drop(slot);
            if matches!(result, Ok(true)) {
                self.submit(job);
            }
        }
    }

    fn next(&'static self) -> Option<(Job, Slot)> {
        let start = Instant::now();
        let mut state = lock(&self.state);
        loop {
            if let Some(i) = state.ready_index() {
                let job = state.queue.remove(i)?;
                let host = job.state.ready(&job.control.stop).ok().map(|host| state.take_host(host));
                state.busy += 1;
                let background = host.is_some() && job.priority() != Priority::Demand;
                if background {
                    state.background = true;
                }
                let _ = self.maybe_start(&mut state);
                return Some((job, Slot { pool: self, host, async_worker: true, stream: false, background }));
            }
            let wait = IDLE.saturating_sub(start.elapsed());
            if wait.is_zero() {
                state.workers -= 1;
                return None;
            }
            let wait = state.queue.iter().map(|job| job.state.remaining()).min().map_or(wait, |left| left.min(wait));
            (state, _) = self.ready.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn reserve(&'static self, host: &str, started: Instant, timeout: Duration) -> Result<Slot, String> {
        let mut state = lock(&self.state);
        loop {
            let wait = timeout.saturating_sub(started.elapsed());
            if wait.is_zero() {
                return Err(TIMEOUT.into());
            }
            if state.eligible(host, false) {
                return Ok(Slot {
                    pool: self,
                    host: Some(state.take_host(host)),
                    async_worker: false,
                    stream: false,
                    background: false,
                });
            }
            (state, _) = self.ready.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Slot {
    fn mark_stream(&mut self) -> Result<(), String> {
        let mut state = lock(&self.pool.state);
        let i = self.host.as_deref().and_then(|host| state.host(host)).ok_or(ABORTED)?;
        // Keep one slot free for finite requests even when event streams never end.
        if state.streams >= MAX_ACTIVE - 1 || state.hosts[i].streams >= MAX_PER_HOST - 1 {
            return Err("too many concurrent event streams".into());
        }
        self.stream = true;
        state.streams += 1;
        state.hosts[i].streams += 1;
        Ok(())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = lock(&self.pool.state);
        if let Some(i) = self.host.as_deref().and_then(|name| state.host(name)) {
            state.active -= 1;
            state.hosts[i].active -= 1;
            if self.stream {
                state.streams -= 1;
                state.hosts[i].streams -= 1;
            }
            if state.hosts[i].active == 0 {
                state.hosts.swap_remove(i);
            }
        }
        if self.async_worker {
            state.busy -= 1;
        }
        if self.background {
            state.background = false;
        }
        let _ = self.pool.maybe_start(&mut state);
        self.pool.ready.notify_all();
    }
}

struct UploadBudget {
    bytes: AtomicUsize,
    limit: usize,
}

impl UploadBudget {
    const fn new(limit: usize) -> Self {
        Self { bytes: AtomicUsize::new(0), limit }
    }

    fn reserve(&'static self, bytes: usize) -> Result<Option<UploadLease>, String> {
        if bytes == 0 {
            return Ok(None);
        }
        self.bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= self.limit)
            })
            .map_err(|_| String::from("network request body memory limit exceeded"))?;
        Ok(Some(UploadLease { budget: self, bytes }))
    }
}

struct UploadLease {
    budget: &'static UploadBudget,
    bytes: usize,
}

impl Drop for UploadLease {
    fn drop(&mut self) {
        self.budget.bytes.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

struct Transfer {
    req: Request,
    upload: Option<UploadLease>,
    started: Instant,
    source: Option<Url>,
    secure_source: bool,
    partition: Option<String>,
    invalid: Option<String>,
    redirects: u8,
    opaque_origin: bool,
    cross_site_redirect: bool,
    cross_origin_redirect: bool,
}

enum Hop {
    Done,
    Redirect,
    Stopped,
}

trait Output {
    fn head(&mut self, head: Head) -> bool;
    fn data(&mut self, data: &[u8]) -> bool;
}

#[derive(Default)]
struct Collected {
    head: Option<Head>,
    body: Vec<u8>,
}

impl Output for Collected {
    fn head(&mut self, head: Head) -> bool {
        self.head = Some(head);
        true
    }
    fn data(&mut self, data: &[u8]) -> bool {
        self.body.extend_from_slice(data);
        true
    }
}

struct Streaming<'a>(&'a mut Sink);

impl Output for Streaming<'_> {
    fn head(&mut self, head: Head) -> bool {
        (self.0)(Chunk::Head(head))
    }
    fn data(&mut self, data: &[u8]) -> bool {
        (self.0)(Chunk::Data(data.to_vec()))
    }
}

impl Transfer {
    fn new(req: Request) -> Self {
        static UPLOADS: UploadBudget = UploadBudget::new(MAX_REQUEST_BODY_BYTES);
        Self::with_upload_budget(req, &UPLOADS)
    }

    fn with_upload_budget(mut req: Request, budget: &'static UploadBudget) -> Self {
        let started = Instant::now();
        let source = req.origin.as_deref().and_then(|origin| Url::parse(origin).ok());
        let secure_source =
            source.as_ref().or(req.referrer.as_ref()).or(req.top_site.as_ref()).is_some_and(|u| u.scheme() == "https");
        let partition = req.top_site.as_ref().map(|u| u.origin().ascii_serialization());
        let admitted = (|| {
            if !cors::token(&req.method) || cors::forbidden_method(&req.method) {
                return Err("forbidden or invalid HTTP method".into());
            }
            for normalized in ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"] {
                if req.method != normalized && req.method.eq_ignore_ascii_case(normalized) {
                    req.method = normalized.into();
                    break;
                }
            }
            if req.mode == Mode::NoCors && !cors::simple_method(&req.method) {
                return Err("method is not allowed in no-cors mode".into());
            }
            if !matches!(req.mode, Mode::Navigate)
                && matches!(req.method.as_str(), "GET" | "HEAD")
                && req.body.is_some()
            {
                return Err("GET and HEAD requests cannot have a body".into());
            }
            sanitize(&mut req.headers, req.mode)?;
            prepare_url(&mut req.url, secure_source, req.mode == Mode::Navigate && req.dest == "document")?;
            budget.reserve(req.body.as_ref().map_or(0, Vec::capacity))
        })();
        let (upload, invalid) = match admitted {
            Ok(upload) => (upload, None),
            Err(error) => {
                req.body = None;
                (None, Some(error))
            }
        };
        Self {
            req,
            upload,
            started,
            source,
            secure_source,
            partition,
            invalid,
            redirects: 0,
            opaque_origin: false,
            cross_site_redirect: false,
            cross_origin_redirect: false,
        }
    }

    fn remaining(&self) -> Duration {
        self.req.timeout.saturating_sub(self.started.elapsed())
    }

    fn ready(&self, stop: &Stop) -> Result<&str, String> {
        stop.check()?;
        if let Some(error) = &self.invalid {
            return Err(error.clone());
        }
        if self.remaining().is_zero() {
            return Err(TIMEOUT.into());
        }
        self.req.url.host_str().map(|host| host.trim_end_matches('.')).ok_or_else(|| "HTTP URL missing host".into())
    }

    fn origin(&self) -> Option<&str> {
        if self.opaque_origin { Some("null") } else { self.req.origin.as_deref() }
    }

    fn cross_origin(&self) -> bool {
        !cors::matches_origin(self.origin(), &self.req.url)
    }

    fn cookie_same_site(&self) -> bool {
        !self.cross_site_redirect
            && (self.origin().is_none() || (!self.opaque_origin && self.source.is_some()))
            && cookies::same_site_urls(&self.req.url, self.source.as_ref(), self.req.top_site.as_ref())
    }

    fn sec_site(&self) -> &'static str {
        if self.req.origin.is_none() {
            return "none";
        }
        if self.cross_site_redirect || self.opaque_origin {
            return "cross-site";
        }
        if !self.cross_origin() && !self.cross_origin_redirect {
            return "same-origin";
        }
        if self.source.as_ref().is_some_and(|source| cookies::same_site(source, &self.req.url)) {
            "same-site"
        } else {
            "cross-site"
        }
    }

    fn cookie_credentials(&self) -> bool {
        match self.req.creds {
            Creds::Omit => false,
            Creds::Include => true,
            Creds::SameOrigin => !self.cross_origin() || (self.req.mode == Mode::Navigate && self.req.origin.is_none()),
        }
    }

    fn top_navigation(&self) -> bool {
        self.req.mode == Mode::Navigate && self.req.dest == "document"
    }

    fn headers(&self, preflight: bool) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if !preflight {
            for (name, value) in &self.req.headers {
                if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
                    headers.insert(name, value);
                }
            }
        }
        if !headers.contains_key("accept") {
            let accept = if preflight {
                "*/*"
            } else {
                match self.req.dest {
                    "document" | "iframe" => "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                    "style" => "text/css,*/*;q=0.1",
                    _ => "*/*",
                }
            };
            headers.insert("accept", HeaderValue::from_static(accept));
        }
        if !headers.contains_key("accept-language") {
            headers.insert("accept-language", accept_language().clone());
        }
        headers.insert("sec-fetch-site", HeaderValue::from_static(self.sec_site()));
        headers.insert(
            "sec-fetch-mode",
            HeaderValue::from_static(if preflight {
                "cors"
            } else {
                match self.req.mode {
                    Mode::Navigate => "navigate",
                    Mode::NoCors => "no-cors",
                    Mode::Cors => "cors",
                    Mode::SameOrigin => "same-origin",
                }
            }),
        );
        let dest = if preflight {
            "empty"
        } else {
            match self.req.dest {
                "document" | "iframe" | "script" | "style" => self.req.dest,
                _ => "empty",
            }
        };
        headers.insert("sec-fetch-dest", HeaderValue::from_static(dest));
        if !preflight && self.top_navigation() && self.req.origin.is_none() {
            headers.insert("sec-fetch-user", HeaderValue::from_static("?1"));
        }
        if let Some(referer) = self.req.referrer.as_ref().and_then(|u| referrer(u, &self.req.url))
            && let Ok(value) = HeaderValue::from_str(&referer)
        {
            headers.insert("referer", value);
        }
        if preflight
            || (self.req.mode == Mode::Cors && self.cross_origin())
            || !matches!(self.req.method.as_str(), "GET" | "HEAD")
        {
            let origin = cors::origin_value(self.origin());
            let origin =
                if self.req.mode != Mode::Cors && origin.starts_with("https://") && self.req.url.scheme() == "http" {
                    "null"
                } else {
                    origin
                };
            if let Ok(value) = HeaderValue::from_str(origin) {
                headers.insert("origin", value);
            }
        }
        headers
    }

    fn preflight(&self, client: &ClientState, stop: &Stop) -> Result<(), String> {
        let names = cors::unsafe_names(&self.req.headers);
        if cors::simple_method(&self.req.method) && names.is_empty() {
            return Ok(());
        }
        let request = cors::Preflight {
            origin: cors::origin_value(self.origin()),
            url: &self.req.url,
            partition: self.partition.as_deref(),
            creds: self.req.creds,
            method: &self.req.method,
            names: &names,
        };
        if lock(&client.cors).allows(request) {
            return Ok(());
        }
        let response = self.send(client, stop, "OPTIONS", None, false, || {
            let mut headers = self.headers(true);
            headers.insert(
                "access-control-request-method",
                HeaderValue::from_str(&self.req.method).map_err(|e| e.to_string())?,
            );
            if !names.is_empty() {
                headers.insert(
                    "access-control-request-headers",
                    HeaderValue::from_str(&names.join(",")).map_err(|e| e.to_string())?,
                );
            }
            Ok(headers)
        })?;
        if !response.status().is_success() {
            return Err(format!("CORS preflight failed: HTTP {}", response.status()));
        }
        lock(&client.cors).validate_and_cache(response.headers(), request)
    }

    fn send(
        &self,
        client: &ClientState,
        stop: &Stop,
        method: &str,
        body: Option<&[u8]>,
        credentials: bool,
        headers: impl Fn() -> Result<HeaderMap, String>,
    ) -> Result<Response<ureq::Body>, String> {
        let agent = &client.network().agent;
        let host = self.req.url.host_str().unwrap_or("");
        let uri = self.req.url.as_str().split_once('#').map_or(self.req.url.as_str(), |(wire, _)| wire);
        let limit = if self.req.mode == Mode::Navigate { NAVIGATION_DIAL } else { Duration::from_secs(15) };
        for fresh in [false, true] {
            let remaining = self.remaining();
            if remaining.is_zero() {
                return Err(TIMEOUT.into());
            }
            let dial = remaining.min(limit);
            let attempt = stop.begin(fresh, credentials, dial)?;
            let mut request = ureq::http::Request::builder()
                .method(Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?)
                .uri(uri);
            *request.headers_mut().ok_or("invalid HTTP URL")? = headers()?;
            let direct = loopback(&self.req.url);
            let result = if let Some(body) = body {
                let request = request.body(body).map_err(|e| e.to_string())?;
                attempt.run(|| exchange(agent, request, remaining, dial, direct))
            } else {
                let request = request.body(()).map_err(|e| e.to_string())?;
                attempt.run(|| exchange(agent, request, remaining, dial, direct))
            };
            stop.check()?;
            match result {
                Ok(response) => {
                    attempt.response_headers(response.headers());
                    return Ok(response);
                }
                Err(e) if !fresh && attempt.can_retry(&e, method) => {}
                Err(e) => return Err(transport::format_error(e, host)),
            }
        }
        unreachable!("fresh exchange always returns a result")
    }

    fn hop(
        &mut self,
        client: &ClientState,
        stop: &Stop,
        slot: &mut Slot,
        out: &mut impl Output,
    ) -> Result<Hop, String> {
        stop.check()?;
        let kind = cors::kind(self.req.mode, self.cross_origin())?;
        let send_cookies = self.cookie_credentials();
        let same_site = self.cookie_same_site();
        let cookie = if send_cookies {
            lock(&client.jar).header_for_context(
                &self.req.url,
                same_site,
                self.top_navigation() && safe_method(&self.req.method),
            )
        } else {
            None
        };
        let cache_key = if self.req.method == "GET"
            && matches!(self.req.dest, "script" | "style")
            && self.req.headers.is_empty()
            && self.req.body.is_none()
            && cookie.is_none()
        {
            let mut url = self.req.url.clone();
            url.set_fragment(None);
            Some(CacheKey {
                url,
                origin: self.origin().map(str::to_owned),
                partition: self.partition.clone(),
                creds: self.req.creds,
                kind,
                dest: self.req.dest,
            })
        } else {
            None
        };
        let cached = cache_key.as_ref().and_then(|key| lock(&client.cache).get(key));
        if let Some((mut head, body)) = cached {
            head.redirected = self.redirects != 0;
            head.url.set_fragment(self.req.url.fragment());
            if !out.head(head) {
                return Ok(Hop::Stopped);
            }
            for bytes in body.chunks(CHUNK_SIZE) {
                stop.check()?;
                if !out.data(bytes) {
                    return Ok(Hop::Stopped);
                }
            }
            stop.check()?;
            return Ok(Hop::Done);
        }

        if kind == RespKind::Cors {
            self.preflight(client, stop)?;
        }
        let mut response = self.send(client, stop, &self.req.method, self.req.body.as_deref(), send_cookies, || {
            let mut headers = self.headers(false);
            if let Some(cookie) = &cookie {
                headers.insert("cookie", HeaderValue::from_str(cookie).map_err(|e| e.to_string())?);
            }
            Ok(headers)
        })?;
        let status = response.status();
        if send_cookies {
            let mut jar = lock(&client.jar);
            for value in response.headers().get_all("set-cookie").iter() {
                if let Ok(value) = std::str::from_utf8(value.as_bytes()) {
                    jar.set(&self.req.url, value, true, same_site || self.top_navigation());
                }
            }
        }
        if kind == RespKind::Cors {
            cors::check(response.headers(), self.origin(), self.req.creds)?;
        }
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            match self.req.redirect {
                Redirect::Error => return Err("redirect not allowed".into()),
                Redirect::Manual => {
                    let head = self.opaque_head(RespKind::OpaqueRedirect);
                    return Ok(if out.head(head) { Hop::Done } else { Hop::Stopped });
                }
                Redirect::Follow => {
                    if let Some(location) = response.headers().get("location") {
                        let location =
                            std::str::from_utf8(location.as_bytes()).map_err(|_| "invalid redirect Location")?;
                        self.redirect(status.as_u16(), location)?;
                        return Ok(Hop::Redirect);
                    }
                }
            }
        }
        if response.body().content_length().is_some_and(|len| len > MAX_BODY) {
            return Err(body_limit());
        }
        if response.body().mime_type().is_some_and(|t| t.eq_ignore_ascii_case("text/event-stream")) {
            slot.mark_stream()?;
        }
        if kind == RespKind::Opaque && self.req.dest == "empty" {
            let head = self.opaque_head(kind);
            return Ok(if out.head(head) { Hop::Done } else { Hop::Stopped });
        }
        let headers = response.headers();
        let head = Head {
            status: status.as_u16(),
            status_text: status.canonical_reason().unwrap_or("").into(),
            url: self.req.url.clone(),
            kind,
            redirected: self.redirects != 0,
            headers: cors::filter(
                headers,
                if kind == RespKind::Opaque { RespKind::Basic } else { kind },
                self.req.creds,
                self.req.dest == "script",
            ),
        };
        let cache = cache_key
            .filter(|_| {
                status.as_u16() == 200 && response.body().content_length().is_none_or(|n| n <= MAX_CACHE as u64)
            })
            .and_then(|key| freshness(headers).map(|age| (key, Instant::now() + age, head.clone())));
        if !out.head(head) {
            return Ok(Hop::Stopped);
        }

        let mut capture = cache.as_ref().map(|_| Vec::new());
        let hint = response.body().content_length();
        if hint != Some(0) && self.req.method != "HEAD" && !matches!(status.as_u16(), 204 | 205 | 304) {
            let mut reader = response.body_mut().with_config().limit(MAX_BODY).reader();
            let mut buf = vec![0; hint.map_or(CHUNK_SIZE, |len| CHUNK_SIZE.min(len as usize))];
            loop {
                stop.check()?;
                let n = reader.read(&mut buf);
                stop.check()?;
                let n = n.map_err(|e| {
                    if matches!(
                        e.get_ref().and_then(|e| e.downcast_ref::<ureq::Error>()),
                        Some(ureq::Error::BodyExceedsLimit(_))
                    ) {
                        body_limit()
                    } else {
                        e.to_string()
                    }
                })?;
                if n == 0 {
                    break;
                }
                let bytes = &buf[..n];
                if !out.data(bytes) {
                    return Ok(Hop::Stopped);
                }
                if let Some(saved) = &mut capture {
                    if saved.len() + n <= MAX_CACHE {
                        saved.extend_from_slice(bytes);
                    } else {
                        capture = None;
                    }
                }
            }
        }
        if let (Some((key, expires, head)), Some(body)) = (cache, capture) {
            lock(&client.cache).insert(key, expires, head, body);
        }
        Ok(Hop::Done)
    }

    fn opaque_head(&self, kind: RespKind) -> Head {
        Head {
            status: 0,
            status_text: String::new(),
            url: self.req.url.clone(),
            headers: Vec::new(),
            kind,
            redirected: self.redirects != 0,
        }
    }

    fn redirect(&mut self, status: u16, location: &str) -> Result<(), String> {
        if self.redirects >= 20 {
            return Err("too many redirects".into());
        }
        let mut next = self.req.url.join(location).map_err(|e| format!("invalid redirect URL: {e}"))?;
        if next.fragment().is_none() {
            next.set_fragment(self.req.url.fragment());
        }
        prepare_url(&mut next, self.secure_source, self.top_navigation())?;
        if self.req.url.origin() != next.origin() {
            if self.cross_origin() {
                self.opaque_origin = true;
            }
            self.req.headers.retain(|(name, _)| name != "authorization");
            self.cross_origin_redirect = true;
        }
        if !cookies::same_site(&self.req.url, &next) {
            self.cross_site_redirect = true;
        }
        if ((status == 301 || status == 302) && self.req.method == "POST")
            || (status == 303 && !matches!(self.req.method.as_str(), "GET" | "HEAD"))
        {
            self.req.method = "GET".into();
            self.req.body = None;
            self.upload = None;
            self.req.headers.retain(|(name, _)| {
                !matches!(name.as_str(), "content-encoding" | "content-language" | "content-location" | "content-type")
            });
        }
        self.req.url = next;
        self.redirects += 1;
        Ok(())
    }
}

fn exchange<B: ureq::AsSendBody>(
    agent: &ureq::Agent,
    request: ureq::http::Request<B>,
    budget: Duration,
    dial: Duration,
    direct: bool,
) -> Result<Response<ureq::Body>, ureq::Error> {
    let mut config = agent
        .configure_request(request)
        .timeout_global(Some(budget))
        .timeout_resolve(Some(dial))
        .timeout_connect(Some(dial));
    if direct {
        config = config.proxy(None);
    }
    agent.run(config.build())
}

fn body_limit() -> String {
    "response body exceeds 64 MiB".into()
}

fn safe_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS")
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback()),
        Some(Host::Domain(host)) => loopback_name(host),
        None => false,
    }
}

fn loopback_name(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host == "localhost" || host.ends_with(".localhost")
}

fn loopback_addresses(port: u16) -> [SocketAddr; 2] {
    [(Ipv4Addr::LOCALHOST, port).into(), (Ipv6Addr::LOCALHOST, port).into()]
}

fn prepare_url(url: &mut Url, secure_source: bool, top_navigation: bool) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err("only HTTP and HTTPS URLs can be requested through the network client".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("credentials in an HTTP URL are not allowed".into());
    }
    if secure_source && !top_navigation && url.scheme() == "http" && !loopback(url) {
        url.set_scheme("https").map_err(|_| "insecure subresource blocked")?;
    }
    Ok(())
}

fn sanitize(headers: &mut Vec<(String, String)>, mode: Mode) -> Result<(), String> {
    let mut clean: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for (mut name, value) in headers.drain(..) {
        name.make_ascii_lowercase();
        if cors::forbidden_header(&name, &value) {
            continue;
        }
        HeaderName::from_bytes(name.as_bytes()).map_err(|e| e.to_string())?;
        let value = value.trim_matches([' ', '\t']);
        HeaderValue::from_str(value).map_err(|e| e.to_string())?;
        if let Some((_, previous)) = clean.iter_mut().find(|(k, _)| *k == name) {
            previous.push_str(", ");
            previous.push_str(value);
        } else {
            clean.push((name, value.to_owned()));
        }
    }
    if mode == Mode::NoCors {
        clean.retain(|(k, v)| k != "range" && cors::simple_header(k, v));
    }
    *headers = clean;
    Ok(())
}

fn referrer(source: &Url, target: &Url) -> Option<String> {
    if !matches!(source.scheme(), "http" | "https") || (source.scheme() == "https" && target.scheme() == "http") {
        return None;
    }
    if source.origin() != target.origin() || source.as_str().len() > 4096 {
        return Some(format!("{}/", source.origin().ascii_serialization()));
    }
    let mut source = source.clone();
    let _ = source.set_username("");
    let _ = source.set_password(None);
    source.set_fragment(None);
    Some(source.into())
}

fn accept_language() -> &'static HeaderValue {
    static LANGUAGE: LazyLock<HeaderValue> = LazyLock::new(|| {
        let lang = std::env::var("LANG").ok();
        let locale = lang.as_deref().and_then(|v| v.split(['.', '@']).next()).unwrap_or("");
        let base = locale.split(['_', '-']).next().unwrap_or("");
        if !(2..=8).contains(&base.len())
            || locale.eq_ignore_ascii_case("POSIX")
            || !base.bytes().all(|c| c.is_ascii_alphabetic())
            || locale
                .split(['_', '-'])
                .any(|part| part.is_empty() || part.len() > 8 || !part.bytes().all(|c| c.is_ascii_alphanumeric()))
        {
            return HeaderValue::from_static("en");
        }
        let tag = if base.len() == locale.len() {
            locale.to_owned()
        } else {
            format!("{},{base};q=0.9", locale.replace('_', "-"))
        };
        HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("en"))
    });
    &LANGUAGE
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    url: Url,
    origin: Option<String>,
    partition: Option<String>,
    creds: Creds,
    kind: RespKind,
    dest: &'static str,
}

struct Cached {
    key: CacheKey,
    expires: Instant,
    head: Head,
    body: Arc<Vec<u8>>,
    size: usize,
}

#[derive(Default)]
struct HttpCache {
    list: VecDeque<Cached>,
    size: usize,
}

impl HttpCache {
    fn get(&mut self, key: &CacheKey) -> Option<(Head, Arc<Vec<u8>>)> {
        let i = self.list.iter().position(|entry| entry.key == *key)?;
        let entry = self.list.remove(i)?;
        if entry.expires <= Instant::now() {
            self.size -= entry.size;
            return None;
        }
        let result = (entry.head.clone(), entry.body.clone());
        self.list.push_back(entry);
        Some(result)
    }

    fn insert(&mut self, key: CacheKey, expires: Instant, head: Head, body: Vec<u8>) {
        let size = body.capacity()
            + key.url.as_str().len()
            + head.url.as_str().len()
            + head.status_text.len()
            + key.origin.as_ref().map_or(0, String::len)
            + key.partition.as_ref().map_or(0, String::len)
            + head.headers.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
        if size > MAX_CACHE {
            return;
        }
        if let Some(i) = self.list.iter().position(|entry| entry.key == key)
            && let Some(entry) = self.list.remove(i)
        {
            self.size -= entry.size;
        }
        while self.size + size > MAX_CACHE || self.list.len() >= 128 {
            if let Some(entry) = self.list.pop_front() {
                self.size -= entry.size;
            } else {
                break;
            }
        }
        self.size += size;
        self.list.push_back(Cached { key, expires, head, body: Arc::new(body), size });
    }
}

fn freshness(headers: &HeaderMap) -> Option<Duration> {
    if headers.contains_key("set-cookie") || headers.contains_key("set-cookie2") {
        return None;
    }
    for vary in headers.get_all("vary").iter() {
        if !vary.to_str().ok()?.split(',').all(|key| key.trim().eq_ignore_ascii_case("accept-encoding")) {
            return None;
        }
    }
    let mut max_age = None;
    for value in headers.get_all("cache-control").iter() {
        for directive in value.to_str().ok()?.split(',') {
            let (key, val) = directive.split_once('=').unwrap_or((directive, ""));
            let key = key.trim();
            if key.eq_ignore_ascii_case("no-store") || key.eq_ignore_ascii_case("no-cache") {
                return None;
            }
            if key.eq_ignore_ascii_case("max-age") {
                if max_age.is_some() {
                    return None;
                }
                max_age = Some(val.trim().trim_matches('"').parse::<u64>().ok()?);
            }
        }
    }
    let max_age = max_age?;
    let mut age = match headers.get("age") {
        Some(age) => age.to_str().ok()?.trim().parse::<u64>().ok()?,
        None => 0,
    };
    if let Some(date) = headers.get("date").and_then(|v| v.to_str().ok()).and_then(cookies::cookie_date) {
        age = age.max(cookies::now().saturating_sub(date).max(0) as u64);
    }
    let seconds = max_age.saturating_sub(age).min(365 * 24 * 60 * 60);
    (seconds != 0).then(|| Duration::from_secs(seconds))
}

pub fn decode_text(body: &[u8], content_type: Option<&str>, sniff_html_meta: bool) -> String {
    if let Some((encoding, offset)) = text_encoding(body, content_type, sniff_html_meta) {
        encoding.decode_without_bom_handling(&body[offset..]).0.into_owned()
    } else if let Ok(text) = std::str::from_utf8(body) {
        text.to_owned()
    } else {
        WINDOWS_1252.decode_without_bom_handling(body).0.into_owned()
    }
}

pub(crate) fn decode_text_owned(mut body: Vec<u8>, content_type: Option<&str>, sniff_html_meta: bool) -> String {
    let encoding = text_encoding(&body, content_type, sniff_html_meta);
    match encoding {
        Some((enc, offset)) if enc != UTF_8 => enc.decode_without_bom_handling(&body[offset..]).0.into_owned(),
        explicit => {
            if let Some((_, offset)) = explicit {
                body.drain(..offset);
            }
            match String::from_utf8(body) {
                Ok(text) => text,
                Err(e) if explicit.is_some() => String::from_utf8_lossy(e.as_bytes()).into_owned(),
                Err(e) => WINDOWS_1252.decode_without_bom_handling(e.as_bytes()).0.into_owned(),
            }
        }
    }
}

fn text_encoding(body: &[u8], content_type: Option<&str>, sniff: bool) -> Option<(&'static Encoding, usize)> {
    Encoding::for_bom(body)
        .or_else(|| content_type.and_then(|value| charset(value.as_bytes())).map(|e| (e, 0)))
        .or_else(|| sniff.then(|| meta_encoding(&body[..body.len().min(1024)])).flatten().map(|e| (e, 0)))
}

fn charset(mut s: &[u8]) -> Option<&'static Encoding> {
    s = &s[s.iter().position(|&c| c == b';')? + 1..];
    while !s.is_empty() {
        s = trim_start(s);
        let name_end = s.iter().position(|&c| matches!(c, b'=' | b';')).unwrap_or(s.len());
        let name = trim_end(&s[..name_end]);
        if s.get(name_end) != Some(&b'=') {
            s = s.get(name_end + 1..).unwrap_or_default();
            continue;
        }
        s = trim_start(&s[name_end + 1..]);
        let (value, after) = parameter_value(s);
        if name.eq_ignore_ascii_case(b"charset")
            && let Some(enc) = Encoding::for_label_no_replacement(trim_end(trim_start(value)))
        {
            return Some(enc);
        }
        s = after.iter().position(|&c| c == b';').map_or(&[][..], |i| &after[i + 1..]);
    }
    None
}

fn parameter_value(s: &[u8]) -> (&[u8], &[u8]) {
    if let Some(q) = s.first().copied().filter(|&q| matches!(q, b'\'' | b'"')) {
        let s = &s[1..];
        let mut escaped = false;
        for (i, &b) in s.iter().enumerate() {
            if b == q && !escaped {
                return (&s[..i], &s[i + 1..]);
            }
            escaped = b == b'\\' && !escaped;
        }
        (&[], &[])
    } else {
        let end = s.iter().position(|&c| c == b';').unwrap_or(s.len());
        (&s[..end], &s[end..])
    }
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}

fn trim_start(s: &[u8]) -> &[u8] {
    &s[s.iter().take_while(|&&c| space(c)).count()..]
}
fn trim_end(s: &[u8]) -> &[u8] {
    &s[..s.len() - s.iter().rev().take_while(|&&c| space(c)).count()]
}

fn meta_encoding(mut s: &[u8]) -> Option<&'static Encoding> {
    while let Some(start) = s.iter().position(|&c| c == b'<') {
        s = &s[start + 1..];
        if let Some(comment) = s.strip_prefix(b"!--") {
            s = &comment[comment.windows(3).position(|w| w == b"-->")? + 3..];
            continue;
        }
        let end = s.iter().position(|&c| space(c) || matches!(c, b'/' | b'>')).unwrap_or(s.len());
        if s.first().is_none_or(|&c| !c.is_ascii_alphabetic() && !matches!(c, b'/' | b'!' | b'?')) {
            continue;
        }
        let meta = s[..end].eq_ignore_ascii_case(b"meta");
        s = &s[end..];
        let (mut direct, mut equiv, mut content) = (None, None, None);
        loop {
            s = trim_start(s);
            if let Some(rest) = s.strip_prefix(b">") {
                s = rest;
                break;
            }
            if let Some(rest) = s.strip_prefix(b"/") {
                s = rest;
                continue;
            }
            let end = s.iter().position(|&c| space(c) || matches!(c, b'/' | b'>' | b'=')).unwrap_or(s.len());
            let name = &s[..end];
            s = trim_start(&s[end..]);
            let val = if let Some(rest) = s.strip_prefix(b"=") {
                s = trim_start(rest);
                if let Some(q) = s.first().copied().filter(|&q| matches!(q, b'\'' | b'"')) {
                    let end = s[1..].iter().position(|&c| c == q)? + 1;
                    let val = &s[1..end];
                    s = &s[end + 1..];
                    val
                } else {
                    let end = s.iter().position(|&c| space(c) || c == b'>').unwrap_or(s.len());
                    let val = &s[..end];
                    s = &s[end..];
                    val
                }
            } else {
                &[][..]
            };
            if meta {
                if name.eq_ignore_ascii_case(b"charset") && direct.is_none() {
                    direct = Some(val);
                }
                if name.eq_ignore_ascii_case(b"http-equiv") && equiv.is_none() {
                    equiv = Some(val);
                }
                if name.eq_ignore_ascii_case(b"content") && content.is_none() {
                    content = Some(val);
                }
            }
            if s.is_empty() {
                return None;
            }
        }
        if let Some(enc) = direct.and_then(Encoding::for_label_no_replacement).or_else(|| {
            if direct.is_none() && equiv.is_some_and(|v| v.eq_ignore_ascii_case(b"content-type")) {
                content.and_then(charset)
            } else {
                None
            }
        }) {
            return Some(if enc == UTF_16LE || enc == UTF_16BE {
                UTF_8
            } else if enc.name() == "x-user-defined" {
                WINDOWS_1252
            } else {
                enc
            });
        }
    }
    None
}

pub fn parse_data_url(u: &str) -> Option<(String, Vec<u8>)> {
    let (scheme, data) = u.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("data") {
        return None;
    }
    let data = data.split_once('#').map_or(data, |(before, _)| before);
    let (meta, body) = data.split_once(',')?;
    let meta = meta.trim_matches(|c: char| c.is_ascii_whitespace());
    let (meta, base64) = if let Some((prefix, tail)) = meta.rsplit_once(';') {
        if tail.trim_matches([' ', '\t']).eq_ignore_ascii_case("base64") { (prefix, true) } else { (meta, false) }
    } else {
        (meta, false)
    };
    let essence = meta.split(';').next().unwrap_or_default().trim();
    let mime = if meta.starts_with(';') {
        format!("text/plain{meta}")
    } else if essence.split_once('/').is_some_and(|(t, s)| cors::token(t) && cors::token(s)) {
        meta.to_owned()
    } else {
        "text/plain;charset=US-ASCII".into()
    };
    let mut decoded = Vec::with_capacity(body.len());
    let mut bytes = body.as_bytes();
    while let Some((&c, tail)) = bytes.split_first() {
        if c == b'%'
            && let [a, b, rest @ ..] = tail
            && let (Some(a), Some(b)) = (hex(*a), hex(*b))
        {
            decoded.push(a * 16 + b);
            bytes = rest;
            continue;
        }
        decoded.push(c);
        bytes = tail;
    }
    if base64 {
        forgiving_base64(&mut decoded)?;
    }
    Some((mime, decoded))
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn forgiving_base64(bytes: &mut Vec<u8>) -> Option<()> {
    bytes.retain(|&b| !space(b));
    if bytes.len().is_multiple_of(4) {
        for _ in 0..2 {
            if bytes.last() == Some(&b'=') {
                bytes.pop();
            }
        }
    }
    if bytes.len() % 4 == 1 {
        return None;
    }
    let (mut acc, mut bits, mut write) = (0u16, 0u8, 0usize);
    for read in 0..bytes.len() {
        let sextet = match bytes[read] {
            b'A'..=b'Z' => bytes[read] - b'A',
            b'a'..=b'z' => bytes[read] - b'a' + 26,
            b'0'..=b'9' => bytes[read] - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u16::from(sextet);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes[write] = (acc >> bits) as u8;
            write += 1;
        }
    }
    bytes.truncate(write);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;

    fn client() -> Client {
        Client::new(Arc::new(Mutex::new(cookies::Jar::new())))
    }

    fn listener() -> (TcpListener, Url) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        (listener, url)
    }

    fn request(url: Url) -> Request {
        Request {
            method: "GET".into(),
            url,
            headers: Vec::new(),
            body: None,
            mode: Mode::Navigate,
            creds: Creds::Include,
            redirect: Redirect::Follow,
            origin: None,
            top_site: None,
            referrer: None,
            dest: "document",
            timeout: Duration::from_secs(5),
        }
    }

    struct Received {
        line: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Received {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
        }
    }

    fn accept(listener: &TcpListener) -> (TcpStream, Received) {
        let (mut sock, _) = listener.accept().unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        sock.set_write_timeout(Some(Duration::from_secs(4))).unwrap();
        let received = read_request(&mut sock);
        (sock, received)
    }

    fn read_request(sock: &mut TcpStream) -> Received {
        let mut reader = BufReader::new(sock);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut headers = Vec::new();
        loop {
            let mut raw = String::new();
            if reader.read_line(&mut raw).unwrap() == 0 || raw == "\r\n" {
                break;
            }
            let (k, v) = raw.split_once(':').unwrap();
            headers.push((k.to_ascii_lowercase(), v.trim().to_owned()));
        }
        let mut received = Received { line, headers, body: Vec::new() };
        let len = received.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        received.body.resize(len, 0);
        reader.read_exact(&mut received.body).unwrap();
        received
    }

    const KEEP_ALIVE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    const CLOSE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    fn local_listener(host: &str) -> (TcpListener, Url) {
        let (server, mut url) = listener();
        url.set_host(Some(host)).unwrap();
        (server, url)
    }

    #[test]
    fn reuses_connection_but_isolates_credential_modes_and_trims() {
        let (server, url) = local_listener("reuse.localhost");
        let worker = thread::spawn(move || {
            let (mut credentialed, first) = accept(&server);
            assert_eq!(first.line, "GET / HTTP/1.1\r\n");
            credentialed.write_all(KEEP_ALIVE).unwrap();
            let second = read_request(&mut credentialed);
            assert_eq!(second.line, "GET /reuse HTTP/1.1\r\n");
            credentialed.write_all(KEEP_ALIVE).unwrap();
            let (mut anonymous, req) = accept(&server);
            assert_eq!(req.line, "GET /no-credentials HTTP/1.1\r\n");
            anonymous.write_all(KEEP_ALIVE).unwrap();
            assert_eq!(credentialed.read(&mut [0; 1]).unwrap(), 0);
            assert_eq!(anonymous.read(&mut [0; 1]).unwrap(), 0);
        });
        let client = client();
        client.fetch(request(url.clone())).unwrap();
        client.fetch(request(url.join("reuse").unwrap())).unwrap();
        let mut anon = request(url.join("no-credentials").unwrap());
        anon.creds = Creds::Omit;
        client.fetch(anon).unwrap();
        let stats = client.cache_stats();
        assert_eq!(stats.connections_opened, 2);
        assert_eq!(stats.connections_reused, 1);
        assert_eq!(stats.idle_connections, 2);
        client.trim();
        assert_eq!(client.cache_stats().idle_connections, 0);
        worker.join().unwrap();
    }

    #[test]
    fn spare_idle_sockets_count_toward_the_host_connection_cap() {
        let client = client();
        let prime = || {
            let (server, url) = local_listener("connections.localhost");
            let worker = thread::spawn(move || {
                let (mut socket, _) = accept(&server);
                socket.write_all(KEEP_ALIVE).unwrap();
                socket
            });
            client.fetch(request(url)).unwrap();
            worker.join().unwrap()
        };
        let mut older = prime();
        let mut newer = prime();
        let (server, url) = local_listener("connections.localhost");
        let (ready, accepted) = mpsc::channel();
        let worker = thread::spawn(move || {
            for _ in 0..MAX_PER_HOST - 1 {
                ready.send(accept(&server).0).unwrap();
            }
        });
        let aborts: Vec<_> =
            (0..MAX_PER_HOST - 1).map(|_| client.start(request(url.clone()), Box::new(|_| true))).collect();
        let active: Vec<_> =
            (0..MAX_PER_HOST - 1).map(|_| accepted.recv_timeout(Duration::from_secs(4)).unwrap()).collect();
        assert_eq!(older.read(&mut [0; 1]).unwrap(), 0);
        assert_eq!(client.cache_stats().idle_connections, 1);
        client.trim();
        assert_eq!(newer.read(&mut [0; 1]).unwrap(), 0);
        for abort in aborts {
            abort.abort();
        }
        drop(active);
        worker.join().unwrap();
    }

    #[test]
    fn retries_reused_get_only_before_receiving_any_response_byte() {
        for (method, prefix, should_retry) in [
            ("GET", b"".as_slice(), true),
            ("POST", b"".as_slice(), false),
            ("PATCH", b"".as_slice(), false),
            ("GET", b"HTTP/1.1 2".as_slice(), false),
        ] {
            let (server, url) = local_listener("retry.localhost");
            let worker = thread::spawn(move || {
                let (mut old, _) = accept(&server);
                old.write_all(KEEP_ALIVE).unwrap();
                let second = read_request(&mut old);
                assert_eq!(second.line, format!("{method} /second HTTP/1.1\r\n"));
                if !prefix.is_empty() {
                    old.write_all(prefix).unwrap();
                }
                drop(old);
                if should_retry {
                    let (mut fresh, replay) = accept(&server);
                    assert_eq!(replay.line, "GET /second HTTP/1.1\r\n");
                    fresh.write_all(CLOSE).unwrap();
                }
            });
            let client = client();
            client.fetch(request(url.clone())).unwrap();
            let mut follow = request(url.join("second").unwrap());
            follow.method = method.into();
            let result = client.fetch(follow);
            if should_retry {
                assert_eq!(result.unwrap().1, b"ok");
            } else {
                assert!(result.is_err());
            }
            let stats = client.cache_stats();
            assert_eq!(stats.connections_reused, 1);
            assert_eq!(stats.connections_opened, if should_retry { 2 } else { 1 });
            worker.join().unwrap();
        }
    }

    #[test]
    fn server_keep_alive_timeout_can_make_response_non_reusable() {
        let (server, url) = local_listener("expiry.localhost");
        let worker = thread::spawn(move || {
            let (mut old, _) = accept(&server);
            old.write_all(b"HTTP/1.1 204 No Content\r\nKeep-Alive: timeout=0\r\n\r\n").unwrap();
            assert_eq!(old.read(&mut [0; 1]).unwrap(), 0);
            let (mut fresh, next) = accept(&server);
            assert_eq!(next.line, "GET /second HTTP/1.1\r\n");
            fresh.write_all(CLOSE).unwrap();
        });
        let client = client();
        assert_eq!(client.fetch(request(url.clone())).unwrap().0.status, 204);
        assert_eq!(client.fetch(request(url.join("second").unwrap())).unwrap().1, b"ok");
        assert_eq!(client.cache_stats().connections_reused, 0);
        worker.join().unwrap();
    }

    #[test]
    fn upload_budget_covers_pending_and_redirected_request_bodies() {
        static BUDGET: UploadBudget = UploadBudget::new(12);
        let url = Url::parse("http://upload.localhost/").unwrap();
        let upload = |size| {
            let mut req = request(url.clone());
            req.method = "POST".into();
            req.body = Some(vec![42; size]);
            Transfer::with_upload_budget(req, &BUDGET)
        };
        let stop = Stop::default();
        let mut first = upload(8);
        assert_eq!(first.ready(&stop).unwrap(), "upload.localhost");
        assert_eq!(upload(5).ready(&stop).unwrap_err(), "network request body memory limit exceeded");

        first.redirect(307, "/same-body").unwrap();
        assert_eq!(upload(5).ready(&stop).unwrap_err(), "network request body memory limit exceeded");
        first.redirect(303, "/without-body").unwrap();
        let second = upload(12);
        assert_eq!(second.ready(&stop).unwrap(), "upload.localhost");
        assert_eq!(upload(1).ready(&stop).unwrap_err(), "network request body memory limit exceeded");
        drop(second);
        assert_eq!(upload(12).ready(&stop).unwrap(), "upload.localhost");
    }

    #[test]
    fn demanded_requests_overtake_speculation_and_promotion_keeps_the_last_slot_available() {
        let client = client();
        let mut state = PoolState::default();
        let mut push = |path: &str, speculative, op| {
            let url = Url::parse(&format!("http://queue.localhost/{path}")).unwrap();
            let control = Arc::new(JobControl { speculative: AtomicBool::new(speculative), stop: Stop::default() });
            state.queue.push_back(Job {
                client: client.clone(),
                state: Transfer::new(request(url)),
                control: control.clone(),
                op,
            });
            control
        };
        push("preconnect", false, JobOp::Preconnect(0));
        let speculative = push("speculative", true, JobOp::Request(Box::new(|_| true)));
        push("other-speculative", true, JobOp::Request(Box::new(|_| true)));
        push("demand", false, JobOp::Request(Box::new(|_| true)));

        let path = |state: &mut PoolState| {
            state.ready_index().map(|index| state.queue.remove(index).unwrap().state.req.url.path().to_owned())
        };
        assert_eq!(path(&mut state).as_deref(), Some("/demand"));
        for _ in 0..MAX_PER_HOST - 1 {
            state.take_host("queue.localhost");
        }
        assert!(state.ready_index().is_none());

        speculative.promote();
        assert_eq!(path(&mut state).as_deref(), Some("/speculative"));
        assert!(state.ready_index().is_none());
        state.hosts[0].active -= 1;
        state.active -= 1;
        assert_eq!(path(&mut state).as_deref(), Some("/other-speculative"));
        assert_eq!(path(&mut state).as_deref(), Some("/preconnect"));
    }

    #[test]
    fn preconnect_dials_without_sending_an_http_request() {
        let (server, url) = local_listener("preconnect.localhost");
        let worker = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let request = read_request(&mut stream);
            assert_eq!(request.line, "GET /resource HTTP/1.1\r\n");
            stream.write_all(CLOSE).unwrap();
        });
        let client = client();
        client.preconnect(url.clone());
        let pool = Pool::global();
        let guard = lock(&pool.state);
        let (guard, expired) = pool
            .ready
            .wait_timeout_while(guard, Duration::from_secs(2), |_| client.0.network().connections.stats().3 == 0)
            .unwrap();
        drop(guard);
        assert!(!expired.timed_out());
        assert_eq!(client.fetch(request(url.join("resource").unwrap())).unwrap().1, b"ok");
        let stats = client.cache_stats();
        assert_eq!(stats.connections_opened, 1);
        assert_eq!(stats.connections_reused, 1);
        worker.join().unwrap();
    }

    #[test]
    fn cookies_update_each_redirect_and_303_rewrites_post() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            let (mut stream, req) = accept(&server);
            assert_eq!(req.line, "POST / HTTP/1.1\r\n");
            assert_eq!(req.body, b"payload");
            stream.write_all(b"HTTP/1.1 303 See Other\r\nLocation: /path/next\r\nSet-Cookie: session=one; Path=/; HttpOnly\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let (mut stream, req) = accept(&server);
            assert_eq!(req.line, "GET /path/next HTTP/1.1\r\n");
            assert_eq!(req.header("cookie"), Some("session=one"));
            assert_eq!(req.header("content-type"), None);
            assert!(req.body.is_empty());
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /last\r\nSet-Cookie: session=two; Path=/; HttpOnly\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let (mut stream, req) = accept(&server);
            assert_eq!(req.line, "GET /last HTTP/1.1\r\n");
            assert_eq!(req.header("cookie"), Some("session=two"));
            stream.write_all(b"HTTP/1.1 200 OK\r\nSet-Cookie: visible=yes; Path=/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
        });
        let client = client();
        let mut req = request(url.clone());
        req.method = "POST".into();
        req.headers.push(("content-type".into(), "text/plain".into()));
        req.body = Some(b"payload".to_vec());
        let (head, body) = client.fetch(req).unwrap();
        assert!(head.redirected);
        assert_eq!(head.url.path(), "/last");
        assert_eq!(body, b"ok");
        assert!(!head.headers.iter().any(|(name, _)| name == "set-cookie"));
        assert_eq!(lock(client.jar()).document_cookie(&url), "visible=yes");
        worker.join().unwrap();
    }

    #[test]
    fn chunk_is_delivered_before_eof_and_abort_closes_the_socket() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            let (mut stream, _) = accept(&server);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n3\r\none\r\n").unwrap();
            let (mut other, req) = accept(&server);
            assert_eq!(req.line, "GET /other HTTP/1.1\r\n");
            other.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            assert_eq!(stream.read(&mut [0u8; 1]).unwrap(), 0);
        });
        let client = client();
        let (tx, rx) = mpsc::channel();
        let abort = client.start(request(url.clone()), Box::new(move |chunk| tx.send(chunk).is_ok()));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Chunk::Head(_)));
        let mut data = Vec::new();
        while data.len() < 3 {
            let Chunk::Data(chunk) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else {
                panic!("stream ended before the first event was delivered");
            };
            data.extend(chunk);
        }
        assert_eq!(data, b"one");
        client.trim();
        assert_eq!(client.fetch(request(url.join("other").unwrap())).unwrap().1, b"ok");
        abort.abort();
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), Chunk::Error(e) if e == ABORTED));
        worker.join().unwrap();
    }

    #[test]
    fn preflights_cache_and_filter_exposed_headers() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            let (mut stream, req) = accept(&server);
            assert_eq!(req.line, "OPTIONS / HTTP/1.1\r\n");
            assert_eq!(req.header("origin"), Some("http://app.example"));
            assert_eq!(req.header("cookie"), None);
            assert_eq!(req.header("access-control-request-method"), Some("PUT"));
            assert_eq!(req.header("access-control-request-headers"), Some("x-demo"));
            stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: http://app.example\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: X-Demo\r\nAccess-Control-Max-Age: 600\r\nConnection: close\r\n\r\n").unwrap();
            for _ in 0..2 {
                let (mut stream, req) = accept(&server);
                assert_eq!(req.line, "PUT / HTTP/1.1\r\n");
                assert_eq!(req.header("x-demo"), Some("present"));
                assert_eq!(req.header("origin"), Some("http://app.example"));
                assert_eq!(req.header("cookie"), None);
                assert_eq!(req.header("sec-fetch-site"), Some("cross-site"));
                stream.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: http://app.example\r\nAccess-Control-Allow-Credentials: true\r\nAccess-Control-Expose-Headers: X-Visible, Set-Cookie\r\nX-Visible: yes\r\nX-Hidden: no\r\nSet-Cookie: secret=yes; HttpOnly\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            }
            let (mut stream, req) = accept(&server);
            assert_eq!(req.line, "OPTIONS /denied HTTP/1.1\r\n");
            stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: PUT\r\nAccess-Control-Allow-Headers: X-Demo\r\nConnection: close\r\n\r\n").unwrap();
        });
        let client = client();
        let configure = |url| {
            let mut req = request(url);
            req.method = "PUT".into();
            req.dest = "empty";
            req.mode = Mode::Cors;
            req.origin = Some("http://app.example".into());
            req.headers = vec![
                ("X-Demo".into(), "present".into()),
                ("Origin".into(), "http://spoof.example".into()),
                ("Sec-Fetch-Site".into(), "same-origin".into()),
                ("Cookie".into(), "evil=1".into()),
            ];
            req
        };
        for _ in 0..2 {
            let (head, body) = client.fetch(configure(url.clone())).unwrap();
            assert_eq!(head.kind, RespKind::Cors);
            assert_eq!(body, b"ok");
            assert!(head.headers.contains(&("x-visible".into(), "yes".into())));
            assert!(head.headers.iter().all(|(name, _)| !matches!(name.as_str(), "x-hidden" | "set-cookie")));
        }
        let mut same_origin = configure(url.clone());
        same_origin.mode = Mode::SameOrigin;
        assert!(client.fetch(same_origin).unwrap_err().contains("same-origin"));
        assert!(client.fetch(configure(url.join("denied").unwrap())).unwrap_err().contains("CORS"));
        worker.join().unwrap();
    }

    #[test]
    fn accepts_response_headers_over_eight_kib_and_rejects_unbounded_headers() {
        let (server, url) = local_listener("headers.localhost");
        let worker = thread::spawn(move || {
            for len in [IO_BUFFER + 512, MAX_RESPONSE_HEADER + 512] {
                let (mut stream, _) = accept(&server);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Security-Policy: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    "x".repeat(len)
                );
            }
        });
        let client = client();
        let (head, body) = client.fetch(request(url.clone())).unwrap();
        assert_eq!(body, b"ok");
        assert!(
            head.headers
                .iter()
                .any(|(name, value)| name == "content-security-policy" && value.len() == IO_BUFFER + 512)
        );
        let error = client.fetch(request(url)).unwrap_err();
        assert!(error.contains("header") && !error.contains("Peer disconnected"), "{error}");
        worker.join().unwrap();
    }

    #[test]
    fn cors_nosniff_reaches_the_script_loader_without_exposing_it_to_fetch() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            for expose in [false, false, true] {
                let (mut stream, _) = accept(&server);
                stream.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: http://app.example\r\nX-Content-Type-Options: nosniff\r\nX-Hidden: no\r\n").unwrap();
                if expose {
                    stream.write_all(b"Access-Control-Expose-Headers: X-Content-Type-Options\r\n").unwrap();
                }
                stream.write_all(b"Content-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        let client = client();
        for (dest, visible) in [("script", true), ("empty", false), ("empty", true)] {
            let mut req = request(url.clone());
            req.dest = dest;
            req.mode = Mode::Cors;
            req.creds = Creds::Omit;
            req.origin = Some("http://app.example".into());
            let (head, _) = client.fetch(req).unwrap();
            assert_eq!(head.kind, RespKind::Cors);
            assert_eq!(
                head.headers.iter().any(|(name, value)| name == "x-content-type-options" && value == "nosniff"),
                visible
            );
            assert!(head.headers.iter().all(|(name, _)| name != "x-hidden"));
        }
        worker.join().unwrap();
    }

    #[test]
    fn cors_redirect_taints_origin_and_strips_authorization() {
        let (first, first_url) = listener();
        let (second, second_url) = listener();
        let target = second_url.clone();
        let source = thread::spawn(move || {
            let (mut stream, req) = accept(&first);
            assert_eq!(req.line, "OPTIONS / HTTP/1.1\r\n");
            assert_eq!(req.header("access-control-request-headers"), Some("authorization"));
            stream.write_all(b"HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: authorization\r\nConnection: close\r\n\r\n").unwrap();
            let (mut stream, req) = accept(&first);
            assert_eq!(req.header("authorization"), Some("Bearer demo"));
            assert_eq!(req.header("origin"), Some("https://source.example"));
            write!(stream, "HTTP/1.1 302 Found\r\nLocation: {target}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let destination = thread::spawn(move || {
            let (mut stream, req) = accept(&second);
            assert_eq!(req.line, "GET / HTTP/1.1\r\n");
            assert_eq!(req.header("origin"), Some("null"));
            assert_eq!(req.header("authorization"), None);
            assert_eq!(req.header("referer"), None);
            stream.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: null\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
        });
        let mut req = request(first_url);
        req.dest = "empty";
        req.mode = Mode::Cors;
        req.creds = Creds::Omit;
        req.origin = Some("https://source.example".into());
        req.referrer = Some(Url::parse("https://source.example/private?id=2#anchor").unwrap());
        req.headers.push(("authorization".into(), "Bearer demo".into()));
        let (head, body) = client().fetch(req).unwrap();
        assert_eq!(head.url, second_url);
        assert_eq!(body, b"ok");
        source.join().unwrap();
        destination.join().unwrap();
    }

    #[test]
    fn mixed_content_and_referrer_rules() {
        let source = Url::parse("https://example.com/page?q=secret#main").unwrap();
        let mut target = Url::parse("http://cdn.example.com/resource").unwrap();
        prepare_url(&mut target, true, false).unwrap();
        assert_eq!(target.as_str(), "https://cdn.example.com/resource");
        assert_eq!(referrer(&source, &target).as_deref(), Some("https://example.com/"));
        assert_eq!(referrer(&source, &source).as_deref(), Some("https://example.com/page?q=secret"));
        let mut local = Url::parse("http://127.0.0.1/resource").unwrap();
        prepare_url(&mut local, true, false).unwrap();
        assert_eq!(local.scheme(), "http");
        assert_eq!(referrer(&source, &local), None);
        assert!(prepare_url(&mut Url::parse("file:///private").unwrap(), true, false).is_err());
    }

    #[test]
    fn limits_chunked_body_without_announced_size() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            let (mut stream, _) = accept(&server);
            stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").unwrap();
            let mut chunk = vec![0; CHUNK_SIZE + 9];
            chunk[..7].copy_from_slice(b"10000\r\n");
            chunk[CHUNK_SIZE + 7..].copy_from_slice(b"\r\n");
            for _ in 0..MAX_BODY / CHUNK_SIZE as u64 {
                stream.write_all(&chunk).unwrap();
            }
            let _ = stream.write_all(b"1\r\nX\r\n0\r\n\r\n");
        });
        let (tx, rx) = mpsc::channel();
        let mut delivered = 0u64;
        let _abort = client().start(
            request(url),
            Box::new(move |chunk| {
                match chunk {
                    Chunk::Data(data) => delivered += data.len() as u64,
                    Chunk::Head(_) => {}
                    terminal => {
                        let _ = tx.send((delivered, terminal));
                        return false;
                    }
                }
                true
            }),
        );
        let (delivered, terminal) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(delivered, MAX_BODY);
        assert!(matches!(terminal, Chunk::Error(e) if e.contains("64 MiB")));
        worker.join().unwrap();
    }

    #[test]
    fn fresh_script_response_is_reused() {
        let (server, url) = listener();
        let worker = thread::spawn(move || {
            let (mut stream, req) = accept(&server);
            assert_eq!(req.header("sec-fetch-dest"), Some("script"));
            stream.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: max-age=600\r\nContent-Type: text/javascript\r\nContent-Length: 3\r\nConnection: close\r\n\r\n1+1").unwrap();
        });
        let client = client();
        let mut first = request(url.clone());
        first.dest = "script";
        assert_eq!(client.fetch(first).unwrap().1, b"1+1");
        worker.join().unwrap();
        let mut second = request(url.join("#version").unwrap());
        second.dest = "script";
        let (head, body) = client.fetch(second).unwrap();
        assert_eq!(head.url.fragment(), Some("version"));
        assert_eq!(body, b"1+1");
        assert_eq!(client.cache_stats().http_entries, 1);
        client.trim();
        assert_eq!(client.cache_stats().http_entries, 0);
    }

    #[test]
    fn decoding_prefers_bom_then_transport_then_html_meta() {
        let korean = b"\xc7\xd1\xb1\xdb";
        assert_eq!(decode_text(korean, Some("text/plain; charset=EUC-KR"), false), "한글");
        let mut html =
            b"<!-- <meta charset=utf-8> --><meta content='text/html; charset=euc-kr' http-equiv='content-type'>"
                .to_vec();
        html.extend(korean);
        assert!(decode_text_owned(html, None, true).ends_with("한글"));
        assert_eq!(decode_text(b"\xef\xbb\xbfhello", Some("text/plain; charset=euc-kr"), true), "hello");
        assert_eq!(decode_text(b"\x80", None, false), "€");
        let body = "한국어".as_bytes().to_vec();
        let ptr = body.as_ptr();
        let text = decode_text_owned(body, None, false);
        assert_eq!(text, "한국어");
        assert_eq!(ptr, text.as_ptr());
        assert_eq!(
            parse_data_url("DATA:text/plain; base64,YQ%3D%3D#anchor").unwrap(),
            ("text/plain".into(), b"a".to_vec())
        );
        assert!(parse_data_url("data:;base64,x").is_none());
    }
}
