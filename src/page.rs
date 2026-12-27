mod event_loop;
mod loader;
mod storage;
pub(crate) mod worker;

use crate::{
    dom::{
        Dom, NodeId, SharedDom,
        parse::{DocParser, Step, html_name},
        select::SelectorCache,
        style::Style,
    },
    js::{self, Arg, FrameId, Host, HostEvent, Js, Realm, Ret},
    net::{
        self, Abort, Chunk, Creds, Head, Mode, Redirect, Request, RespKind,
        ws::{self, WsEvent, WsHandle},
    },
};
use loader::{Decoder, ImportMap, PreloadTag, ResourceKey, ResourceKind, Scanner, header, import_ranges, resolve};
use rquickjs::{Ctx, Function, Object, Value, qjs};
use serde_json::{Value as Json, json};
use std::{
    any::Any,
    cell::{Cell, Ref, RefCell, RefMut},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    ptr::NonNull,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use url::Url;

pub use storage::Storage;
pub(crate) use storage::{StorageSnapshot, Stored};

const SCRIPT_LIMIT: Duration = Duration::from_secs(10);
const NAVIGATION_BURST_WINDOW: Duration = Duration::from_secs(2);
const NEAR_TIMER: Duration = Duration::from_millis(100);
const ACTION_TIMER: Duration = Duration::from_millis(500);
const OPTIONAL_NETWORK: Duration = Duration::from_millis(350);
const FETCH_GRACE: Duration = Duration::from_secs(1);
const IDLE_SLICE: Duration = Duration::from_millis(250);
const FREEZE: Duration = Duration::from_secs(2);
const NAVIGATION_TRIM_BYTES: usize = 8 * 1024 * 1024;
const MAX_FRAMES: usize = 32;
const LOG_LIMIT: usize = 200;
const LOG_TEXT_LIMIT: usize = 8 * 1024;
const HISTORY_LIMIT: usize = 50;
const HISTORY_STATE_LIMIT: usize = 2 * 1024 * 1024;
const TASK_QUEUE_BYTES: usize = 32 * 1024 * 1024;
const INBOUND_BYTES: usize = 65 * 1024 * 1024;
const MAX_PORT_ROUTES: usize = 16_384;
const MAX_SPECULATIVE: usize = 16;
const SPECULATIVE_BYTES: usize = 2 * 1024 * 1024;
const MAX_NOTICES: usize = 50;
const TOP_NAV: u8 = 1;
const ACTIVATED_NAV: u8 = 2;
const ALLOW_POPUPS: u8 = 4;
const ALLOW_FORMS: u8 = 8;
const ALLOW_MODALS: u8 = 16;
const ALLOW_DOWNLOADS: u8 = 32;

pub struct Profile {
    pub client: net::Client,
    pub storage: Arc<Mutex<Storage>>,
    popups: Mutex<VecDeque<Popup>>,
    popup_serial: std::sync::atomic::AtomicU64,
    tab_serial: std::sync::atomic::AtomicU64,
    activity: Mutex<ProfileActivity>,
}
impl Profile {
    pub fn new(client: net::Client, storage: Arc<Mutex<Storage>>) -> Self {
        Self {
            client,
            storage,
            popups: Mutex::default(),
            popup_serial: std::sync::atomic::AtomicU64::new(1),
            tab_serial: std::sync::atomic::AtomicU64::new(1),
            activity: Mutex::new(ProfileActivity { running: 0, last: Instant::now() }),
        }
    }

    fn active(self: &Arc<Self>) -> ProfileCommand {
        self.activity.lock().unwrap_or_else(|err| err.into_inner()).running += 1;
        ProfileCommand(self.clone())
    }

    fn trim_idle(&self, now: Instant) {
        let mut activity = self.activity.lock().unwrap_or_else(|err| err.into_inner());
        if activity.running == 0 && now.saturating_duration_since(activity.last) >= FREEZE {
            activity.last = now;
            self.client.trim();
        }
    }

    fn record_popup(&self, popup: &Popup) {
        let mut popups = self.popups.lock().unwrap_or_else(|poison| poison.into_inner());
        if popups.len() >= MAX_NOTICES {
            popups.pop_front();
        }
        popups.push_back(popup.clone());
    }

    fn popup(&self, url: &Url, id: Option<u64>) -> Option<Popup> {
        let popups = self.popups.lock().unwrap_or_else(|poison| poison.into_inner());
        let mut matching =
            popups.iter().rev().filter(|popup| popup.url == url.as_str() && id.is_none_or(|id| popup.id == id));
        let mut popup = matching.next()?.clone();
        if id.is_none() && matching.any(|other| other.origin != popup.origin || other.top_site != popup.top_site) {
            popup.origin = "null".into();
        }
        Some(popup)
    }
}

pub struct Nav {
    pub url: String,
    pub method: String,
    pub body: Option<Vec<u8>>,
    pub content_type: Option<String>,
    pub replace: bool,
    pub initiator: Option<FrameId>,
}

pub struct Settle {
    pub timeout: Duration,
}
pub struct Settled {
    pub navigated: bool,
    pub timed_out: bool,
    pub pending: usize,
}

/// Why an action failed, and whether the page may have seen part of it.
#[derive(Debug)]
pub struct ActError {
    pub why: String,
    pub acted: bool,
}
impl From<&str> for ActError {
    fn from(why: &str) -> Self {
        Self { why: why.into(), acted: false }
    }
}

pub struct Download {
    pub name: String,
    pub url: Option<String>,
    pub data: Option<Vec<u8>>,
    pub origin: String,
    pub top_site: Url,
    _budget: Lease,
}

struct ProfileActivity {
    running: usize,
    last: Instant,
}
struct ProfileCommand(Arc<Profile>);
impl Drop for ProfileCommand {
    fn drop(&mut self) {
        let mut activity = self.0.activity.lock().unwrap_or_else(|err| err.into_inner());
        activity.running -= 1;
        activity.last = Instant::now();
    }
}

#[derive(Clone)]
pub struct Popup {
    pub id: u64,
    pub url: String,
    pub origin: String,
    pub top_site: Url,
}
pub struct ReqLog {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub ms: u64,
    pub bytes: usize,
}

pub enum Event {
    Net {
        frame: FrameId,
        req: u32,
        chunk: Chunk,
    },
    Module {
        frame: FrameId,
        req: u32,
    },
    Ws {
        frame: FrameId,
        req: u32,
        event: WsEvent,
    },
    #[doc(hidden)]
    Buffered(Inbound),
    Cmd(Box<dyn FnOnce(&mut Page) + Send>),
    Inspect(Box<dyn FnOnce(&mut Page) + Send>),
    Wake,
    Stop,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Origin {
    Tuple(String),
    Opaque(u64),
}
impl Origin {
    fn at(url: &Url, epoch: u64) -> Self {
        match url.origin() {
            url::Origin::Opaque(_) => Self::Opaque(epoch),
            origin => Self::Tuple(origin.ascii_serialization()),
        }
    }
    fn serial(&self) -> &str {
        match self {
            Self::Tuple(url) => url,
            Self::Opaque(_) => "null",
        }
    }
}

struct Entry {
    url: Url,
    state: String,
    epoch: u64,
    get: bool,
    blank: Option<BlankContext>,
}

#[derive(Clone)]
struct BlankContext {
    origin: Origin,
    base: Option<Url>,
    inherited_network: bool,
}

struct History {
    entries: Vec<Entry>,
    position: usize,
}
impl History {
    fn new(url: Url, epoch: u64) -> Self {
        Self { entries: vec![Entry { url, state: "null".into(), epoch, get: true, blank: None }], position: 0 }
    }
    fn current(&self) -> &Entry {
        &self.entries[self.position]
    }
    fn put(&mut self, entry: Entry, replace: bool) {
        if replace {
            self.entries[self.position] = entry;
        } else {
            self.entries.truncate(self.position + 1);
            self.entries.push(entry);
            self.position += 1;
        }
        let mut bytes = self.entries.iter().map(|entry| entry.state.len()).sum::<usize>();
        let mut discard = 0;
        while discard < self.position && (self.entries.len() - discard > HISTORY_LIMIT || bytes > HISTORY_STATE_LIMIT) {
            bytes -= self.entries[discard].state.len();
            discard += 1;
        }
        if discard != 0 {
            self.entries.drain(..discard);
            self.position -= discard;
        }
        while self.entries.len() > self.position + 1
            && (self.entries.len() > HISTORY_LIMIT || bytes > HISTORY_STATE_LIMIT)
        {
            bytes -= self.entries.pop().expect("forward history entry").state.len();
        }
    }
    fn offset(&self, delta: i32) -> Option<usize> {
        self.position.checked_add_signed(delta as isize).filter(|i| *i < self.entries.len())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct Key {
    frame: FrameId,
    epoch: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TimerKind {
    Timeout,
    Interval,
    Animation,
    Task,
    Idle,
}

#[derive(Clone, Copy)]
struct TimerCallback {
    kind: TimerKind,
    index: Option<usize>,
}

#[cfg(test)]
impl TimerCallback {
    const TIMEOUT: Self = Self { kind: TimerKind::Timeout, index: None };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Timer {
    owner: Key,
    id: u32,
    serial: u64,
    parent: Option<u64>,
    depth: u8,
    kind: TimerKind,
    callback: Option<usize>,
    chained: bool,
    action_until: Option<Instant>,
}

#[derive(Default)]
struct Timers {
    next: u64,
    ordered: BTreeMap<(Instant, u64), Timer>,
    keys: HashMap<(Key, u32), (Instant, u64)>,
    active: Option<(Timer, Instant)>,
}
impl Timers {
    fn add(
        &mut self,
        key: Key,
        id: u32,
        delay: Duration,
        now: Instant,
        callback: TimerCallback,
        action_until: Option<Instant>,
    ) {
        let TimerCallback { kind, index: callback } = callback;
        self.remove(key, id);
        let active = self.active.filter(|(timer, _)| timer.owner == key);
        let parent = active.map(|(timer, _)| timer);
        let depth = parent.map_or(0, |timer| timer.depth.saturating_add(1));
        let action_until = action_until.or_else(|| parent.and_then(|timer| timer.action_until));
        let chained = parent.is_some();
        let parent = parent
            .filter(|timer| callback.is_some() && timer.kind == kind && timer.callback == callback)
            .map(|timer| timer.serial);
        let delay = if depth >= 5 && matches!(kind, TimerKind::Timeout | TimerKind::Interval) {
            delay.max(Duration::from_millis(4))
        } else {
            delay
        };
        let due = if kind == TimerKind::Animation
            && let Some((Timer { kind: TimerKind::Animation, .. }, scheduled)) = active
            && let Ok(period) = u64::try_from(delay.as_nanos())
            && period != 0
        {
            // Skip missed ticks without accumulating the previous wakeup's delay.
            let elapsed = now.saturating_duration_since(scheduled).as_nanos();
            let phase = (elapsed % u128::from(period)) as u64;
            now + Duration::from_nanos(period - phase)
        } else {
            now + delay
        };
        let at = (due, self.next);
        self.next = self.next.wrapping_add(1);
        self.keys.insert((key, id), at);
        self.ordered
            .insert(at, Timer { owner: key, id, serial: at.1, parent, depth, kind, callback, chained, action_until });
    }
    fn remove(&mut self, key: Key, id: u32) {
        if let Some(at) = self.keys.remove(&(key, id)) {
            self.ordered.remove(&at);
        }
    }
    fn clear(&mut self, key: Key) {
        self.keys.retain(|&(owner, _), at| {
            if owner == key {
                self.ordered.remove(at);
            }
            owner != key
        });
    }
    fn next(&self) -> Option<Instant> {
        self.ordered.first_key_value().map(|((at, _), _)| *at)
    }
    fn due(
        &mut self,
        now: Instant,
        through: u64,
        cursor: &mut Option<(Instant, u64)>,
        accept: impl Fn(Timer, Instant) -> bool,
    ) -> Option<(Timer, Instant)> {
        use std::ops::Bound::{Excluded, Included, Unbounded};
        let (&at, &timer) = self
            .ordered
            .range((cursor.map_or(Unbounded, Excluded), Included((now, u64::MAX))))
            .find(|((at, order), timer)| *order < through && accept(**timer, *at))?;
        *cursor = Some(at);
        self.ordered.remove(&at);
        self.keys.remove(&(timer.owner, timer.id));
        Some((timer, at.0))
    }
}

struct Blob {
    owner: Key,
    origin: Origin,
    bytes: Vec<u8>,
    mime: String,
    _budget: Lease,
}

struct Quota {
    entries: Cell<usize>,
    bytes: Cell<usize>,
    max_entries: usize,
    max_bytes: usize,
}

impl Quota {
    fn new(max_entries: usize, max_bytes: usize) -> Rc<Self> {
        Rc::new(Self { entries: Cell::new(0), bytes: Cell::new(0), max_entries, max_bytes })
    }

    fn reserve(self: &Rc<Self>, bytes: usize) -> Option<Lease> {
        if self.entries.get() >= self.max_entries || !self.charge(bytes) {
            return None;
        }
        self.entries.set(self.entries.get() + 1);
        Some(Lease { quota: self.clone(), bytes })
    }

    fn charge(&self, bytes: usize) -> bool {
        let size = self.bytes.get().saturating_add(bytes);
        if size > self.max_bytes {
            return false;
        }
        self.bytes.set(size);
        true
    }
}

struct Lease {
    quota: Rc<Quota>,
    bytes: usize,
}
impl Lease {
    fn grow(&mut self, bytes: usize) -> bool {
        if !self.quota.charge(bytes) {
            return false;
        }
        self.bytes += bytes;
        true
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.quota.bytes.set(self.quota.bytes.get() - self.bytes);
        self.quota.entries.set(self.quota.entries.get() - 1);
    }
}

#[derive(Default)]
struct InboundBudget {
    state: Mutex<InboundState>,
    available: std::sync::Condvar,
}

#[derive(Default)]
struct InboundState {
    bytes: usize,
    waiters: usize,
    closed: bool,
}

pub struct Inbound {
    frame: FrameId,
    req: u32,
    lease: InboundLease,
    payload: InboundPayload,
}

enum InboundPayload {
    Net(Chunk),
    Ws(WsEvent),
}

struct InboundLease {
    budget: Arc<InboundBudget>,
    bytes: usize,
}

impl InboundBudget {
    fn reserve(self: &Arc<Self>, bytes: usize, wait: bool) -> Option<InboundLease> {
        let bytes = bytes.max(256);
        if bytes > INBOUND_BYTES {
            return None;
        }
        let mut state = self.state.lock().unwrap_or_else(|err| err.into_inner());
        while wait && !state.closed && state.bytes > INBOUND_BYTES - bytes {
            state.waiters += 1;
            state = self.available.wait(state).unwrap_or_else(|err| err.into_inner());
            state.waiters -= 1;
        }
        if state.closed || state.bytes > INBOUND_BYTES - bytes {
            return None;
        }
        state.bytes += bytes;
        Some(InboundLease { budget: self.clone(), bytes })
    }

    fn close(&self) {
        self.state.lock().unwrap_or_else(|err| err.into_inner()).closed = true;
        self.available.notify_all();
    }
}

impl Drop for InboundLease {
    fn drop(&mut self) {
        let mut state = self.budget.state.lock().unwrap_or_else(|err| err.into_inner());
        state.bytes -= self.bytes;
        let waiting = state.waiters != 0;
        drop(state);
        if waiting {
            self.budget.available.notify_all();
        }
    }
}

fn deliver_chunk(
    tx: &Sender<Event>,
    budget: &Arc<InboundBudget>,
    frame: FrameId,
    req: u32,
    chunk: Chunk,
    wait: bool,
) -> bool {
    let bytes = match &chunk {
        Chunk::Data(body) => body.capacity(),
        Chunk::Head(head) => {
            head.headers.iter().fold(head.url.as_str().len() + head.status_text.len(), |size, (name, value)| {
                size.saturating_add(name.capacity()).saturating_add(value.capacity())
            })
        }
        // A failed network enqueue can report an error synchronously on the Page thread.
        Chunk::End | Chunk::Error(_) => return tx.send(Event::Net { frame, req, chunk }).is_ok(),
    };
    let Some(lease) = budget.reserve(bytes, wait) else {
        let _ = tx.send(Event::Net { frame, req, chunk: Chunk::Error("Response queue limit exceeded".into()) });
        return false;
    };
    tx.send(Event::Buffered(Inbound { frame, req, lease, payload: InboundPayload::Net(chunk) })).is_ok()
}

#[derive(Clone, Copy)]
struct PortRoute {
    peer: Key,
    remote: Option<u32>,
}

pub(crate) enum PortOp {
    Adopt(u32),
    Send(Vec<u8>),
    Deliver(Vec<u8>),
    Close,
}

/// What this document has already told a server. Another browser that repeats the actions would tell it again.
#[derive(Default)]
struct Sent {
    same_site: Option<String>,
    elsewhere: Option<String>,
    sockets: HashSet<u32>,
}

struct Hub {
    profile: Arc<Profile>,
    tx: Sender<Event>,
    hosts: RefCell<HashMap<FrameId, Weak<FrameHost>>>,
    provisional: RefCell<HashMap<NodeId, Frame>>,
    port_routes: RefCell<HashMap<(Key, u32), PortRoute>>,
    payload_budget: Rc<Quota>,
    message_budget: Rc<Quota>,
    task_budget: Rc<Quota>,
    inbound_budget: Arc<InboundBudget>,
    speculative_budget: Rc<Quota>,
    popup_count: Cell<usize>,
    popup_overflow: Cell<usize>,
    dialog_overflow: Cell<usize>,
    dismiss_dialogs: Cell<bool>,
    socket_count: Arc<std::sync::atomic::AtomicUsize>,
    activation: Cell<Option<Key>>,
    action_timers: Cell<Option<Instant>>,
    dom: SharedDom,
    style: Rc<RefCell<Style>>,
    sel: Rc<RefCell<SelectorCache>>,
    js: RefCell<Weak<Js>>,
    next_frame: Cell<FrameId>,
    epoch: Cell<u64>,
    tasks: RefCell<VecDeque<(Key, Task)>>,
    timers: RefCell<Timers>,
    logs: RefCell<VecDeque<(String, String)>>,
    dialogs: RefCell<Vec<String>>,
    sent: RefCell<Sent>,
    blobs: RefCell<HashMap<String, Rc<Blob>>>,
    storage_tab: u64,
    next: Cell<u32>,
    next_blob: Cell<u64>,
    js_deadline: Cell<Option<Instant>>,
}
impl Hub {
    fn host(&self, frame: FrameId) -> Option<Rc<FrameHost>> {
        self.hosts.borrow().get(&frame)?.upgrade().filter(|host| host.active.get())
    }
    fn note_sent(&self, method: &str, url: &Url, same_site: bool) {
        if matches!(method, "GET" | "HEAD" | "OPTIONS") {
            return;
        }
        let mut sent = self.sent.borrow_mut();
        let slot = if same_site { &mut sent.same_site } else { &mut sent.elsewhere };
        slot.get_or_insert_with(|| {
            format!("{method} {}://{}{}", url.scheme(), url.host_str().unwrap_or_default(), url.path())
        });
    }
    fn id(&self) -> u32 {
        let id = self.next.get();
        self.next.set(id.checked_add(1).unwrap_or(1));
        id
    }
    fn iframe_id(&self, parent: &FrameHost) -> Option<FrameId> {
        let mut depth = 1;
        let mut ancestor = parent.parent;
        while let Some(id) = ancestor {
            depth += 1;
            ancestor = self.host(id).and_then(|h| h.parent);
        }
        if depth > 5
            || self
                .hosts
                .borrow()
                .values()
                .filter_map(Weak::upgrade)
                .filter(|host| host.active.get() && host.owner.is_some())
                .count()
                >= MAX_FRAMES
        {
            return None;
        }
        let id = self.next_frame.get();
        if worker::is_id(id) {
            return None;
        }
        self.next_frame.set(id + 1);
        Some(id)
    }

    fn queue(&self, key: Key, task: Task) {
        self.tasks.borrow_mut().push_back((key, task));
    }
    fn offer_ports(&self, source: Key, target: Key, ports: &[u32]) -> bool {
        if ports.is_empty() {
            return true;
        }
        let mut routes = self.port_routes.borrow_mut();
        if ports.len().saturating_mul(2).saturating_add(routes.len()) > MAX_PORT_ROUTES
            || ports.iter().any(|&id| routes.contains_key(&(source, id)))
            || ports.len() > 1 && ports.iter().copied().collect::<HashSet<_>>().len() != ports.len()
        {
            return false;
        }
        for &id in ports {
            routes.insert((source, id), PortRoute { peer: target, remote: None });
        }
        true
    }
    fn cancel_port_offer(&self, source: Key, target: Key, ports: &[u32]) {
        if ports.is_empty() {
            return;
        }
        let mut routes = self.port_routes.borrow_mut();
        for &token in ports {
            let key = (source, token);
            if routes.get(&key).is_some_and(|route| route.peer == target && route.remote.is_none()) {
                routes.remove(&key);
            }
        }
    }

    fn remove_port_routes(&self, owner: Key) {
        self.port_routes.borrow_mut().retain(|&(key, token), route| {
            if key != owner && route.peer == owner {
                self.queue(key, Task::PortClosed(token, owner.frame));
            }
            key != owner && route.peer != owner
        });
    }
    fn log(&self, level: &str, text: &str) {
        let mut logs = self.logs.borrow_mut();
        if logs.len() == LOG_LIMIT {
            logs.pop_front();
        }
        logs.push_back((
            level[..level.floor_char_boundary(32)].to_owned(),
            text[..text.floor_char_boundary(LOG_TEXT_LIMIT)].to_owned(),
        ));
    }
}

pub(crate) struct FetchOptions {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub mode: String,
    pub creds: String,
    pub redirect: String,
    pub referrer: Option<String>,
    pub keepalive: bool,
}

pub struct FrameHost {
    key: Key,
    parent: Option<FrameId>,
    owner: Option<NodeId>,
    doc: NodeId,
    dom: SharedDom,
    hub: Rc<Hub>,
    active: Cell<bool>,
    context: Cell<Option<NonNull<qjs::JSContext>>>,
    url: RefCell<Url>,
    origin: RefCell<Origin>,
    base_fallback: Option<Url>,
    base_cache: RefCell<Option<(u64, Url)>>,
    referrer: String,
    charset: Cell<&'static str>,
    modified: RefCell<String>,
    inherited_network: bool,
    sandbox_origin: bool,
    sandbox_allow: u8,
    scripts: bool,
    parser: RefCell<Option<DocParser>>,
    parser_writes: RefCell<Vec<Lease>>,
    writing: Cell<bool>,
    opening: Cell<bool>,
    started: RefCell<HashSet<NodeId>>,
    stack: RefCell<Vec<Option<NodeId>>>,
    modules: RefCell<ImportMap>,
    sources: RefCell<HashMap<Url, Result<Rc<String>, String>>>,
    module_flights: RefCell<HashMap<Url, Rc<ModuleFlight>>>,
    consumed_modules: RefCell<HashSet<Url>>,
    module_bases: RefCell<HashMap<Url, Url>>,
    history: RefCell<History>,
    when: Instant,
    epoch_ms: f64,
}

impl FrameHost {
    fn live(&self) -> Result<(), String> {
        if self.active.get() { Ok(()) } else { Err("Document is no longer active".into()) }
    }
    pub(crate) fn can_access_dom_document(&self, doc: NodeId) -> bool {
        self.active.get()
            && (self.doc == doc
                || self
                    .hub
                    .hosts
                    .borrow()
                    .values()
                    .filter_map(Weak::upgrade)
                    .any(|host| host.doc == doc && host.active.get() && *host.origin.borrow() == *self.origin.borrow()))
    }
    fn enqueue(&self, task: Task) {
        if self.active.get() {
            self.hub.queue(self.key, task);
        }
    }
    pub(crate) fn bind_context(&self, ctx: &Ctx<'_>) {
        self.context.set(Some(ctx.as_raw()));
    }
    pub(crate) fn now(&self) -> f64 {
        self.when.elapsed().as_secs_f64() * 1000.0
    }
    pub(crate) fn time_origin(&self) -> f64 {
        self.epoch_ms
    }
    pub(crate) fn user_agent(&self) -> &'static str {
        net::USER_AGENT
    }
    pub(crate) fn loc(&self) -> String {
        self.url.borrow().to_string()
    }
    pub(crate) fn origin(&self) -> String {
        self.origin.borrow().serial().to_owned()
    }
    pub(crate) fn referrer(&self) -> &str {
        &self.referrer
    }
    pub(crate) fn charset(&self) -> &str {
        self.charset.get()
    }
    pub(crate) fn last_modified(&self) -> String {
        self.modified.borrow().clone()
    }
    pub(crate) fn can_read_file(&self) -> bool {
        !self.inherited_network
            && !self.sandbox_origin
            && (self.url.borrow().scheme() == "file"
                || self.base_fallback.as_ref().is_some_and(|url| url.scheme() == "file"))
    }
    fn allows_file_path(&self, path: &std::path::Path) -> bool {
        let document = self.fallback();
        let Ok(document) = document.to_file_path() else {
            return false;
        };
        document
            .canonicalize()
            .ok()
            .and_then(|document| document.parent().map(std::path::Path::to_path_buf))
            .is_some_and(|root| path.starts_with(root))
    }
    fn fallback(&self) -> Url {
        self.base_fallback.clone().unwrap_or_else(|| self.url.borrow().clone())
    }
    pub(crate) fn base(&self) -> Url {
        if worker::is_id(self.key.frame) {
            return self.url.borrow().clone();
        }
        let dom = self.dom.borrow();
        let version = dom.style_version();
        if let Some((cached, url)) = &*self.base_cache.borrow()
            && *cached == version
        {
            return url.clone();
        }
        let fallback = self.fallback();
        let base = dom
            .descendants(self.doc)
            .filter(|&el| dom.is_html(el, "base"))
            .find_map(|el| dom.attr(el, "href"))
            .and_then(|href| fallback.join(href).ok())
            .filter(|url| !matches!(url.scheme(), "data" | "javascript"))
            .unwrap_or(fallback);
        *self.base_cache.borrow_mut() = Some((version, base.clone()));
        base
    }
    fn timer_delay(ms: f64) -> Duration {
        Duration::from_millis(ms.clamp(0.0, i32::MAX as f64) as u64)
    }
    pub(crate) fn timer_kind(&self, id: u32, ms: f64, kind: u8, callback: Option<usize>) {
        if !self.active.get() {
            return;
        }
        let kind = match kind {
            1 => TimerKind::Interval,
            2 => TimerKind::Animation,
            3 => TimerKind::Task,
            4 => TimerKind::Idle,
            _ => TimerKind::Timeout,
        };
        self.hub.timers.borrow_mut().add(
            self.key,
            id,
            Self::timer_delay(ms),
            Instant::now(),
            TimerCallback { kind, index: callback },
            self.hub.action_timers.get(),
        );
    }
    pub(crate) fn untimer(&self, id: u32) {
        self.hub.timers.borrow_mut().remove(self.key, id);
    }
    fn top_site(&self) -> Url {
        let top = self.hub.host(0);
        let host = top.as_deref().unwrap_or(self);
        let origin = host.origin.borrow();
        let url = match &*origin {
            Origin::Tuple(origin) => origin.as_str(),
            Origin::Opaque(_) => "about:blank",
        };
        Url::parse(url).expect("top-level origin is a valid URL")
    }
    fn request(&self, method: String, url: Url, dest: &'static str) -> Request {
        Request {
            method,
            url,
            headers: Vec::new(),
            body: None,
            mode: Mode::Navigate,
            creds: Creds::Include,
            redirect: Redirect::Follow,
            origin: Some(self.origin()),
            top_site: Some(self.top_site()),
            referrer: Some(self.url.borrow().clone()),
            dest,
            timeout: Duration::from_secs(60),
        }
    }
    fn note_sent(&self, method: &str, url: &Url) {
        self.hub.note_sent(method, url, net::cookies::same_site_context(url, None, Some(&self.top_site())));
    }
    fn subresource(&self, res: &ResourceKey) -> Request {
        let mut req = self.request(
            "GET".into(),
            res.url.clone(),
            if res.kind == ResourceKind::Style { "style" } else { "script" },
        );
        (req.mode, req.creds) = match res.cross {
            None => (Mode::NoCors, Creds::Include),
            Some(false) => (Mode::Cors, Creds::SameOrigin),
            Some(true) => (Mode::Cors, Creds::Include),
        };
        req.timeout = SCRIPT_LIMIT;
        req
    }
    fn fetch_request(&self, opts: FetchOptions) -> Result<Request, String> {
        self.live()?;
        let url = resolve(&opts.url, &self.base())?;
        if url.scheme() == "file" && !self.can_read_file() {
            return Err("This document cannot access file URLs".into());
        }
        let mut req = self.request(opts.method, url, "empty");
        req.body = opts.body;
        req.headers = opts.headers;
        req.mode = match opts.mode.as_str() {
            "same-origin" => Mode::SameOrigin,
            "no-cors" => Mode::NoCors,
            "cors" | "" => Mode::Cors,
            _ => return Err("Invalid request mode".into()),
        };
        req.creds = match opts.creds.as_str() {
            "include" => Creds::Include,
            "omit" => Creds::Omit,
            "same-origin" | "" => Creds::SameOrigin,
            _ => return Err("Invalid credentials mode".into()),
        };
        req.redirect = match opts.redirect.as_str() {
            "manual" => Redirect::Manual,
            "error" => Redirect::Error,
            "follow" | "" => Redirect::Follow,
            _ => return Err("Invalid redirect mode".into()),
        };
        if let Some(referrer) = opts.referrer {
            if referrer.is_empty() {
                req.referrer = None;
            } else if referrer != "about:client" {
                req.referrer = self
                    .url
                    .borrow()
                    .join(&referrer)
                    .ok()
                    .filter(|url| Origin::at(url, self.key.epoch) == *self.origin.borrow());
            }
        }
        self.note_sent(&req.method, &req.url);
        Ok(req)
    }
    pub(crate) fn fetch(&self, opts: FetchOptions) -> Result<u32, String> {
        let keepalive = opts.keepalive;
        let req = self.fetch_request(opts)?;
        let id = self.hub.id();
        let metadata = req.method.capacity().saturating_add(req.url.as_str().len());
        if req.url.scheme() == "blob" {
            let budget = self.hub.task_budget.reserve(metadata).ok_or("Request queue limit exceeded")?;
            let blob = self.blob_snapshot(&req.url);
            self.enqueue(Task::BlobFetch(id, req.method, req.url, keepalive, blob, budget));
        } else {
            let bytes =
                req.headers.iter().fold(
                    metadata.saturating_add(req.body.as_ref().map_or(0, Vec::capacity)),
                    |bytes, (name, value)| bytes.saturating_add(name.capacity()).saturating_add(value.capacity()),
                );
            let budget = self.hub.task_budget.reserve(bytes).ok_or("Request queue limit exceeded")?;
            self.enqueue(Task::Fetch(id, req, keepalive, budget));
        }
        Ok(id)
    }
    pub(crate) fn abort(&self, id: u32) {
        self.enqueue(Task::Abort(id));
    }
    pub(crate) fn sync_fetch(&self, opts: FetchOptions) -> Result<(Head, Vec<u8>), String> {
        let mut req = self.fetch_request(opts)?;
        req.timeout = SCRIPT_LIMIT;
        self.fetch_now(req)
    }
    fn fetch_now(&self, mut req: Request) -> Result<(Head, Vec<u8>), String> {
        let began = Instant::now();
        let method = req.method.clone();
        let url = req.url.to_string();
        let end = self.hub.js_deadline.get().map_or(began + req.timeout, |deadline| deadline.min(began + req.timeout));
        req.timeout = end.saturating_duration_since(began);
        let result = if req.timeout.is_zero() {
            Err("JavaScript deadline exceeded".into())
        } else if matches!(req.url.scheme(), "http" | "https") {
            self.fetch_before(req, end)
        } else {
            loader::start_local(self, &req)
        };
        let (status, bytes) = result.as_ref().map_or((0, 0), |(head, bytes)| (head.status, bytes.len()));
        let ms = began.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.enqueue(Task::RequestLog(ReqLog { method, url, status, ms, bytes }));
        result
    }
    fn fetch_before(&self, req: Request, end: Instant) -> Result<(Head, Vec<u8>), String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        let abort = self.hub.profile.client.start(req, Box::new(move |chunk| tx.send(chunk).is_ok()));
        let mut head = None;
        let mut body = Vec::new();
        loop {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Chunk::Head(value)) => head = Some(value),
                Ok(Chunk::Data(bytes)) if body.is_empty() => body = bytes,
                Ok(Chunk::Data(bytes)) => body.extend(bytes),
                Ok(Chunk::End) => return head.map(|head| (head, body)).ok_or("Response has no headers".into()),
                Ok(Chunk::Error(error)) => return Err(error),
                Err(_) => {
                    abort.abort();
                    return Err("Request deadline exceeded".into());
                }
            }
            if Instant::now() >= end {
                abort.abort();
                return Err("Request deadline exceeded".into());
            }
        }
    }

    pub(crate) fn ws_open(&self, url: &str, protocols: Vec<String>) -> Result<u32, String> {
        self.live()?;
        let mut url = resolve(url, &self.base())?;
        match url.scheme() {
            "http" => {
                let _ = url.set_scheme("ws");
            }
            "https" => {
                let _ = url.set_scheme("wss");
            }
            "ws" | "wss" => {}
            _ => return Err("Invalid WebSocket URL scheme".into()),
        }
        if url.fragment().is_some() {
            return Err("WebSocket URL must not have a fragment".into());
        }
        let bytes =
            protocols.iter().fold(url.as_str().len(), |bytes, protocol| bytes.saturating_add(protocol.capacity()));
        let budget = self.hub.task_budget.reserve(bytes).ok_or("WebSocket open queue limit exceeded")?;
        let id = self.hub.id();
        if net::cookies::same_site_context(&url, None, Some(&self.top_site())) {
            self.hub.sent.borrow_mut().sockets.insert(id);
        }
        self.enqueue(Task::WsOpen(id, url, protocols, budget));
        Ok(id)
    }
    pub(crate) fn ws_send(&self, id: u32, payload: Result<String, Vec<u8>>) -> Result<(), String> {
        self.live()?;
        let budget = self
            .hub
            .task_budget
            .reserve(match &payload {
                Ok(text) => text.capacity(),
                Err(bytes) => bytes.capacity(),
            })
            .ok_or("WebSocket send queue limit exceeded")?;
        {
            let mut sent = self.hub.sent.borrow_mut();
            let slot = if sent.sockets.contains(&id) { &mut sent.same_site } else { &mut sent.elsewhere };
            slot.get_or_insert_with(|| "a WebSocket message".into());
        }
        self.enqueue(Task::WsSend(id, payload, budget));
        Ok(())
    }
    pub(crate) fn ws_close(&self, id: u32, code: u16, reason: String) {
        self.enqueue(Task::WsClose(id, code, reason));
    }
    pub(crate) fn store(&self, area: &str, op: &str, key: String, value: String) -> Result<Stored, &'static str> {
        if !self.active.get() {
            return Err("Document is no longer active");
        }
        let mut storage = self.hub.profile.storage.lock().unwrap_or_else(|e| e.into_inner());
        match (&*self.origin.borrow(), area) {
            (Origin::Tuple(origin), "local") => storage.apply(origin, op, key, value),
            (Origin::Tuple(origin), "session") => {
                storage.apply(&Storage::tab_key(self.hub.storage_tab, origin), op, key, value)
            }
            (Origin::Opaque(_), "local" | "session") => Err("SecurityError"),
            _ => Err("Invalid storage area"),
        }
    }
    pub(crate) fn cookie(&self) -> String {
        if !self.active.get() || !matches!(*self.origin.borrow(), Origin::Tuple(_)) {
            return String::new();
        }
        let url = self.url.borrow();
        let same_site =
            net::cookies::same_site_context(&url, Some(self.origin.borrow().serial()), Some(&self.top_site()));
        self.hub
            .profile
            .client
            .jar()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .document_cookie_for_context(&url, same_site)
    }
    pub(crate) fn set_cookie(&self, value: &str) {
        if !self.active.get() || !matches!(*self.origin.borrow(), Origin::Tuple(_)) {
            return;
        }
        let url = self.url.borrow();
        let same_site =
            net::cookies::same_site_context(&url, Some(self.origin.borrow().serial()), Some(&self.top_site()));
        self.hub.profile.client.jar().lock().unwrap_or_else(|e| e.into_inner()).set(&url, value, false, same_site);
    }
    pub(crate) fn nav(&self, mut nav: Nav, target: Option<String>, form: bool) -> Result<(), String> {
        self.live()?;
        if form && self.sandbox_allow & ALLOW_FORMS == 0 {
            return Err("Sandboxed form submission is not permitted".into());
        }
        let url = resolve(&nav.url, &self.base())?;
        if url.scheme() == "file" && !self.can_read_file() {
            return Err("This document cannot navigate to file URLs".into());
        }
        nav.url = url.into();
        nav.initiator = Some(self.key.frame);
        let target = target.as_deref().unwrap_or("");
        let frame = if target.eq_ignore_ascii_case("_top") {
            Some(0)
        } else if target.eq_ignore_ascii_case("_parent") {
            Some(self.parent.unwrap_or(self.key.frame))
        } else if target.is_empty() || target.eq_ignore_ascii_case("_self") {
            Some(self.key.frame)
        } else if target.eq_ignore_ascii_case("_blank") {
            None
        } else if let Some(id) = target.strip_prefix("frame:") {
            id.parse().ok()
        } else {
            self.named_frame(target)
        };
        if let Some(frame) = frame {
            if !self.can_target(frame) {
                return Err("Frame navigation is not permitted".into());
            }
            let budget = self
                .hub
                .task_budget
                .reserve(
                    nav.body
                        .as_ref()
                        .map_or(0, Vec::capacity)
                        .saturating_add(nav.url.capacity())
                        .saturating_add(nav.content_type.as_ref().map_or(0, String::capacity)),
                )
                .ok_or("Navigation queue limit exceeded")?;
            self.enqueue(Task::Nav(frame, nav, budget));
        } else {
            if self.sandbox_allow & ALLOW_POPUPS == 0 {
                return Err("Sandboxed popups are not permitted".into());
            }
            if self.hub.popup_count.get() < MAX_NOTICES && nav.url.len() <= 32 * 1024 {
                self.hub.popup_count.set(self.hub.popup_count.get() + 1);
                let id = self.hub.profile.popup_serial.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.enqueue(Task::Popup(Popup { id, url: nav.url, origin: self.origin(), top_site: self.top_site() }));
            } else {
                self.hub.popup_overflow.set(self.hub.popup_overflow.get().saturating_add(1));
            }
        }
        Ok(())
    }
    fn can_target(&self, frame: FrameId) -> bool {
        let Some(target) = self.hub.host(frame) else { return false };
        if frame == self.key.frame {
            return true;
        }
        if frame == 0 {
            let activated = self.hub.activation.get() == Some(self.key);
            let can_navigate =
                self.sandbox_allow & TOP_NAV != 0 || activated && self.sandbox_allow & ACTIVATED_NAV != 0;
            return can_navigate && (activated || *target.origin.borrow() == *self.origin.borrow());
        }
        if *target.origin.borrow() == *self.origin.borrow() {
            return true;
        }
        let mut current = target.parent;
        while let Some(id) = current {
            if id == self.key.frame {
                return true;
            }
            current = self.hub.host(id).and_then(|host| host.parent);
        }
        false
    }
    fn named_frame(&self, name: &str) -> Option<FrameId> {
        let dom = self.dom.borrow();
        self.hub.hosts.borrow().values().filter_map(Weak::upgrade).find_map(|host| {
            let owner = host.owner()?;
            (dom.attr(owner, "name") == Some(name)).then_some(host.key.frame)
        })
    }
    fn owner(&self) -> Option<NodeId> {
        self.owner
    }
    pub(crate) fn reload(&self) {
        self.enqueue(Task::Go(0));
    }
    pub(crate) fn hist_go(&self, delta: i32) {
        self.enqueue(Task::Go(delta));
    }
    pub(crate) fn hist_len(&self) -> usize {
        self.history.borrow().entries.len()
    }
    pub(crate) fn hist_state(&self) -> String {
        self.history.borrow().current().state.clone()
    }
    pub(crate) fn hist_push(&self, state: String, href: Option<String>, replace: bool) -> Result<(), String> {
        self.live()?;
        if state.len() > HISTORY_STATE_LIMIT {
            return Err("History state exceeds 2 MiB".into());
        }
        let url = href.as_deref().map_or_else(|| Ok(self.url.borrow().clone()), |href| resolve(href, &self.base()))?;
        let old = self.url.borrow();
        let allowed = if matches!(old.scheme(), "about" | "blob" | "data" | "file") {
            without_fragment(&url) == without_fragment(&old)
        } else {
            match &*self.origin.borrow() {
                Origin::Tuple(origin) => {
                    url.origin().ascii_serialization() == *origin
                        && url.username() == old.username()
                        && url.password() == old.password()
                }
                Origin::Opaque(_) => without_fragment(&url) == without_fragment(&old),
            }
        };
        if !allowed {
            return Err("History URL must share the document origin".into());
        }
        drop(old);
        let mut history = self.history.borrow_mut();
        let get = history.current().get;
        let blank = history.current().blank.clone();
        history.put(Entry { url: url.clone(), state, epoch: self.key.epoch, get, blank }, replace);
        drop(history);
        self.set_url(url);
        Ok(())
    }
    fn set_url(&self, url: Url) {
        self.dom.borrow_mut().set_document_url(self.doc, url.as_str());
        self.base_cache.borrow_mut().take();
        *self.url.borrow_mut() = url;
    }
    pub(crate) fn dialog(&self, kind: &str, message: &str) -> bool {
        if !self.active.get() || self.sandbox_allow & ALLOW_MODALS == 0 {
            return false;
        }
        let mut dialogs = self.hub.dialogs.borrow_mut();
        if dialogs.len() >= MAX_NOTICES {
            self.hub.dialog_overflow.set(self.hub.dialog_overflow.get().saturating_add(1));
            return false;
        }
        dialogs.push(format!("{kind}: {}", &message[..message.floor_char_boundary(32 * 1024)]));
        !self.hub.dismiss_dialogs.get() || !matches!(kind, "confirm" | "prompt")
    }
    pub(crate) fn window<'js>(&self, ctx: &Ctx<'js>, which: &Value<'js>) -> rquickjs::Result<Option<Object<'js>>> {
        if !self.active.get() {
            return Ok(None);
        }
        let frame = if let Some(name) = which.as_string() {
            match name.to_string()?.as_str() {
                "self" => Some(self.key.frame),
                "parent" => Some(self.parent.unwrap_or(self.key.frame)),
                "top" => Some(0),
                "opener" => None,
                name => name.strip_prefix("frame:").and_then(|id| id.parse().ok()),
            }
        } else if let Some(id) = which
            .as_number()
            .filter(|id| *id > 0.0 && *id <= u32::MAX as f64 && id.fract() == 0.0)
            .and_then(|id| NodeId::new(id as u32))
        {
            if self.dom.borrow().document_of(id) != Some(self.doc) {
                return Ok(None);
            }
            self.hub.hosts.borrow().values().filter_map(Weak::upgrade).find_map(|host| {
                (host.active.get() && host.owner == Some(id) && host.parent == Some(self.key.frame))
                    .then_some(host.key.frame)
            })
        } else {
            None
        };
        let Some(target) = frame.and_then(|frame| self.hub.host(frame)) else { return Ok(None) };
        let result = Object::new(ctx.clone())?;
        result.set("frame", target.key.frame)?;
        result.set("parent", target.parent.unwrap_or(target.key.frame))?;
        let same = target.key.frame == self.key.frame || *target.origin.borrow() == *self.origin.borrow();
        result.set("same", same)?;
        if same && let Some(raw) = target.context.get() {
            // Contexts belong to the same locked, tab-local runtime. Rebind the duplicated value to the caller.
            let global = unsafe { qjs::JS_GetGlobalObject(raw.as_ptr()) };
            let global = unsafe { Value::from_raw(ctx.clone(), global) };
            result.set("global", global)?;
        }
        Ok(Some(result))
    }
    pub(crate) fn post(
        &self,
        frame: FrameId,
        message: Vec<u8>,
        target_origin: String,
        ports: Vec<u32>,
    ) -> Result<bool, String> {
        let origin = self.origin();
        let target = match target_origin.as_str() {
            "*" => None,
            "/" => Some(self.origin.borrow().clone()),
            other => {
                let url = Url::parse(other).map_err(|_| "Invalid target origin")?;
                let origin = Origin::at(&url, self.key.epoch);
                if !matches!(origin, Origin::Tuple(_)) {
                    return Err("Invalid target origin".into());
                }
                Some(origin)
            }
        };
        let Some(host) =
            self.hub.host(frame).filter(|host| target.as_ref().is_none_or(|origin| origin == &*host.origin.borrow()))
        else {
            return Ok(false);
        };
        let budget = self
            .hub
            .message_budget
            .reserve(message.len().saturating_add(ports.len().saturating_mul(4)))
            .ok_or("Message queue limit exceeded")?;
        if !self.hub.offer_ports(self.key, host.key, &ports) {
            return Err("MessagePort route limit exceeded".into());
        }
        self.enqueue(Task::Post(host.key, message, origin, target, ports, budget));
        Ok(true)
    }
    pub(crate) fn port_relay(&self, frame: FrameId, token: u32, op: PortOp, ports: Vec<u32>) -> bool {
        if !self.active.get() {
            return false;
        }
        let Some(target) = self.hub.host(frame).map(|host| host.key) else {
            return false;
        };
        let mut routes = self.hub.port_routes.borrow_mut();
        let Some(route) = routes.get(&(target, token)).copied().filter(|route| route.peer == self.key) else {
            return false;
        };
        let size = match &op {
            PortOp::Send(wire) | PortOp::Deliver(wire) => wire.len(),
            _ if ports.is_empty() => 0,
            _ => return false,
        };
        let Some(budget) = self.hub.message_budget.reserve(size.saturating_add(ports.len().saturating_mul(4))) else {
            return false;
        };
        match op {
            PortOp::Adopt(local) => {
                if route.remote.is_some() || routes.contains_key(&(self.key, local)) || routes.len() >= MAX_PORT_ROUTES
                {
                    return false;
                }
                routes.insert((target, token), PortRoute { peer: self.key, remote: Some(local) });
                routes.insert((self.key, local), PortRoute { peer: target, remote: Some(token) });
            }
            PortOp::Close => {
                routes.remove(&(target, token));
                if let Some(local) = route.remote {
                    routes.remove(&(self.key, local));
                }
            }
            PortOp::Send(_) | PortOp::Deliver(_) if route.remote.is_none() => return false,
            _ => {}
        }
        drop(routes);
        if !self.hub.offer_ports(self.key, target, &ports) {
            return false;
        }
        self.enqueue(Task::Port(target, token, op, ports, budget));
        true
    }
    pub(crate) fn doc_write(&self, source: &str) -> Result<(), String> {
        self.live()?;
        if source.is_empty() {
            return Ok(());
        }
        let budget = self.hub.task_budget.reserve(source.len()).ok_or("Document write queue limit exceeded")?;
        if !self.opening.get()
            && let Some(parser) = self.parser.borrow_mut().as_mut()
        {
            parser.write(source);
            self.parser_writes.borrow_mut().push(budget);
        } else {
            self.enqueue(Task::Write(source.to_owned(), budget));
        }
        Ok(())
    }
    pub(crate) fn doc_open(&self) {
        if self.active.get() {
            self.opening.set(true);
            self.enqueue(Task::Open);
        }
    }
    pub(crate) fn doc_close(&self) {
        self.enqueue(Task::Close);
    }
    pub(crate) fn blob_put(&self, bytes: &[u8], mime: String) -> Result<String, String> {
        self.live()?;
        let budget = self
            .hub
            .payload_budget
            .reserve(bytes.len().saturating_add(mime.len()))
            .ok_or("Blob and download quota exceeded")?;
        let id = self.hub.next_blob.get();
        self.hub.next_blob.set(id.wrapping_add(1));
        let mut token = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut token)
            .map_err(|_| "Could not generate a blob URL")?;
        let token = u128::from_ne_bytes(token);
        let origin = self.origin.borrow().clone();
        let url = format!("blob:{}/{token:032x}-{id:x}", origin.serial());
        self.hub.blobs.borrow_mut().insert(
            url.clone(),
            Rc::new(Blob { owner: self.key, origin, bytes: bytes.to_vec(), mime, _budget: budget }),
        );
        Ok(url)
    }
    pub(crate) fn blob_del(&self, url: &str) {
        let mut blobs = self.hub.blobs.borrow_mut();
        if blobs.get(url).is_some_and(|blob| blob.origin == *self.origin.borrow()) {
            blobs.remove(url);
        }
    }
    fn blob_snapshot(&self, url: &Url) -> Option<Rc<Blob>> {
        let blobs = self.hub.blobs.borrow();
        let blob = blobs.get(without_fragment(url).as_str())?;
        (blob.origin == *self.origin.borrow()).then(|| blob.clone())
    }

    fn blob_bytes(&self, url: &Url) -> Option<(String, Vec<u8>)> {
        let blob = self.blob_snapshot(url)?;
        Some((blob.mime.clone(), blob.bytes.clone()))
    }
    pub(crate) fn download(&self, name: String, payload: Result<String, Vec<u8>>) -> Result<(), String> {
        self.live()?;
        if self.sandbox_allow & ALLOW_DOWNLOADS == 0 {
            return Err("Sandboxed downloads are not permitted".into());
        }
        const EXCEEDED: &str = "Blob and download quota exceeded";
        let origin = self.origin();
        let top_site = self.top_site();
        let metadata = name.len().saturating_add(origin.len()).saturating_add(top_site.as_str().len());
        let (url, data, budget) = match payload {
            Err(data) => {
                let budget =
                    self.hub.payload_budget.reserve(metadata.saturating_add(data.capacity())).ok_or(EXCEEDED)?;
                (None, Some(data), budget)
            }
            Ok(href) => {
                let url = resolve(&href, &self.base())?;
                let mut budget =
                    self.hub.payload_budget.reserve(metadata.saturating_add(url.as_str().len())).ok_or(EXCEEDED)?;
                let data = match url.scheme() {
                    "blob" => {
                        let blob = self.blob_snapshot(&url).ok_or("Blob URL is unavailable")?;
                        if !budget.grow(blob.bytes.len()) {
                            return Err(EXCEEDED.into());
                        }
                        Some(blob.bytes.clone())
                    }
                    "data" => {
                        if !budget.grow(url.as_str().len()) {
                            return Err(EXCEEDED.into());
                        }
                        Some(net::parse_data_url(url.as_str()).ok_or("Invalid data URL")?.1)
                    }
                    "file" => {
                        if !self.can_read_file() {
                            return Err("This document cannot access the file URL".into());
                        }
                        let path = url
                            .to_file_path()
                            .map_err(|_| "Invalid file URL")?
                            .canonicalize()
                            .map_err(|err| err.to_string())?;
                        if !self.allows_file_path(&path) {
                            return Err("This document cannot access the file URL".into());
                        }
                        None
                    }
                    _ => None,
                };
                (Some(url.into()), data, budget)
            }
        };
        self.enqueue(Task::Download(Download { name, url, data, origin, top_site, _budget: budget }));
        Ok(())
    }
}

fn without_fragment(url: &Url) -> Url {
    let mut out = url.clone();
    out.set_fragment(None);
    out
}

impl Host for FrameHost {
    fn dom_event(&self, event: HostEvent) {
        if !self.active.get() {
            return;
        }
        match event {
            HostEvent::Script(id) => {
                let Some(draft) = self.script_draft(id) else { return };
                if draft.kind == Some(ResourceKind::Script)
                    && !draft.external
                    && let Some(raw) = self.context.get()
                {
                    if self.stack.borrow().len() >= 64 {
                        self.log("error", "Dynamic script nesting limit exceeded");
                        return;
                    }
                    // DOM host events are invoked from the currently locked QuickJS runtime.
                    let ctx = unsafe { Ctx::from_raw(raw) };
                    self.inline(&ctx, id, &draft.source);
                } else {
                    let asynchronous = draft.asynchronous
                        || self.context.get().is_none_or(|raw| {
                            let ctx = unsafe { Ctx::from_raw(raw) };
                            js::hooks_in(&ctx)
                                .and_then(|h| h.get::<_, Function>("scriptAsync").ok())
                                .and_then(|f| f.call::<_, bool>((id.get(),)).ok())
                                .unwrap_or(true)
                        });
                    self.enqueue(Task::Script(draft, asynchronous));
                }
            }
            HostEvent::Link(id) => self.enqueue(Task::Link(id)),
            HostEvent::Frame(id) => {
                self.stage_iframe(id);
                self.enqueue(Task::Frame(id));
            }
        }
    }
    fn module_source(&self, url: &str, referrer: &str) -> Result<String, String> {
        self.live()?;
        let url = Url::parse(url).map_err(|e| e.to_string())?;
        let json = js::loading_json_module();
        if !json {
            let key = without_fragment(&url);
            if let Some(source) = self.sources.borrow_mut().remove(&key) {
                self.consumed_modules.borrow_mut().insert(key);
                return source.map(Rc::unwrap_or_clone);
            }
            let flight = self.module_flights.borrow().get(&key).cloned();
            if let Some(flight) = flight {
                let now = Instant::now();
                let end = self.hub.js_deadline.get().unwrap_or(now + SCRIPT_LIMIT).min(now + SCRIPT_LIMIT);
                flight.abort.promote();
                flight.promoted.set(true);
                let (base, text) = flight.body.borrow_mut().wait(&flight.input, end)?;
                if base != url {
                    self.module_bases.borrow_mut().insert(url, base);
                }
                self.consumed_modules.borrow_mut().insert(key);
                return Ok(Rc::unwrap_or_clone(text));
            }
        }
        let mut request = self.subresource(&ResourceKey::new(url.clone(), ResourceKind::Module, None));
        if let Ok(referrer) = Url::parse(referrer) {
            request.referrer = Some(referrer);
        }
        let (head, body) = self.fetch_now(request)?;
        if head.url != url {
            self.module_bases.borrow_mut().insert(url, head.url.clone());
        }
        module_text(&head, body, json)
    }
    fn resolve_module(&self, spec: &str, base: &str) -> Result<String, String> {
        let base = Url::parse(base).unwrap_or_else(|_| self.base());
        let aliases = self.module_bases.borrow();
        let redirected = aliases.get(&base).unwrap_or(&base);
        self.modules.borrow().resolve(spec, redirected).map(Into::into)
    }
    fn log(&self, level: &str, text: &str) {
        self.hub.log(level, text);
    }
    fn any(self: Rc<Self>) -> Rc<dyn Any> {
        self
    }
}

impl FrameHost {
    fn iframe_spec(&self, owner: NodeId) -> Option<Iframe> {
        let dom = self.dom.borrow();
        (dom.is_html(owner, "iframe") && dom.connected(owner) && dom.document_of(owner) == Some(self.doc)).then(|| {
            Iframe {
                src: dom.attr(owner, "src").map(str::to_owned),
                srcdoc: dom.attr(owner, "srcdoc").map(str::to_owned),
                sandbox: dom.attr(owner, "sandbox").map(str::to_owned),
            }
        })
    }

    fn iframe_target(&self, id: FrameId, owner: NodeId, attrs: Iframe) -> Target {
        let scripts = self.scripts && permits(attrs.sandbox.as_deref(), "allow-scripts");
        let sandbox_origin = self.sandbox_origin || !permits(attrs.sandbox.as_deref(), "allow-same-origin");
        Target { id, parent: Some(self.key.frame), owner: Some(owner), attrs: Some(attrs), scripts, sandbox_origin }
    }

    fn stage_iframe(&self, owner: NodeId) {
        let Some(attrs) = self.iframe_spec(owner) else { return };
        if self
            .hub
            .hosts
            .borrow()
            .values()
            .filter_map(Weak::upgrade)
            .any(|host| host.active.get() && host.owner == Some(owner))
        {
            return;
        }
        let Some(locked) = self.context.get() else { return };
        let Some(js) = self.hub.js.borrow().upgrade() else { return };
        let Some(id) = self.hub.iframe_id(self) else { return };
        let target = self.iframe_target(id, owner, attrs);
        let blank = Url::parse("about:blank").expect("valid about:blank URL");
        let mut frame = self.hub.build_frame(target, blank, None, None, None);
        let doc = frame.host.doc;
        append_blank_tree(&mut self.dom.borrow_mut(), doc);
        // The DOM callback already holds the lock for this tab's runtime.
        let ctx = unsafe { Ctx::from_raw(locked) };
        match js.realm_for_document_in(
            &ctx,
            frame.host.clone(),
            self.dom.clone(),
            self.hub.style.clone(),
            self.hub.sel.clone(),
            doc,
        ) {
            Ok(realm) => {
                frame.realm = Some(realm);
                frame.loading = Loading { kind: Content::Html, ended: true, parsed: true, ..Loading::default() };
                frame.status = 200;
                frame.provisional = true;
                self.hub.provisional.borrow_mut().insert(owner, frame);
            }
            Err(err) => {
                frame.host.active.set(false);
                self.hub.hosts.borrow_mut().remove(&id);
                self.dom.borrow_mut().drop_document(doc);
                self.log("error", &err);
            }
        }
    }

    fn script_draft(&self, id: NodeId) -> Option<DraftScript> {
        if !self.scripts || self.started.borrow().contains(&id) {
            return None;
        }
        let dom = self.dom.borrow();
        if !dom.is_html(id, "script") || dom.document_of(id) != Some(self.doc) || !dom.connected(id) {
            return None;
        }
        let kind = dom.attr(id, "type").map_or_else(
            || {
                let lang = dom.attr(id, "language").unwrap_or("");
                if lang.trim().is_empty() {
                    Some(ResourceKind::Script)
                } else {
                    loader::script_kind(&format!("text/{lang}"))
                }
            },
            loader::script_kind,
        );
        let import_map = dom.attr(id, "type").is_some_and(|v| v.trim().eq_ignore_ascii_case("importmap"));
        if !import_map && (kind.is_none() || kind == Some(ResourceKind::Script) && dom.attr(id, "nomodule").is_some()) {
            return None;
        }
        let source = dom.attr(id, "src");
        let external = source.is_some();
        let cross = dom.attr(id, "crossorigin").map(|v| v.eq_ignore_ascii_case("use-credentials"));
        let asynchronous = dom.attr(id, "async").is_some();
        let defer = dom.attr(id, "defer").is_some();
        let source = source.map_or_else(|| dom.text_content(id), str::to_owned);
        drop(dom);
        if !external && source.is_empty() {
            return None;
        }
        self.started.borrow_mut().insert(id);
        let base =
            if kind == Some(ResourceKind::Script) && !external { self.url.borrow().clone() } else { self.base() };
        Some(DraftScript { id, kind, base, cross, source, external, asynchronous, defer })
    }

    fn inline(&self, ctx: &Ctx<'_>, id: NodeId, src: &str) {
        let hooks = js::hooks_in(ctx);
        let current = hooks.as_ref().and_then(|h| h.get::<_, Function>("current").ok());
        let saved = self.stack.borrow().last().copied().flatten();
        self.stack.borrow_mut().push(Some(id));
        if let Some(current) = &current {
            let _ = current.call::<_, ()>((id.get(),));
        }
        let url = self.loc();
        let failure = match js::eval_script_in(ctx, src, &url) {
            Ok(()) => None,
            Err(err) => Some(js::format_error(ctx, err)),
        };
        self.stack.borrow_mut().pop();
        if let Some(current) = &current {
            let _ = current.call::<_, ()>((saved.map_or(0, NodeId::get),));
        }
        if let Some(error) = failure {
            self.log("error", &error);
            if let Some(handler) = hooks.and_then(|h| h.get::<_, Function>("error").ok()) {
                let _ = handler.call::<_, ()>((&*error, &*url, 0));
            }
        }
    }
}

fn module_text(head: &Head, bytes: Vec<u8>, json: bool) -> Result<String, String> {
    if !(200..300).contains(&head.status) {
        return Err(format!("HTTP {}: {}", head.status, head.url));
    }
    let mime =
        header(&head.headers, "content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let valid = if json {
        mime == "application/json" || mime == "text/json" || mime.ends_with("+json")
    } else {
        mime.is_empty() || loader::script_kind(&mime) == Some(ResourceKind::Script)
    };
    if !valid {
        return Err(format!("Invalid module MIME type: {mime}"));
    }
    Ok(net::decode_text_owned(bytes, Some("text/javascript; charset=utf-8"), false))
}

fn time_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64() * 1000.0
}

enum Task {
    Nav(FrameId, Nav, Lease),
    Popup(Popup),
    Go(i32),
    Post(Key, Vec<u8>, String, Option<Origin>, Vec<u32>, Lease),
    Port(Key, u32, PortOp, Vec<u32>, Lease),
    PortClosed(u32, FrameId),
    Fetch(u32, Request, bool, Lease),
    BlobFetch(u32, String, Url, bool, Option<Rc<Blob>>, Lease),
    DeliverBlob(u32, Url, Option<Rc<Blob>>),
    Abort(u32),
    WsOpen(u32, Url, Vec<String>, Lease),
    WsSend(u32, Result<String, Vec<u8>>, Lease),
    WsClose(u32, u16, String),
    Script(DraftScript, bool),
    Link(NodeId),
    Frame(NodeId),
    Write(String, Lease),
    Open,
    Close,
    Download(Download),
    RequestLog(ReqLog),
    Worker(worker::Op),
}
impl Task {
    fn persists(&self) -> bool {
        matches!(self, Self::Popup(_) | Self::Download(_) | Self::Post(..) | Self::RequestLog(_))
    }
}

enum Purpose {
    Document,
    Resource(ResourceKey, Option<Head>, Vec<u8>),
    Fetch { opaque: bool, keepalive: bool, stream: bool },
}

struct Pending {
    frame: Key,
    abort: Option<Abort>,
    module: Option<Rc<ModuleFlight>>,
    purpose: Purpose,
    render_blocking: bool,
    log: ReqLog,
    began: Instant,
}
impl Pending {
    fn abort_handle(&self) -> Option<&Abort> {
        self.abort.as_ref().or_else(|| self.module.as_ref().map(|flight| &flight.abort))
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        if !matches!(self.purpose, Purpose::Fetch { keepalive: true, .. })
            && let Some(abort) = self.abort_handle()
        {
            abort.abort();
        }
    }
}

type ModuleReply = Result<(Url, Rc<String>), String>;

#[derive(Default)]
struct ModuleBody {
    head: Option<Head>,
    body: Vec<u8>,
    status: u16,
    bytes: usize,
    reply: Option<ModuleReply>,
}

impl ModuleBody {
    fn push(&mut self, chunk: Chunk) {
        match chunk {
            Chunk::Head(head) => {
                self.status = head.status;
                self.head = Some(head);
            }
            Chunk::Data(bytes) => {
                self.bytes = self.bytes.saturating_add(bytes.len());
                if self.body.is_empty() {
                    self.body = bytes;
                } else {
                    self.body.extend_from_slice(&bytes);
                }
            }
            Chunk::End => {
                let body = std::mem::take(&mut self.body);
                self.reply = Some(
                    self.head
                        .take()
                        .ok_or_else(|| "Response has no headers".into())
                        .and_then(|head| module_text(&head, body, false).map(|text| (head.url, Rc::new(text)))),
                );
            }
            Chunk::Error(error) => {
                self.head = None;
                self.body = Vec::new();
                self.reply = Some(Err(error));
            }
        }
    }
}

struct ModuleFlight {
    input: Receiver<Chunk>,
    abort: Abort,
    promoted: Cell<bool>,
    body: RefCell<ModuleBody>,
}

impl ModuleBody {
    fn wait(&mut self, input: &Receiver<Chunk>, end: Instant) -> ModuleReply {
        while self.reply.is_none() {
            let chunk = input
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .map_err(|_| "Request deadline exceeded".to_owned())?;
            self.push(chunk);
        }
        self.reply.as_ref().expect("checked reply").clone()
    }
}

enum Resource {
    Waiting,
    Ready { text: Rc<String>, base: Url, arrived: u64, opaque: bool, imports: Vec<std::ops::Range<usize>> },
    CompiledModule { base: Url, arrived: u64 },
    Failed(String),
}

struct DraftScript {
    id: NodeId,
    kind: Option<ResourceKind>,
    base: Url,
    cross: Option<bool>,
    source: String,
    external: bool,
    asynchronous: bool,
    defer: bool,
}

struct Script {
    id: NodeId,
    kind: ResourceKind,
    input: Result<ScriptInput, String>,
    external: bool,
}
enum ScriptInput {
    Inline(Rc<String>, Url, Vec<std::ops::Range<usize>>),
    External(ResourceKey),
}

#[derive(Clone, PartialEq)]
enum Sheet {
    Inline(String, String),
    External(ResourceKey, String),
    Invalid,
}
#[derive(Clone, PartialEq)]
struct Iframe {
    src: Option<String>,
    srcdoc: Option<String>,
    sandbox: Option<String>,
}

struct Loading {
    kind: Content,
    decode: Decoder,
    scanner: Option<Scanner>,
    prebase: Option<Url>,
    ended: bool,
    parsed: bool,
    interactive: bool,
    dcl: bool,
    complete: bool,
    blocked: Option<Script>,
    defer: VecDeque<Script>,
    ordered: VecDeque<Script>,
    asynchronous: Vec<Script>,
    awaiting_modules: Vec<(NodeId, Url)>,
    text: Option<(NodeId, String)>,
    binary: Vec<u8>,
    binary_budget: Option<Lease>,
    initiator: Option<(String, Url)>,
}
#[derive(Clone, Copy, PartialEq)]
enum Content {
    Undecided,
    Html,
    Text,
    Binary,
}
impl Default for Loading {
    fn default() -> Self {
        Self {
            kind: Content::Undecided,
            decode: Decoder::default(),
            scanner: None,
            prebase: None,
            ended: false,
            parsed: false,
            interactive: false,
            dcl: false,
            complete: false,
            blocked: None,
            defer: VecDeque::new(),
            ordered: VecDeque::new(),
            asynchronous: Vec::new(),
            awaiting_modules: Vec::new(),
            text: None,
            binary: Vec::new(),
            binary_budget: None,
            initiator: None,
        }
    }
}

struct Frame {
    host: Rc<FrameHost>,
    realm: Option<Realm>,
    loading: Loading,
    frame_attr: Option<Iframe>,
    resources: HashMap<ResourceKey, Resource>,
    speculative: HashMap<ResourceKey, (u32, Lease)>,
    script_users: HashMap<ResourceKey, usize>,
    sheets: HashMap<NodeId, (Sheet, bool)>,
    images: HashMap<NodeId, (u64, bool)>,
    sockets: HashMap<u32, WsHandle>,
    status: u16,
    content_type: String,
    assets_at: Option<u64>,
    restore_state: bool,
    modules_started: bool,
    provisional: bool,
}

type QueuedCommand = (bool, Box<dyn FnOnce(&mut Page) + Send>);

pub struct Page {
    frames: BTreeMap<FrameId, Frame>,
    workers: Option<Box<worker::Workers>>,
    hub: Rc<Hub>,
    dom: SharedDom,
    style: Rc<RefCell<Style>>,
    sel: Rc<RefCell<SelectorCache>>,
    js: Option<Rc<Js>>,
    rx: Receiver<Event>,
    pending: HashMap<u32, Pending>,
    logs: VecDeque<ReqLog>,
    downloads: Vec<Download>,
    popups: Vec<Popup>,
    navigation_popup: Option<Popup>,
    commands: VecDeque<QueuedCommand>,
    resources_arrived: u64,
    auto_navigations: HashMap<FrameId, (Instant, u8)>,
    navigation: u64,
    loaded: (Url, bool),
    settled_nav: u64,
    command_deadline: Option<Instant>,
    collect_after_nav: bool,
    trim_after_navigation: bool,
    canceled: Option<Arc<std::sync::atomic::AtomicBool>>,
    last_cmd: Instant,
    frozen: bool,
    disconnected: bool,
}

struct Target {
    id: FrameId,
    parent: Option<FrameId>,
    owner: Option<NodeId>,
    attrs: Option<Iframe>,
    scripts: bool,
    sandbox_origin: bool,
}

impl Page {
    pub fn new(profile: Arc<Profile>, tx: Sender<Event>, rx: Receiver<Event>) -> Self {
        let dom = Rc::new(RefCell::new(Dom::new()));
        let style = Rc::new(RefCell::new(Style::new()));
        let sel = Rc::new(RefCell::new(SelectorCache::new()));
        let storage_tab = profile.tab_serial.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let hub = Rc::new(Hub {
            profile,
            tx,
            hosts: RefCell::default(),
            tasks: RefCell::default(),
            timers: RefCell::default(),
            dom: dom.clone(),
            style: style.clone(),
            sel: sel.clone(),
            js: RefCell::new(Weak::new()),
            provisional: RefCell::default(),
            port_routes: RefCell::default(),
            next_frame: Cell::new(1),
            epoch: Cell::new(0),
            payload_budget: Quota::new(256, 128 * 1024 * 1024),
            message_budget: Quota::new(1024, 64 * 1024 * 1024),
            task_budget: Quota::new(1024, TASK_QUEUE_BYTES),
            inbound_budget: Arc::default(),
            speculative_budget: Quota::new(MAX_SPECULATIVE, SPECULATIVE_BYTES),
            popup_count: Cell::new(0),
            popup_overflow: Cell::new(0),
            dialog_overflow: Cell::new(0),
            dismiss_dialogs: Cell::new(false),
            socket_count: Arc::default(),
            activation: Cell::new(None),
            action_timers: Cell::new(None),
            logs: RefCell::default(),
            dialogs: RefCell::default(),
            sent: RefCell::default(),
            blobs: RefCell::default(),
            storage_tab,
            next: Cell::new(1),
            next_blob: Cell::new(0),
            js_deadline: Cell::new(None),
        });
        let mut page = Self {
            frames: BTreeMap::new(),
            workers: None,
            hub,
            dom,
            style,
            sel,
            js: None,
            rx,
            pending: HashMap::new(),
            logs: VecDeque::new(),
            downloads: Vec::new(),
            popups: Vec::new(),
            navigation_popup: None,
            commands: VecDeque::new(),
            resources_arrived: 0,
            auto_navigations: HashMap::new(),
            navigation: 0,
            loaded: (Url::parse("about:blank").expect("valid about:blank URL"), true),
            settled_nav: 0,
            command_deadline: None,
            collect_after_nav: false,
            trim_after_navigation: false,
            canceled: None,
            last_cmd: Instant::now(),
            frozen: false,
            disconnected: false,
        };
        let blank = Url::parse("about:blank").expect("valid about:blank URL");
        page.add_frame(
            Target { id: 0, parent: None, owner: None, attrs: None, scripts: true, sandbox_origin: false },
            blank,
            None,
            None,
            None,
        );
        page.finish_blank();
        page
    }

    fn finish_blank(&mut self) {
        let frame = self.frames.get_mut(&0).expect("top-level frame");
        let mut dom = self.dom.borrow_mut();
        append_blank_tree(&mut dom, frame.host.doc);
        frame.content_type = "text/html; charset=utf-8".into();
        if let Some(data) = dom.document_data_mut(frame.host.doc) {
            data.content_type = frame.content_type.clone();
        }
        frame.loading = Loading {
            kind: Content::Html,
            ended: true,
            parsed: true,
            interactive: true,
            dcl: true,
            complete: true,
            ..Default::default()
        };
        frame.status = 200;
    }

    pub(crate) fn set_canceled(&mut self, canceled: Arc<std::sync::atomic::AtomicBool>) {
        if let Some(js) = &self.js {
            js.set_canceled(canceled.clone());
        }
        self.canceled = Some(canceled);
    }

    fn canceled(&self) -> bool {
        self.canceled.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
    }

    pub fn navigate(&mut self, nav: Nav) -> Result<(), String> {
        self.auto_navigations.remove(&0);
        self.start_navigation(0, nav, None, None)
    }
    pub fn navigate_popup(&mut self, nav: Nav) -> Result<(), String> {
        self.follow_popup(nav, None)
    }

    pub fn navigate_popup_id(&mut self, nav: Nav, id: u64) -> Result<(), String> {
        self.follow_popup(nav, Some(id))
    }

    fn follow_popup(&mut self, nav: Nav, id: Option<u64>) -> Result<(), String> {
        let url = loader::cli_url(&nav.url)?;
        self.navigation_popup = self.hub.profile.popup(&url, id);
        if id.is_some() && self.navigation_popup.is_none() {
            return Err("Popup reference expired or does not match the URL".into());
        }
        let result = self.navigate(nav);
        self.navigation_popup = None;
        result
    }

    pub fn dom(&self) -> Ref<'_, Dom> {
        self.dom.borrow()
    }
    pub fn dom_mut(&self) -> RefMut<'_, Dom> {
        self.dom.borrow_mut()
    }
    pub fn shared(&self) -> (&SharedDom, &Rc<RefCell<Style>>, &Rc<RefCell<SelectorCache>>) {
        (&self.dom, &self.style, &self.sel)
    }
    pub fn doc(&self) -> NodeId {
        self.frames[&0].host.doc
    }
    pub fn url(&self) -> String {
        self.frames[&0].host.loc()
    }
    pub(crate) fn url_ref(&self) -> Ref<'_, Url> {
        self.frames[&0].host.url.borrow()
    }
    pub fn url_view(&self) -> Ref<'_, str> {
        Ref::map(self.url_ref(), Url::as_str)
    }
    pub fn title(&self) -> String {
        self.dom.borrow().title(self.doc())
    }
    pub fn status(&self) -> u16 {
        self.frames[&0].status
    }
    pub fn frame_doc(&self, iframe: NodeId) -> Option<NodeId> {
        self.frames.values().find_map(|frame| {
            (frame.host.owner == Some(iframe) && self.dom.borrow().connected(iframe)).then_some(frame.host.doc)
        })
    }
    pub(crate) fn frame_owner(&self, doc: NodeId) -> Option<NodeId> {
        self.frames.values().find(|frame| frame.host.doc == doc)?.host.owner
    }

    pub fn frame_origin(&self, doc: NodeId) -> Option<(bool, String)> {
        let host = &self.frames.values().find(|frame| frame.host.doc == doc)?.host;
        let top = &self.frames.get(&0)?.host;
        Some((*host.origin.borrow() == *top.origin.borrow(), host.origin()))
    }
    pub fn nav_count(&self) -> u64 {
        self.navigation
    }
    /// The address the document came from, and whether opening that address gives the same document.
    pub(crate) fn loaded(&self) -> (String, bool) {
        (self.loaded.0.to_string(), self.loaded.1)
    }
    /// The first request since `forget_sent` that may have changed something: on this site, and on another one.
    pub(crate) fn sent(&self) -> (Option<String>, Option<String>) {
        let sent = self.hub.sent.borrow();
        (sent.same_site.clone(), sent.elsewhere.clone())
    }
    pub(crate) fn forget_sent(&self) {
        let mut sent = self.hub.sent.borrow_mut();
        (sent.same_site, sent.elsewhere) = (None, None);
    }
    pub fn take_log(&mut self) -> Vec<(String, String)> {
        self.hub.logs.borrow_mut().drain(..).collect()
    }
    pub(crate) fn with_dismissed_dialogs<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        struct Restore(Rc<Hub>, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                self.0.dismiss_dialogs.set(self.1);
            }
        }
        let _restore = Restore(self.hub.clone(), self.hub.dismiss_dialogs.replace(true));
        run(self)
    }

    pub fn take_dialogs(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.hub.dialogs.borrow_mut())
    }
    pub fn take_popups(&mut self) -> Vec<Popup> {
        self.hub.popup_count.set(self.hub.popup_count.get() - self.popups.len());
        std::mem::take(&mut self.popups)
    }
    pub fn take_notice_overflow(&mut self) -> (usize, usize) {
        (self.hub.dialog_overflow.replace(0), self.hub.popup_overflow.replace(0))
    }
    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }
    pub fn requests(&self) -> impl Iterator<Item = &ReqLog> {
        self.logs.iter().rev()
    }

    pub fn mark_clickables(&mut self) {
        let end = self.script_deadline().min(Instant::now() + IDLE_SLICE);
        for &id in self.frames.keys() {
            if Instant::now() >= end {
                break;
            }
            let _ = self.hook_inspect(id, "markClickables", &[], end);
        }
    }
    pub fn is_modal(&self, node: NodeId) -> bool {
        let doc = self.dom.borrow().document_of(node);
        self.frames.iter().find(|(_, frame)| Some(frame.host.doc) == doc)
            .is_some_and(|(&id, _)| matches!(self.hook_inspect(id, "modalDialog", &[], Instant::now() + IDLE_SLICE), Ok(Ret::Num(modal)) if modal == node.get() as f64))
    }
    pub fn modal_dialogs(&self) -> Vec<(NodeId, NodeId)> {
        let end = Instant::now() + IDLE_SLICE;
        self.frames
            .iter()
            .take_while(|_| Instant::now() < end)
            .filter_map(|(&id, frame)| {
                if let Ok(Ret::Num(node)) = self.hook_inspect(id, "modalDialog", &[], end) {
                    NodeId::new(node as u32).map(|node| (frame.host.doc, node))
                } else {
                    None
                }
            })
            .collect()
    }

    fn add_frame(
        &mut self,
        target: Target,
        url: Url,
        initiator: Option<Rc<FrameHost>>,
        previous: Option<History>,
        blob_origin: Option<Origin>,
    ) {
        let frame = self.hub.build_frame(target, url, initiator, previous, blob_origin);
        self.frames.insert(frame.host.key.frame, frame);
    }
}

impl Hub {
    fn build_frame(
        self: &Rc<Self>,
        target: Target,
        url: Url,
        initiator: Option<Rc<FrameHost>>,
        previous: Option<History>,
        blob_origin: Option<Origin>,
    ) -> Frame {
        let epoch = self.epoch.get().wrapping_add(1);
        self.epoch.set(epoch);
        let parent = target.parent.and_then(|id| self.host(id));
        let srcdoc = is_srcdoc(&url);
        let origin_from = if srcdoc { parent.as_ref() } else { initiator.as_ref().or(parent.as_ref()) };
        let inherits = srcdoc || is_blank(&url);
        let mut history = previous.unwrap_or_else(|| History::new(url.clone(), epoch));
        let saved = history.current().blank.as_ref().filter(|_| is_blank(&url));
        let origin = if target.sandbox_origin {
            saved
                .and_then(|saved| match &saved.origin {
                    Origin::Opaque(_) => Some(saved.origin.clone()),
                    _ => None,
                })
                .unwrap_or(Origin::Opaque(epoch))
        } else if let Some(saved) = saved {
            saved.origin.clone()
        } else if inherits {
            origin_from.map_or(Origin::Opaque(epoch), |host| host.origin.borrow().clone())
        } else if url.scheme() == "blob" {
            blob_origin.unwrap_or(Origin::Opaque(epoch))
        } else {
            Origin::at(&url, epoch)
        };
        let base_fallback = if let Some(saved) = saved {
            saved.base.clone()
        } else if inherits {
            origin_from.map(|host| host.base())
        } else {
            None
        };
        let inherited_network = saved.map_or_else(
            || inherits && origin_from.is_some_and(|host| !host.can_read_file()),
            |saved| saved.inherited_network,
        );
        if is_blank(&url) && saved.is_none() {
            history.entries[history.position].blank =
                Some(BlankContext { origin: origin.clone(), base: base_fallback.clone(), inherited_network });
        }
        let referrer = origin_from
            .map(|host| {
                let mut url = without_fragment(&host.url.borrow());
                let _ = url.set_username("");
                let _ = url.set_password(None);
                url.into()
            })
            .unwrap_or_default();
        let doc = {
            let mut dom = self.dom.borrow_mut();
            let doc = dom.new_document(url.as_str());
            if target.id == 0 {
                dom.set_top_document(doc);
            }
            doc
        };
        let key = Key { frame: target.id, epoch };
        let sandbox = target.attrs.as_ref().and_then(|attrs| attrs.sandbox.as_deref());
        let sandbox_allow = parent.as_ref().map_or(u8::MAX, |host| host.sandbox_allow) & sandbox_permissions(sandbox);
        let host = Rc::new(FrameHost {
            key,
            parent: target.parent,
            owner: target.owner,
            doc,
            dom: self.dom.clone(),
            hub: self.clone(),
            active: Cell::new(true),
            context: Cell::new(None),
            url: RefCell::new(url),
            origin: RefCell::new(origin),
            base_fallback,
            base_cache: RefCell::default(),
            referrer,
            charset: Cell::new("UTF-8"),
            modified: RefCell::default(),
            inherited_network,
            sandbox_origin: target.sandbox_origin,
            sandbox_allow,
            scripts: target.scripts,
            parser: RefCell::default(),
            parser_writes: RefCell::default(),
            writing: Cell::new(false),
            opening: Cell::new(false),
            started: RefCell::default(),
            stack: RefCell::default(),
            modules: RefCell::default(),
            sources: RefCell::default(),
            module_flights: RefCell::default(),
            consumed_modules: RefCell::default(),
            module_bases: RefCell::default(),
            history: RefCell::new(history),
            when: Instant::now(),
            epoch_ms: time_ms(),
        });
        self.hosts.borrow_mut().insert(target.id, Rc::downgrade(&host));
        Frame {
            host,
            realm: None,
            loading: Loading::default(),
            frame_attr: target.attrs,
            resources: HashMap::new(),
            speculative: HashMap::new(),
            script_users: HashMap::new(),
            sheets: HashMap::new(),
            images: HashMap::new(),
            sockets: HashMap::new(),
            status: 0,
            content_type: String::new(),
            assets_at: None,
            restore_state: false,
            modules_started: false,
            provisional: false,
        }
    }
}

impl Page {
    fn set_js_deadline(&self, deadline: Option<Instant>) {
        self.hub.js_deadline.set(deadline);
        if let Some(js) = &self.js {
            js.set_deadline(deadline);
        }
    }

    fn script_deadline(&self) -> Instant {
        let script = Instant::now() + SCRIPT_LIMIT;
        self.command_deadline.map_or(script, |command| script.min(command))
    }

    fn hook(&self, id: FrameId, name: &str, args: &[Arg<'_>]) -> Result<Ret, String> {
        self.hook_before(id, name, args, self.script_deadline())
    }

    fn hook_before(&self, id: FrameId, name: &str, args: &[Arg<'_>], end: Instant) -> Result<Ret, String> {
        let realm = if worker::is_id(id) {
            self.worker_realm(id)
        } else {
            self.frames.get(&id).filter(|frame| frame.host.scripts).and_then(|frame| frame.realm.as_ref())
        };
        let Some(realm) = realm else { return Ok(Ret::Undefined) };
        let end = end.min(self.script_deadline());
        if Instant::now() >= end {
            return Err("JavaScript deadline exceeded".into());
        }
        self.set_js_deadline(Some(end));
        let result = realm.hook(name, args);
        self.set_js_deadline(None);
        if let Err(error) = &result {
            self.hub.log("error", error);
        }
        result
    }
    fn hook_inspect(&self, id: FrameId, name: &str, args: &[Arg<'_>], end: Instant) -> Result<Ret, String> {
        let Some(realm) =
            self.frames.get(&id).filter(|frame| frame.host.scripts).and_then(|frame| frame.realm.as_ref())
        else {
            return Ok(Ret::Undefined);
        };
        self.set_js_deadline(Some(end.min(self.script_deadline())));
        let result = realm.hook_inspect(name, args);
        self.set_js_deadline(None);
        result
    }

    fn command_expired(&self) -> bool {
        self.canceled() || self.command_deadline.is_some_and(|end| Instant::now() >= end)
    }

    fn fire(&self, id: FrameId, node: Option<NodeId>, event: &str, bubbles: bool) {
        let opts = if bubbles { json!({"bubbles":true}) } else { json!({}) };
        let _ = self.hook(id, "fire", &[Arg::Node(node), Arg::Str(event), Arg::Json(&opts)]);
    }
    fn initial_realm(&mut self) {
        let frame = &self.frames[&0];
        if frame.realm.is_none() && frame.loading.complete && is_blank(&frame.host.url.borrow()) {
            self.realm(0);
            let _ = self.hook(0, "ready", &[Arg::Str("complete")]);
        }
    }

    fn realm(&mut self, id: FrameId) {
        let Some(frame) = self.frames.get(&id) else { return };
        if frame.realm.is_some() {
            return;
        }
        if self.canceled() {
            return;
        }
        let deadline = Some(self.script_deadline());
        self.hub.js_deadline.set(deadline);
        let js = self.js.get_or_insert_with(|| {
            let js = Rc::new(Js::new());
            if let Some(canceled) = &self.canceled {
                js.set_canceled(canceled.clone());
            }
            *self.hub.js.borrow_mut() = Rc::downgrade(&js);
            js
        });
        js.set_deadline(deadline);
        let result = js.realm_for_document(
            frame.host.clone(),
            self.dom.clone(),
            self.style.clone(),
            self.sel.clone(),
            frame.host.doc,
        );
        self.set_js_deadline(None);
        match result {
            Ok(realm) => self.frames.get_mut(&id).expect("known frame").realm = Some(realm),
            Err(error) => self.hub.log("error", &error),
        }
    }

    fn adopt_iframes(&mut self) {
        for (_, frame) in self.hub.provisional.borrow_mut().drain() {
            self.frames.insert(frame.host.key.frame, frame);
        }
    }

    fn frame_tree(&self, root: FrameId) -> Vec<FrameId> {
        let mut order = vec![root];
        let mut i = 0;
        while i < order.len() {
            let parent = order[i];
            order.extend(
                self.frames.iter().filter_map(|(&id, frame)| (frame.host.parent == Some(parent)).then_some(id)),
            );
            i += 1;
        }
        order
    }

    fn document_allocation_bytes(&self) -> usize {
        self.js
            .as_ref()
            .map_or(0, |js| js.allocated_bytes())
            .saturating_add(self.dom.borrow().allocated_bytes())
            .saturating_add(self.hub.payload_budget.bytes.get())
    }

    fn remove_frame(&mut self, id: FrameId, unload: bool) {
        self.adopt_iframes();
        self.remove_frame_tree(id, self.frame_tree(id), unload.then_some(false));
    }

    fn remove_frame_tree(&mut self, id: FrameId, mut order: Vec<FrameId>, skip_beforeunload: Option<bool>) {
        let origin_frame = id;
        let whole_tab = id == 0;
        if let Some(skip_beforeunload) = skip_beforeunload {
            let args = [Arg::Bool(skip_beforeunload)];
            for &id in &order {
                let _ = self.hook(id, "unload", &args);
            }
            if !self.hub.provisional.borrow().is_empty() {
                self.adopt_iframes();
                order = self.frame_tree(id);
            }
        }
        let before = if whole_tab { self.document_allocation_bytes() } else { 0 };
        if whole_tab {
            self.dom.borrow_mut().reset_documents();
            *self.style.borrow_mut() = Style::new();
            *self.sel.borrow_mut() = SelectorCache::new();
            let mut timers = self.hub.timers.borrow_mut();
            *timers = Timers { next: timers.next, ..Timers::default() };
            self.pending = HashMap::new();
            *self.hub.blobs.borrow_mut() = HashMap::new();
            *self.hub.port_routes.borrow_mut() = HashMap::new();
            self.hub.tasks.borrow_mut().retain(|(_, task)| {
                skip_beforeunload.is_some() && matches!(task, Task::Popup(_) | Task::Download(_) | Task::RequestLog(_))
            });
        }
        for id in order.into_iter().rev() {
            let Some(mut frame) = self.frames.remove(&id) else { continue };
            let key = frame.host.key;
            self.remove_workers(key);
            frame.host.active.set(false);
            frame.host.context.set(None);
            self.hub.hosts.borrow_mut().remove(&id);
            if id != 0
                && (id != origin_frame || frame.host.owner.is_some_and(|owner| !self.dom.borrow().connected(owner)))
            {
                self.auto_navigations.remove(&id);
            }
            if !whole_tab {
                self.hub.remove_port_routes(key);
                self.hub.timers.borrow_mut().clear(key);
                self.pending.retain(|_, pending| pending.frame != key);
                self.hub.blobs.borrow_mut().retain(|_, blob| blob.owner != key);
                self.hub.tasks.borrow_mut().retain(|(owner, task)| *owner != key || task.persists());
            }
            frame.host.module_flights.borrow_mut().clear();
            for (_, handle) in frame.sockets.drain() {
                handle.close(1001, String::new());
            }
            drop(frame.realm.take());
            frame.host.parser.borrow_mut().take();
            frame.host.parser_writes.borrow_mut().clear();
            if !whole_tab {
                self.collect_after_nav = true;
                self.style.borrow_mut().drop_document(frame.host.doc);
                self.dom.borrow_mut().drop_document(frame.host.doc);
            }
        }
        if whole_tab {
            *self.hub.js.borrow_mut() = Weak::new();
            self.js = None;
            self.downloads.clear();
            self.collect_after_nav = false;
            self.trim_after_navigation |=
                before.saturating_sub(self.document_allocation_bytes()) >= NAVIGATION_TRIM_BYTES;
        }
    }

    fn start_navigation(
        &mut self,
        id: FrameId,
        nav: Nav,
        traversal: Option<usize>,
        parent_target: Option<Target>,
    ) -> Result<(), String> {
        let initiator = nav.initiator.and_then(|frame| self.hub.host(frame));
        let url =
            if let Some(host) = &initiator { resolve(&nav.url, &host.base())? } else { loader::cli_url(&nav.url)? };
        if is_srcdoc(&url) {
            let parent = parent_target
                .as_ref()
                .and_then(|target| target.parent)
                .or_else(|| self.frames.get(&id).and_then(|frame| frame.host.parent))
                .and_then(|id| self.hub.host(id))
                .ok_or("An about:srcdoc document requires a container")?;
            if traversal.is_none()
                && initiator.as_ref().is_some_and(|source| *source.origin.borrow() != *parent.origin.borrow())
            {
                return Err("Cross-origin about:srcdoc navigation blocked".into());
            }
        }
        if url.scheme() == "file"
            && let Some(host) = &initiator
        {
            if !host.can_read_file() {
                return Err("This document cannot navigate to file URLs".into());
            }
            let path =
                url.to_file_path().map_err(|_| "Invalid file URL")?.canonicalize().map_err(|err| err.to_string())?;
            if !host.allows_file_path(&path) {
                return Err("File is outside the document directory".into());
            }
        }
        if url.scheme() == "javascript" {
            let target = self.hub.host(id).ok_or("Frame no longer exists")?;
            if let Some(source) = &initiator
                && *source.origin.borrow() != *target.origin.borrow()
            {
                return Err("Cross-origin javascript URL blocked".into());
            }
            let code = percent_text(url.as_str().strip_prefix("javascript:").unwrap_or(url.path()));
            if id == 0 {
                self.initial_realm();
            }
            self.run_classic(id, None, &code, &target.loc(), false);
            return Ok(());
        }
        if parent_target.is_none()
            && traversal.is_none()
            && nav.method.eq_ignore_ascii_case("GET")
            && let Some(frame) = self.frames.get(&id)
        {
            let old = frame.host.url.borrow().clone();
            if url.fragment().is_some() && without_fragment(&old) == without_fragment(&url) {
                if old != url {
                    let mut history = frame.host.history.borrow_mut();
                    let get = history.current().get;
                    let blank = history.current().blank.clone();
                    history.put(
                        Entry { url: url.clone(), state: "null".into(), epoch: frame.host.key.epoch, get, blank },
                        nav.replace,
                    );
                    drop(history);
                    frame.host.set_url(url.clone());
                    let _ = self.hook(id, "hashchange", &[Arg::Str(old.as_str()), Arg::Str(url.as_str())]);
                }
                return Ok(());
            }
        }
        let target = match parent_target {
            Some(target) => target,
            None => {
                let frame = self.frames.get(&id).ok_or("Frame no longer exists")?;
                let attrs = frame.frame_attr.clone();
                let scripts = frame.host.parent.and_then(|id| self.hub.host(id)).is_none_or(|host| host.scripts)
                    && attrs.as_ref().is_none_or(|attrs| permits(attrs.sandbox.as_deref(), "allow-scripts"));
                let sandbox_origin =
                    frame.host.parent.and_then(|id| self.hub.host(id)).is_some_and(|host| host.sandbox_origin)
                        || attrs.as_ref().is_some_and(|attrs| !permits(attrs.sandbox.as_deref(), "allow-same-origin"));
                Target { id, parent: frame.host.parent, owner: frame.host.owner, attrs, scripts, sandbox_origin }
            }
        };
        let unload_order = if self.hub.dismiss_dialogs.get() {
            self.adopt_iframes();
            let order = self.frame_tree(id);
            if order.iter().any(|&id| matches!(self.hook(id, "beforeunload", &[]), Ok(Ret::Bool(true)))) {
                return Ok(());
            }
            Some(order)
        } else {
            None
        };
        let get = nav.method.eq_ignore_ascii_case("GET");
        let future_epoch = self.hub.epoch.get().wrapping_add(1);
        let previous = self.frames.get(&id).map(|frame| {
            let mut history = std::mem::replace(
                &mut *frame.host.history.borrow_mut(),
                History::new(frame.host.url.borrow().clone(), frame.host.key.epoch),
            );
            if let Some(position) = traversal {
                let prior = history.entries[position].epoch;
                for entry in &mut history.entries {
                    if entry.epoch == prior {
                        entry.epoch = future_epoch;
                    }
                }
                history.position = position;
            } else {
                let first = id == 0 && self.navigation == 0
                    || frame.host.owner.is_some()
                        && frame.host.url.borrow().as_str() == "about:blank"
                        && history.entries.len() == 1;
                history.put(
                    Entry { url: url.clone(), state: "null".into(), epoch: future_epoch, get, blank: None },
                    nav.replace || first,
                );
            }
            history
        });
        if id != 0
            && let Some(host) = &initiator
        {
            host.note_sent(&nav.method, &url);
        }
        let mut req = if let Some(host) = &initiator {
            host.request(nav.method, url.clone(), if id == 0 { "document" } else { "iframe" })
        } else {
            Request {
                method: nav.method,
                url: url.clone(),
                headers: Vec::new(),
                body: None,
                mode: Mode::Navigate,
                creds: Creds::Include,
                redirect: Redirect::Follow,
                origin: None,
                top_site: None,
                referrer: None,
                dest: if id == 0 { "document" } else { "iframe" },
                timeout: Duration::from_secs(60),
            }
        };
        let popup = if id == 0 { self.navigation_popup.take() } else { None };
        req.body = nav.body;
        if let Some(content_type) = nav.content_type {
            req.headers.push(("content-type".into(), content_type));
        }
        let srcdoc = target.attrs.as_ref().and_then(|a| a.srcdoc.as_ref()).filter(|_| is_srcdoc(&url)).cloned();
        let blob = if url.scheme() == "blob" {
            self.hub
                .blobs
                .borrow()
                .get(without_fragment(&url).as_str())
                .filter(|blob| {
                    initiator.as_ref().is_none_or(|host| blob.origin == *host.origin.borrow())
                        && popup
                            .as_ref()
                            .is_none_or(|popup| popup.origin != "null" && popup.origin == blob.origin.serial())
                })
                .cloned()
        } else {
            None
        };
        if let Some(popup) = popup {
            req.origin = Some(popup.origin);
            req.top_site = Some(popup.top_site);
        }
        match unload_order {
            Some(order) => self.remove_frame_tree(id, order, Some(true)),
            None => self.remove_frame(id, true),
        }
        self.add_frame(target, url.clone(), initiator, previous, blob.as_ref().map(|blob| blob.origin.clone()));
        if let Some(frame) = self.frames.get_mut(&id) {
            frame.restore_state = traversal.is_some();
            frame.loading.initiator = req.origin.clone().zip(req.top_site.clone());
        }
        if id == 0 {
            self.navigation = self.navigation.wrapping_add(1);
            self.loaded = (url.clone(), get);
            self.hub.sent.take();
        }
        if id == 0 && is_blank(&url) {
            self.finish_blank();
            self.record_request(ReqLog { method: req.method, url: url.into(), status: 200, ms: 0, bytes: 0 });
        } else if let Some(srcdoc) = srcdoc {
            self.document_head(id, local_head(url));
            self.document_data(id, srcdoc.as_bytes(), true);
        } else if let Some(blob) = blob {
            let mut head = local_head(url);
            head.headers[0].1 = blob.mime.clone();
            self.document_head(id, head);
            self.document_data(id, &blob.bytes, true);
        } else if url.scheme() == "blob" {
            self.document_error(id, "Blob URL is unavailable");
        } else {
            let req_id = self.hub.id();
            self.start_request(id, req_id, req, Purpose::Document);
        }
        Ok(())
    }

    fn navigate_history(&mut self, id: FrameId, delta: i32, initiator: Option<FrameId>) -> Result<(), String> {
        let Some(host) = self.hub.host(id) else {
            return Err("Frame no longer exists".into());
        };
        let (position, url, state, same, get) = {
            let history = host.history.borrow();
            let position = if delta == 0 {
                history.position
            } else if let Some(i) = history.offset(delta) {
                i
            } else {
                return Ok(());
            };
            let entry = &history.entries[position];
            (position, entry.url.clone(), entry.state.clone(), entry.epoch == host.key.epoch, entry.get)
        };
        if delta != 0 && same {
            let old = host.url.borrow().clone();
            host.history.borrow_mut().position = position;
            host.set_url(url.clone());
            let _ = self.hook(id, "popstate", &[Arg::Str(&state)]);
            if old.fragment() != url.fragment() {
                let _ = self.hook(id, "hashchange", &[Arg::Str(old.as_str()), Arg::Str(url.as_str())]);
            }
            return Ok(());
        }
        if !get {
            return Err("Cannot restore a POST result without resubmitting the form".into());
        }
        self.start_navigation(
            id,
            Nav { url: url.into(), method: "GET".into(), body: None, content_type: None, replace: true, initiator },
            Some(position),
            None,
        )?;
        if delta == 0
            && let Some(frame) = self.frames.get_mut(&id)
            && frame.host.key != host.key
        {
            frame.restore_state = false;
        }
        Ok(())
    }
    pub fn history(&mut self, delta: i32) -> Result<(), String> {
        self.auto_navigations.remove(&0);
        self.navigate_history(0, delta, None)
    }
    pub fn reload(&mut self) -> Result<(), String> {
        self.history(0)
    }

    fn start_request(&mut self, frame: FrameId, req: u32, request: Request, purpose: Purpose) {
        let Some(host) = self.hub.host(frame) else { return };
        let now = Instant::now();
        let log = ReqLog { method: request.method.clone(), url: request.url.to_string(), status: 0, ms: 0, bytes: 0 };
        let tx = self.hub.tx.clone();
        let budget = self.hub.inbound_budget.clone();
        let deliver = move |chunk| deliver_chunk(&tx, &budget, frame, req, chunk, true);
        let mut module = None;
        let abort = if matches!(request.url.scheme(), "http" | "https") {
            let resource = match &purpose {
                Purpose::Resource(key, ..) => Some(key),
                _ => None,
            };
            let speculative = resource
                .is_some_and(|key| self.frames.get(&frame).is_some_and(|entry| entry.speculative.contains_key(key)));
            let client = &self.hub.profile.client;
            if !worker::is_id(frame)
                && let Some(key) = resource.filter(|key| key.kind == ResourceKind::Module && key.cross == Some(false))
            {
                // A synchronous loader cannot receive Page events while QuickJS is on the stack.
                let (send, input) = std::sync::mpsc::sync_channel(16);
                let tx = self.hub.tx.clone();
                let sink =
                    Box::new(move |chunk| send.send(chunk).is_ok() && tx.send(Event::Module { frame, req }).is_ok());
                let abort =
                    if speculative { client.start_speculative(request, sink) } else { client.start(request, sink) };
                let flight =
                    Rc::new(ModuleFlight { input, abort, promoted: Cell::new(false), body: RefCell::default() });
                host.module_flights.borrow_mut().insert(key.url.clone(), flight.clone());
                module = Some(flight);
                None
            } else {
                Some(if speculative {
                    client.start_speculative(request, Box::new(deliver))
                } else {
                    client.start(request, Box::new(deliver))
                })
            }
        } else {
            loader::local_chunks(loader::start_local(&host, &request), |chunk| {
                deliver_chunk(&self.hub.tx, &self.hub.inbound_budget, frame, req, chunk, false)
            });
            None
        };
        let render_blocking = matches!(&purpose, Purpose::Resource(key, ..) if key.kind == ResourceKind::Style)
            && self.frames.get(&frame).is_some_and(|frame| !frame.loading.dcl);
        self.pending.insert(req, Pending { frame: host.key, abort, module, purpose, render_blocking, log, began: now });
    }

    fn document_head(&mut self, id: FrameId, head: Head) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        let host = &frame.host;
        if let Some(parent) = host.parent
            && !loader::allows_frame(&head, &self.hub, parent)
        {
            *host.origin.borrow_mut() = Origin::Opaque(host.key.epoch);
            host.set_url(Url::parse("about:blank").expect("constant URL"));
            append_blank_tree(&mut self.dom.borrow_mut(), host.doc);
            frame.loading.kind = Content::Undecided;
            frame.loading.initiator = None;
            self.hub.log("error", "Embedding blocked by response policy");
            return;
        }
        if id == 0 {
            // A form is usually answered by a redirect to a page of its own. 307 and 308 send the form again instead,
            // which cannot be told apart here.
            self.loaded = (head.url.clone(), self.loaded.1 || head.redirected);
        }
        if *host.url.borrow() != head.url {
            if head.url.scheme() != "about" && !host.sandbox_origin {
                *host.origin.borrow_mut() = Origin::at(&head.url, host.key.epoch);
            }
            let mut hist = host.history.borrow_mut();
            let position = hist.position;
            hist.entries[position].url = head.url.clone();
            host.set_url(head.url);
        }
        frame.status = head.status;
        let content_type = header(&head.headers, "content-type").unwrap_or("text/html").to_owned();
        *host.modified.borrow_mut() = header(&head.headers, "last-modified").unwrap_or("").to_owned();
        if let Some(data) = self.dom.borrow_mut().document_data_mut(host.doc) {
            data.content_type = content_type.clone();
        }
        let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        frame.loading.kind = if matches!(mime.as_str(), "text/html" | "application/xhtml+xml") {
            Content::Html
        } else if mime.starts_with("text/") || mime == "application/json" || mime.ends_with("+json") {
            Content::Text
        } else {
            Content::Binary
        };
        match frame.loading.kind {
            Content::Html => {
                *host.parser.borrow_mut() = Some(DocParser::new(self.dom.clone(), host.doc, host.scripts));
                host.parser_writes.borrow_mut().clear();
                frame.loading.scanner = Some(Scanner::new());
            }
            Content::Text => {
                let mut dom = self.dom.borrow_mut();
                let html = dom.new_element(html_name("html"));
                let head = dom.new_element(html_name("head"));
                let body = dom.new_element(html_name("body"));
                let pre = dom.new_element(html_name("pre"));
                let text = dom.new_text(String::new());
                dom.append(host.doc, html);
                dom.append(html, head);
                dom.append(html, body);
                dom.append(body, pre);
                dom.append(pre, text);
                frame.loading.text = Some((text, String::new()));
            }
            Content::Binary if host.sandbox_allow & ALLOW_DOWNLOADS != 0 => {
                frame.loading.binary_budget =
                    self.hub.payload_budget.reserve(host.url.borrow().as_str().len().saturating_mul(2));
            }
            _ => {}
        }
        if frame.loading.kind != Content::Binary {
            frame.loading.initiator = None;
        }
        frame.content_type = content_type;
        self.realm(id);
    }

    fn document_data(&mut self, id: FrameId, bytes: &[u8], end: bool) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        let host = frame.host.clone();
        let mut preload = Vec::new();
        match frame.loading.kind {
            Content::Html | Content::Text => {
                let html = frame.loading.kind == Content::Html;
                let (encoding, text) = frame.loading.decode.decode(bytes, &frame.content_type, html, end);
                if let Some(encoding) = encoding {
                    host.charset.set(encoding);
                }
                if html {
                    if let Some(scan) = frame.loading.scanner.as_ref()
                        && !text.is_empty()
                    {
                        for item in scan.feed(&text).tags {
                            match item {
                                PreloadTag::Base(href) => {
                                    if frame.loading.prebase.is_none() {
                                        frame.loading.prebase = host
                                            .fallback()
                                            .join(&href)
                                            .ok()
                                            .filter(|url| !matches!(url.scheme(), "data" | "javascript"));
                                    }
                                }
                                PreloadTag::Preconnect(href) => {
                                    let url = if let Some(base) = &frame.loading.prebase {
                                        base.join(&href)
                                    } else {
                                        host.fallback().join(&href)
                                    };
                                    if let Ok(url) = url {
                                        host.hub.profile.client.preconnect(url);
                                    }
                                }
                                PreloadTag::Resource { href, kind, cross } => {
                                    if (host.scripts || kind == ResourceKind::Style) && !href.is_empty() {
                                        let url = if let Some(base) = &frame.loading.prebase {
                                            base.join(&href)
                                        } else {
                                            host.fallback().join(&href)
                                        };
                                        if let Ok(url) = url {
                                            preload.push(ResourceKey::new(url, kind, cross));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(parser) = host.parser.borrow_mut().as_mut() {
                        if !text.is_empty() {
                            parser.feed(&text);
                        }
                        if end {
                            parser.end();
                        }
                    }
                } else if let Some((node, buffer)) = frame.loading.text.as_mut() {
                    if buffer.is_empty() {
                        *buffer = text;
                    } else {
                        buffer.push_str(&text);
                    }
                    if end {
                        self.dom.borrow_mut().set_text(*node, buffer);
                        frame.loading.text = None;
                    }
                }
            }
            Content::Binary => {
                let allowed = frame.loading.binary_budget.as_mut().is_some_and(|lease| lease.grow(bytes.len()));
                if allowed {
                    frame.loading.binary.extend_from_slice(bytes);
                    if end && let Some(budget) = frame.loading.binary_budget.take() {
                        let url = host.url.borrow();
                        let (origin, top_site) =
                            frame.loading.initiator.take().unwrap_or_else(|| (host.origin(), host.top_site()));
                        self.downloads.push(Download {
                            name: download_name(&url),
                            url: Some(url.to_string()),
                            data: Some(std::mem::take(&mut frame.loading.binary)),
                            origin,
                            top_site,
                            _budget: budget,
                        });
                    }
                } else if frame.loading.binary_budget.take().is_some() {
                    frame.loading.binary = Vec::new();
                    self.hub.log("error", "Blob and download quota exceeded");
                }
            }
            Content::Undecided => {}
        }
        if end {
            frame.loading.ended = true;
            frame.loading.scanner = None;
        }
        for key in preload {
            self.preload_resource(id, key);
        }
    }

    fn document_error(&mut self, id: FrameId, error: &str) {
        self.hub.log("error", error);
        if let Some(frame) = self.frames.get_mut(&id) {
            frame.status = 0;
            frame.loading = Loading::default();
            frame.host.parser.borrow_mut().take();
            frame.host.parser_writes.borrow_mut().clear();
            let mut dom = self.dom.borrow_mut();
            let doc = frame.host.doc;
            while let Some(child) = dom.first_child(doc) {
                dom.remove(child);
            }
            let html = dom.new_element(html_name("html"));
            let body = dom.new_element(html_name("body"));
            let pre = dom.new_element(html_name("pre"));
            let text = dom.new_text(error);
            dom.append(doc, html);
            dom.append(html, body);
            dom.append(body, pre);
            dom.append(pre, text);
            frame.loading.ended = true;
        }
        self.realm(id);
    }

    fn ensure_resource(&mut self, id: FrameId, key: ResourceKey) {
        if let Some((req, _budget)) = self.frames.get_mut(&id).and_then(|frame| frame.speculative.remove(&key))
            && let Some(abort) = self.pending.get(&req).and_then(Pending::abort_handle)
        {
            abort.promote();
        }
        self.start_resource(id, key);
    }

    fn preload_resource(&mut self, id: FrameId, key: ResourceKey) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        if frame.resources.contains_key(&key) {
            return;
        }
        let Some(budget) = self.hub.speculative_budget.reserve(0) else {
            return;
        };
        frame.speculative.insert(key.clone(), (self.hub.id(), budget));
        self.start_resource(id, key);
    }

    fn start_resource(&mut self, id: FrameId, key: ResourceKey) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        if frame.resources.contains_key(&key) {
            return;
        }
        if key.url.scheme() == "file" && !frame.host.can_read_file() {
            frame.speculative.remove(&key);
            frame.resources.insert(key, Resource::Failed("This document cannot access file URLs".into()));
            return;
        }
        let request = frame.host.subresource(&key);
        frame.resources.insert(key.clone(), Resource::Waiting);
        let req = frame.speculative.get(&key).map_or_else(|| self.hub.id(), |&(req, _)| req);
        self.start_request(id, req, request, Purpose::Resource(key, None, Vec::new()));
    }
}

impl Page {
    fn run_classic(&self, id: FrameId, node: Option<NodeId>, src: &str, url: &str, opaque: bool) -> bool {
        let Some(frame) = self.frames.get(&id).filter(|frame| frame.host.scripts) else { return false };
        let Some(realm) = &frame.realm else { return false };
        frame.host.stack.borrow_mut().push(node);
        self.set_js_deadline(Some(self.script_deadline()));
        let result = realm.eval_classic(src, url, node);
        self.set_js_deadline(None);
        frame.host.stack.borrow_mut().pop();
        if let Err(error) = result {
            self.hub.log("error", &error);
            let (message, source) = if opaque { ("Script error.", "") } else { (error.as_str(), url) };
            let _ = self.hook(id, "error", &[Arg::Str(message), Arg::Str(source), Arg::Num(0.0), Arg::Bool(opaque)]);
            false
        } else {
            true
        }
    }

    fn prepare_script(&mut self, frame: FrameId, draft: DraftScript, dynamic_async: Option<bool>) -> Option<Script> {
        let host = self.hub.host(frame)?;
        let DraftScript { id, kind, mut base, cross, source, external, asynchronous, defer } = draft;
        let Some(kind) = kind else {
            let result = if external {
                Err("External import maps are not supported".into())
            } else {
                host.modules.borrow_mut().merge(&source, &base)
            };
            if let Err(error) = result {
                self.hub.log("error", &error);
                self.fire(frame, Some(id), "error", false);
            }
            return None;
        };
        let input = if external {
            if source.trim().is_empty() {
                Err("Empty script URL".into())
            } else {
                resolve(&source, &base).map(|url| ScriptInput::External(ResourceKey::new(url, kind, cross)))
            }
        } else {
            if kind == ResourceKind::Module {
                base.set_fragment(Some(&format!("mote-inline-{}", id.get())));
            }
            let deps = if kind == ResourceKind::Module { import_ranges(&source) } else { Vec::new() };
            Ok(ScriptInput::Inline(Rc::new(source), base, deps))
        };
        if let Ok(ScriptInput::External(key)) = &input {
            if key.kind == ResourceKind::Script {
                *self.frames.get_mut(&frame)?.script_users.entry(key.clone()).or_default() += 1;
            }
            self.ensure_resource(frame, key.clone());
        }
        let script = Script { id, kind, input, external };
        if kind == ResourceKind::Module {
            self.frames.get_mut(&frame)?.modules_started = true;
            self.waiting_keys(frame, &script);
        }
        if dynamic_async.is_none() {
            if (external || kind == ResourceKind::Module) && asynchronous {
                self.frames.get_mut(&frame)?.loading.asynchronous.push(script);
            } else if kind == ResourceKind::Module || external && defer {
                self.frames.get_mut(&frame)?.loading.defer.push_back(script);
            } else {
                return Some(script);
            }
        } else if !external && kind == ResourceKind::Script {
            self.execute_script(frame, script);
        } else {
            let asynchronous = dynamic_async.unwrap_or(true);
            let frame = self.frames.get_mut(&frame)?;
            if asynchronous || !external {
                frame.loading.asynchronous.push(script);
            } else {
                frame.loading.ordered.push_back(script);
            }
        }
        None
    }

    fn script_state(&self, id: FrameId, script: &Script) -> Option<Result<(Rc<String>, Url), String>> {
        let frame = self.frames.get(&id)?;
        match &script.input {
            Ok(ScriptInput::Inline(src, base, _)) => Some(Ok((src.clone(), base.clone()))),
            Ok(ScriptInput::External(key)) => match frame.resources.get(key)? {
                Resource::Waiting => None,
                Resource::Ready { text, base, .. } => Some(Ok((text.clone(), base.clone()))),
                Resource::CompiledModule { base, .. } => Some(Ok((Rc::default(), base.clone()))),
                Resource::Failed(error) => Some(Err(error.clone())),
            },
            Err(error) => Some(Err(error.clone())),
        }
    }

    fn waiting_keys(&mut self, id: FrameId, script: &Script) -> bool {
        if script.kind != ResourceKind::Module {
            return self.script_state(id, script).is_none();
        }
        let frame = &self.frames[&id];
        let host = frame.host.clone();
        let (text, base, ranges, cross) = match &script.input {
            Ok(ScriptInput::Inline(text, base, ranges)) => (text, base, ranges, Some(false)),
            Ok(ScriptInput::External(key)) => match frame.resources.get(key) {
                Some(Resource::Ready { text, base, imports, .. }) => (text, base, imports, key.cross),
                Some(Resource::Failed(_) | Resource::CompiledModule { .. }) => return false,
                _ => return true,
            },
            Err(_) => return false,
        };
        let append = |work: &mut Vec<ResourceKey>, text: &str, base: &Url, ranges: &[std::ops::Range<usize>]| {
            let map = host.modules.borrow();
            work.extend(
                ranges
                    .iter()
                    .filter_map(|range| map.resolve(&text[range.clone()], base).ok())
                    .map(|url| ResourceKey::new(url, ResourceKind::Module, cross)),
            );
        };
        let mut examined = HashSet::new();
        let mut work = Vec::new();
        append(&mut work, text, base, ranges);
        let mut waiting = false;
        while let Some(key) = work.pop() {
            if !examined.insert(key.clone()) {
                continue;
            }
            self.ensure_resource(id, key.clone());
            match self.frames[&id].resources.get(&key) {
                Some(Resource::Ready { text, base, imports, .. }) => {
                    if *base != key.url {
                        host.module_bases.borrow_mut().insert(key.url.clone(), base.clone());
                    }
                    host.sources.borrow_mut().insert(key.url, Ok(text.clone()));
                    append(&mut work, text, base, imports);
                }
                Some(Resource::Failed(error)) => {
                    host.sources.borrow_mut().insert(key.url, Err(error.clone()));
                }
                Some(Resource::CompiledModule { .. }) => {}
                _ => {
                    waiting = true;
                }
            }
        }
        waiting
    }

    fn execute_script(&mut self, id: FrameId, script: Script) {
        let external_or_module = script.external || script.kind == ResourceKind::Module;
        let Some(source) = self.script_state(id, &script) else { return };
        let Some(frame) = self.frames.get_mut(&id) else { return };
        let mut opaque = false;
        if let Ok(ScriptInput::External(key)) = &script.input {
            opaque = matches!(frame.resources.get(key), Some(Resource::Ready { opaque: true, .. }));
            if key.kind == ResourceKind::Script
                && let Some(users) = frame.script_users.get_mut(key)
            {
                *users -= 1;
                if *users == 0 {
                    frame.script_users.remove(key);
                    frame.resources.remove(key);
                }
            }
        }
        let Some(realm) = self.frames[&id].realm.as_ref() else { return };
        let mut load = true;
        match source {
            Ok((source, base)) if script.kind == ResourceKind::Module => {
                self.set_js_deadline(Some(self.script_deadline()));
                let result = realm.eval_module_pending(&source, base.as_str());
                self.set_js_deadline(None);
                if let Ok(ScriptInput::External(key)) = &script.input {
                    let frame = self.frames.get_mut(&id).expect("live frame");
                    if let Some(resource @ Resource::Ready { .. }) = frame.resources.get_mut(key) {
                        let Resource::Ready { base, arrived, .. } = resource else { unreachable!() };
                        *resource = match &result {
                            Ok(_) => Resource::CompiledModule { base: base.clone(), arrived: *arrived },
                            Err(error) => Resource::Failed(error.clone()),
                        };
                        frame.host.sources.borrow_mut().remove(&key.url);
                    }
                }
                if result.is_ok() {
                    self.release_compiled_modules(id);
                } else {
                    self.frames[&id].host.consumed_modules.borrow_mut().clear();
                }
                match result {
                    Ok(true) => {
                        if let Some(frame) = self.frames.get_mut(&id) {
                            frame.loading.awaiting_modules.push((script.id, base));
                        }
                        return;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        load = false;
                        self.hub.log("error", &error);
                        let _ = self.hook(id, "error", &[Arg::Str(&error), Arg::Str(base.as_str()), Arg::Num(0.0)]);
                    }
                }
            }
            Ok((source, base)) => {
                self.run_classic(id, Some(script.id), &source, base.as_str(), opaque);
            }
            Err(error) => {
                load = false;
                self.hub.log("error", &error);
            }
        }
        if external_or_module {
            self.fire(id, Some(script.id), if load { "load" } else { "error" }, false);
        }
    }

    fn release_compiled_modules(&mut self, id: FrameId) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        let mut consumed = frame.host.consumed_modules.borrow_mut();
        if consumed.is_empty() {
            return;
        }
        for (key, resource) in &mut frame.resources {
            if key.kind != ResourceKind::Module || !consumed.contains(&key.url) {
                continue;
            }
            if let Resource::Ready { base, arrived, .. } = resource {
                *resource = Resource::CompiledModule { base: base.clone(), arrived: *arrived };
                frame.speculative.remove(key);
                frame.host.sources.borrow_mut().remove(&key.url);
            }
        }
        let flights = frame.host.module_flights.borrow();
        consumed.retain(|url| flights.contains_key(url));
    }

    fn poll_modules(&mut self, id: FrameId) -> bool {
        let deadline = self.script_deadline();
        let Some(frame) = self.frames.get_mut(&id) else { return false };
        if frame.loading.awaiting_modules.is_empty() || frame.realm.is_none() {
            return false;
        }
        let mut modules = std::mem::take(&mut frame.loading.awaiting_modules);
        let realm = self.frames[&id].realm.as_ref().expect("module realm");
        let mut events = Vec::new();
        modules.retain(|(node, base)| {
            if Instant::now() >= deadline {
                return true;
            }
            self.set_js_deadline(Some(deadline));
            let result = realm.poll_module(base.as_str());
            self.set_js_deadline(None);
            match result {
                Ok(false) => true,
                Ok(true) => {
                    events.push((*node, None));
                    false
                }
                Err(error) => {
                    events.push((*node, Some(error)));
                    false
                }
            }
        });
        self.frames.get_mut(&id).expect("known frame").loading.awaiting_modules = modules;
        let progress = !events.is_empty();
        for (node, error) in events {
            if let Some(error) = error {
                self.hub.log("error", &error);
                self.fire(id, Some(node), "error", false);
            } else {
                self.fire(id, Some(node), "load", false);
            }
        }
        progress
    }

    fn sheet(&mut self, id: FrameId, owner: NodeId) {
        let Some(host) = self.hub.host(id) else { return };
        let current = self.frames[&id].sheets.get(&owner);
        let sheet = {
            let dom = self.dom.borrow();
            if !dom.connected(owner) || dom.document_of(owner) != Some(host.doc) {
                None
            } else if dom.is_html(owner, "style")
                && dom
                    .attr(owner, "type")
                    .is_none_or(|kind| kind.trim().is_empty() || kind.trim().eq_ignore_ascii_case("text/css"))
            {
                let media = dom.attr(owner, "media").unwrap_or("");
                if let Some((Sheet::Inline(css, previous_media), _)) = current
                    && media == previous_media
                    && inline_css_matches(&dom, owner, css)
                {
                    return;
                }
                Some(Sheet::Inline(dom.text_content(owner), media.to_owned()))
            } else if dom.is_html(owner, "link")
                && dom.attr(owner, "disabled").is_none()
                && dom
                    .attr(owner, "rel")
                    .is_some_and(|v| v.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("stylesheet")))
            {
                let media = dom.attr(owner, "media").unwrap_or("").to_owned();
                let cross = dom.attr(owner, "crossorigin").map(|v| v.eq_ignore_ascii_case("use-credentials"));
                let href = dom.attr(owner, "href").filter(|url| !url.trim().is_empty()).map(str::to_owned);
                drop(dom);
                href.and_then(|href| resolve(&href, &host.base()).ok()).map_or(Some(Sheet::Invalid), |url| {
                    Some(Sheet::External(ResourceKey::new(url, ResourceKind::Style, cross), media))
                })
            } else {
                None
            }
        };
        if current.map(|(sheet, _)| sheet) == sheet.as_ref() {
            return;
        }
        if current.is_some()
            && !matches!((current, sheet.as_ref()), (Some((Sheet::Inline(..), _)), Some(Sheet::Inline(..))))
        {
            self.style.borrow_mut().drop_sheet(owner);
            self.dom.borrow_mut().bump();
        }
        let Some(sheet) = sheet else {
            self.frames.get_mut(&id).map(|frame| frame.sheets.remove(&owner));
            return;
        };
        match &sheet {
            Sheet::Inline(css, media) => {
                self.style.borrow_mut().ensure_sheet(owner, host.doc, css, media);
                self.dom.borrow_mut().bump();
            }
            Sheet::External(key, _) => self.ensure_resource(id, key.clone()),
            Sheet::Invalid => {}
        }
        let applied = matches!(sheet, Sheet::Inline(..));
        if let Some(frame) = self.frames.get_mut(&id) {
            frame.sheets.insert(owner, (sheet, applied));
        }
    }

    fn sheets_ready(&mut self, id: FrameId) -> bool {
        let ready: Vec<_> = self.frames[&id]
            .sheets
            .iter()
            .filter_map(|(&owner, (sheet, applied))| {
                if *applied {
                    return None;
                }
                let (key, resource) = match sheet {
                    Sheet::External(key, media) => {
                        let resource = match self.frames[&id].resources.get(key)? {
                            Resource::Ready { text, opaque, .. } => Some((text.clone(), media.clone(), *opaque)),
                            Resource::CompiledModule { .. } | Resource::Failed(_) => None,
                            Resource::Waiting => return None,
                        };
                        (Some(key.clone()), resource)
                    }
                    Sheet::Invalid => (None, None),
                    Sheet::Inline(..) => return None,
                };
                Some((owner, key, resource))
            })
            .collect();
        let progress = !ready.is_empty();
        for (owner, key, resource) in ready {
            let frame = self.frames.get_mut(&id).expect("live frame");
            let doc = frame.host.doc;
            if let Some((_, applied)) = frame.sheets.get_mut(&owner) {
                *applied = true;
            }
            if let Some(key) = key
                && !frame
                    .sheets
                    .values()
                    .any(|(sheet, applied)| !applied && matches!(sheet, Sheet::External(other, _) if *other == key))
            {
                frame.resources.remove(&key);
            }
            if let Some((css, media, opaque)) = resource {
                {
                    let mut style = self.style.borrow_mut();
                    style.set_shared_sheet(owner, doc, css, &media);
                    style.set_sheet_opaque(owner, opaque);
                }
                self.dom.borrow_mut().bump();
                self.fire(id, Some(owner), "load", false);
            } else {
                self.fire(id, Some(owner), "error", false);
            }
        }
        progress
    }

    fn iframe(&mut self, parent: FrameId, owner: NodeId) {
        if let Some(frame) = self.hub.provisional.borrow_mut().remove(&owner) {
            self.frames.insert(frame.host.key.frame, frame);
        }
        let Some(host) = self.hub.host(parent) else { return };
        let spec = host.iframe_spec(owner);
        let current = self.frames.iter().find_map(|(&id, frame)| (frame.host.owner == Some(owner)).then_some(id));
        let Some(attrs) = spec else {
            if let Some(id) = current {
                self.remove_frame(id, true);
            }
            return;
        };
        let id = if let Some(id) = current {
            let frame = self.frames.get_mut(&id).expect("known iframe");
            if frame.frame_attr.as_ref() == Some(&attrs)
                && (!frame.provisional
                    || attrs.srcdoc.is_none()
                        && attrs.src.as_deref().is_none_or(|src| matches!(src.trim(), "" | "about:blank")))
            {
                frame.provisional = false;
                return;
            }
            id
        } else if let Some(id) = self.hub.iframe_id(&host) {
            id
        } else {
            return;
        };
        let url = if attrs.srcdoc.is_some() {
            "about:srcdoc".to_owned()
        } else {
            attrs.src.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or("about:blank").to_owned()
        };
        let target = host.iframe_target(id, owner, attrs);
        let nav =
            Nav { url, method: "GET".into(), body: None, content_type: None, replace: true, initiator: Some(parent) };
        let target = if host.base().join(&nav.url).is_ok_and(|url| url.scheme() == "javascript") {
            if current.is_none() {
                let blank = Url::parse("about:blank").expect("valid about:blank URL");
                self.add_frame(target, blank.clone(), Some(host), None, None);
                self.document_head(id, local_head(blank));
                self.document_data(id, &[], true);
            } else if let Some(frame) = self.frames.get_mut(&id) {
                frame.frame_attr = target.attrs;
                frame.provisional = false;
            }
            None
        } else {
            Some(target)
        };
        if let Err(error) = self.start_navigation(id, nav, None, target) {
            self.hub.log("error", &error);
            self.fire(parent, Some(owner), "load", false);
        }
    }

    fn discover(&mut self, id: FrameId) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        let doc = frame.host.doc;
        let dom = self.dom.borrow();
        let version = dom.style_version();
        if frame.assets_at == Some(version) {
            return;
        }
        frame.assets_at = Some(version);
        let mut assets = Vec::new();
        let mut work = vec![doc];
        while let Some(root) = work.pop() {
            for owner in dom.descendants(root) {
                if let Some(shadow) = dom.el(owner).and_then(|el| el.shadow) {
                    work.push(shadow);
                }
                let tag = dom.tag(owner);
                if !matches!(tag, "style" | "link" | "img" | "iframe") || !dom.is_html(owner, tag) {
                    continue;
                }
                match tag {
                    "style" | "link" => assets.push((0, owner)),
                    "iframe" => assets.push((1, owner)),
                    _ => {
                        let sources = (dom.attr(owner, "src"), dom.attr(owner, "srcset"));
                        if !sources.0.is_some_and(|src| !src.trim().is_empty())
                            && !sources.1.is_some_and(|src| !src.trim().is_empty())
                        {
                            frame.images.remove(&owner);
                            continue;
                        }
                        let mut hash = DefaultHasher::new();
                        sources.hash(&mut hash);
                        let hash = hash.finish();
                        let state = frame.images.entry(owner).or_insert((hash, false));
                        if state.0 != hash {
                            *state = (hash, false);
                        }
                    }
                }
            }
        }
        for &owner in frame.sheets.keys() {
            if !dom.connected(owner) {
                assets.push((0, owner));
            }
        }
        frame.images.retain(|&owner, _| dom.connected(owner));
        drop(dom);
        for (kind, owner) in assets {
            if kind == 0 {
                self.sheet(id, owner);
            } else {
                self.iframe(id, owner);
            }
        }
    }

    fn fire_images(&mut self, id: FrameId) -> bool {
        let Some(frame) = self.frames.get_mut(&id) else { return false };
        if !frame.loading.dcl {
            return false;
        }
        let ready: Vec<_> = frame
            .images
            .iter_mut()
            .filter_map(|(&owner, (_, fired))| (!std::mem::replace(fired, true)).then_some(owner))
            .collect();
        let progress = !ready.is_empty();
        for owner in ready {
            self.fire(id, Some(owner), "load", false);
        }
        progress
    }

    fn frame_step(&mut self, id: FrameId) -> bool {
        let Some(host) = self.hub.host(id) else { return false };
        self.release_compiled_modules(id);
        self.discover(id);
        let mut progress = self.fire_images(id);
        progress |= self.sheets_ready(id);
        progress |= self.poll_modules(id);

        let frame = self.frames.get_mut(&id).expect("live frame");
        let mut async_scripts = std::mem::take(&mut frame.loading.asynchronous);
        async_scripts.sort_by_key(|script| match &script.input {
            Ok(ScriptInput::External(key)) => match frame.resources.get(key) {
                Some(Resource::Ready { arrived, .. } | Resource::CompiledModule { arrived, .. }) => *arrived,
                Some(Resource::Failed(_)) => 0,
                _ => u64::MAX,
            },
            _ => 0,
        });
        for script in async_scripts {
            if self.command_expired() || self.waiting_keys(id, &script) {
                self.frames.get_mut(&id).expect("live frame").loading.asynchronous.push(script);
            } else {
                progress = true;
                self.execute_script(id, script);
            }
        }
        if self.command_expired() {
            return progress;
        }
        let ordered = self.frames.get_mut(&id).and_then(|frame| frame.loading.ordered.pop_front());
        if let Some(script) = ordered {
            if self.waiting_keys(id, &script) {
                self.frames.get_mut(&id).expect("live frame").loading.ordered.push_front(script);
            } else {
                progress = true;
                self.execute_script(id, script);
            }
        }
        let blocked = self.frames.get_mut(&id).and_then(|frame| frame.loading.blocked.take());
        if let Some(script) = blocked {
            if self.frames[&id].sheets.values().any(|(_, applied)| !*applied) || self.waiting_keys(id, &script) {
                self.frames.get_mut(&id).expect("live frame").loading.blocked = Some(script);
                return progress;
            }
            self.execute_script(id, script);
            return true;
        }
        if !self.frames[&id].loading.parsed {
            let parser_step = host.parser.borrow_mut().as_mut().map(DocParser::step);
            match parser_step {
                Some(Step::Script(node)) => {
                    let draft = host.script_draft(node);
                    let _ = self.hook(id, "parsed", &[]);
                    self.discover(id);
                    if let Some(draft) = draft
                        && let Some(script) = self.prepare_script(id, draft, None)
                    {
                        self.frames.get_mut(&id).expect("live frame").loading.blocked = Some(script);
                    }
                    return true;
                }
                Some(Step::NeedInput) => {
                    host.parser_writes.borrow_mut().clear();
                    let _ = self.hook(id, "parsed", &[]);
                    self.discover(id);
                    return progress;
                }
                Some(Step::Done) => {
                    host.parser_writes.borrow_mut().clear();
                    host.parser.borrow_mut().take();
                    host.writing.set(false);
                    let _ = self.hook(id, "parsed", &[]);
                    self.discover(id);
                    self.frames.get_mut(&id).expect("live frame").loading.parsed = true;
                    return true;
                }
                None if self.frames[&id].loading.ended => {
                    self.frames.get_mut(&id).expect("live frame").loading.parsed = true;
                }
                None => return progress,
            }
        }
        if !self.frames[&id].loading.interactive {
            self.frames.get_mut(&id).expect("live frame").loading.interactive = true;
            let _ = self.hook(id, "ready", &[Arg::Str("interactive")]);
            return true;
        }
        if let Some(script) = self.frames.get_mut(&id).and_then(|frame| frame.loading.defer.pop_front()) {
            if self.frames[&id].sheets.values().any(|(_, applied)| !*applied) || self.waiting_keys(id, &script) {
                self.frames.get_mut(&id).expect("live frame").loading.defer.push_front(script);
                return progress;
            }
            self.execute_script(id, script);
            return true;
        }
        if !self.frames[&id].loading.dcl {
            self.frames.get_mut(&id).expect("live frame").loading.dcl = true;
            self.fire(id, Some(host.doc), "DOMContentLoaded", true);
            return true;
        }
        let frame = &self.frames[&id];
        if !frame.loading.complete
            && frame.loading.asynchronous.is_empty()
            && frame.loading.ordered.is_empty()
            && frame.loading.awaiting_modules.is_empty()
            && frame.sheets.values().all(|(_, applied)| *applied)
            && !self.frames.values().any(|child| child.host.parent == Some(id) && !child.loading.complete)
        {
            let frame = self.frames.get_mut(&id).expect("live frame");
            frame.loading.complete = true;
            let restore = std::mem::take(&mut frame.restore_state);
            frame.resources.retain(|key, resource| {
                matches!(resource, Resource::Waiting | Resource::CompiledModule { .. })
                    || key.kind == ResourceKind::Module && frame.speculative.contains_key(key)
            });
            frame.speculative.retain(|key, _| frame.resources.contains_key(key));
            let _ = self.hook(id, "ready", &[Arg::Str("complete")]);
            self.fire(id, None, "load", false);
            if restore {
                let state = host.hist_state();
                let _ = self.hook(id, "popstate", &[Arg::Str(&state)]);
            }
            if let (Some(parent), Some(owner)) = (host.parent, host.owner) {
                self.fire(parent, Some(owner), "load", false);
            }
            return true;
        }
        progress
    }
}

fn inline_css_matches(dom: &Dom, owner: NodeId, mut css: &str) -> bool {
    for node in dom.descendants(owner) {
        if let crate::dom::Kind::Text(text) | crate::dom::Kind::Cdata(text) = dom.kind(node) {
            let Some(rest) = css.strip_prefix(text.as_str()) else {
                return false;
            };
            css = rest;
        }
    }
    css.is_empty()
}

fn is_blank(url: &Url) -> bool {
    url.scheme() == "about" && url.path() == "blank"
}
fn is_srcdoc(url: &Url) -> bool {
    url.scheme() == "about" && url.path() == "srcdoc"
}

fn append_blank_tree(dom: &mut Dom, doc: NodeId) {
    let html = dom.new_element(html_name("html"));
    let head = dom.new_element(html_name("head"));
    let body = dom.new_element(html_name("body"));
    dom.append(doc, html);
    dom.append(html, head);
    dom.append(html, body);
}

fn sandbox_permissions(sandbox: Option<&str>) -> u8 {
    let Some(sandbox) = sandbox else {
        return u8::MAX;
    };
    sandbox.split_ascii_whitespace().fold(0, |flags, word| {
        flags
            | if word.eq_ignore_ascii_case("allow-top-navigation") {
                TOP_NAV | ACTIVATED_NAV
            } else if word.eq_ignore_ascii_case("allow-top-navigation-by-user-activation") {
                ACTIVATED_NAV
            } else if word.eq_ignore_ascii_case("allow-popups") {
                ALLOW_POPUPS
            } else if word.eq_ignore_ascii_case("allow-forms") {
                ALLOW_FORMS
            } else if word.eq_ignore_ascii_case("allow-modals") {
                ALLOW_MODALS
            } else if word.eq_ignore_ascii_case("allow-downloads") {
                ALLOW_DOWNLOADS
            } else {
                0
            }
    })
}

fn permits(sandbox: Option<&str>, permission: &str) -> bool {
    sandbox.is_none_or(|sandbox| sandbox.split_ascii_whitespace().any(|word| word.eq_ignore_ascii_case(permission)))
}
fn local_head(url: Url) -> Head {
    Head {
        status: 200,
        status_text: "OK".into(),
        url,
        headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
        kind: RespKind::Basic,
        redirected: false,
    }
}

pub(crate) fn response_info(head: &Head) -> Json {
    let kind = match head.kind {
        RespKind::Basic => "basic",
        RespKind::Cors => "cors",
        RespKind::Opaque => "opaque",
        RespKind::OpaqueRedirect => "opaqueredirect",
    };
    let opaque = matches!(head.kind, RespKind::Opaque | RespKind::OpaqueRedirect);
    let headers =
        if opaque { Vec::new() } else { head.headers.iter().flat_map(|(key, value)| [key, value]).collect::<Vec<_>>() };
    json!({ "status": if opaque { 0 } else { head.status }, "statusText": if opaque { "" } else { &head.status_text },
        "url": if opaque { "" } else { head.url.as_str() }, "headers": headers, "type": kind, "redirected": !opaque && head.redirected })
}
fn download_name(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|s| !s.is_empty())
        .map_or_else(|| "download".into(), percent_text)
}
fn percent_text(code: &str) -> String {
    let mut bytes = code.bytes();
    let mut result = Vec::with_capacity(code.len());
    while let Some(ch) = bytes.next() {
        if ch == b'%' {
            let mut look = bytes.clone();
            if let (Some(h), Some(l)) =
                (look.next().and_then(|b| (b as char).to_digit(16)), look.next().and_then(|b| (b as char).to_digit(16)))
            {
                result.push((h * 16 + l) as u8);
                bytes = look;
                continue;
            }
        }
        result.push(ch);
    }
    String::from_utf8_lossy(&result).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_history_entry_discards_forward_and_replace_keeps_back() {
        let entry = |path: &str, get| Entry {
            url: Url::parse(&format!("https://test.invalid/{path}")).unwrap(),
            state: "null".into(),
            epoch: 1,
            get,
            blank: None,
        };
        let mut history = History::new(entry("a", true).url, 1);
        history.put(entry("b", true), false);
        history.put(entry("c", true), false);
        history.position = history.offset(-1).unwrap();
        history.put(entry("post", false), false);
        assert_eq!(history.current().url.path(), "/post");
        assert!(!history.current().get);
        assert_eq!(history.offset(1), None);
        history.put(entry("new", true), true);
        assert_eq!(history.entries[history.offset(-1).unwrap()].url.path(), "/b");
    }

    #[test]
    fn history_evicts_old_entries_and_rejects_an_oversized_state() {
        let mut page = test_page();
        let host = page.hub.host(0).unwrap();
        for index in 0..60 {
            host.hist_push(index.to_string(), Some(format!("about:blank#{index}")), false).unwrap();
        }
        assert_eq!(host.hist_len(), 50);
        page.history(-49).unwrap();
        assert_eq!(host.hist_state(), "10");
        let large = "x".repeat(HISTORY_STATE_LIMIT / 2 + 1);
        host.hist_push(large.clone(), None, false).unwrap();
        host.hist_push(large, None, false).unwrap();
        assert_eq!(host.hist_len(), 1);
        assert!(host.hist_push("x".repeat(HISTORY_STATE_LIMIT + 1), None, true).is_err());
        assert_eq!(host.hist_state().len(), HISTORY_STATE_LIMIT / 2 + 1);
    }

    #[test]
    fn timer_order_replacement_and_cancellation() {
        let mut timers = Timers::default();
        let owner = Key { frame: 0, epoch: 1 };
        let t = Instant::now();
        timers.add(owner, 1, Duration::from_millis(5), t, TimerCallback::TIMEOUT, None);
        timers.add(owner, 2, Duration::from_millis(5), t, TimerCallback::TIMEOUT, None);
        timers.add(owner, 1, Duration::from_millis(5), t, TimerCallback::TIMEOUT, None);
        timers.add(owner, 3, Duration::from_millis(2), t, TimerCallback::TIMEOUT, None);
        timers.remove(owner, 3);
        let mut cursor = None;
        assert!(timers.due(t, u64::MAX, &mut cursor, |_, _| true).is_none());
        assert_eq!(
            timers.due(t + Duration::from_millis(5), u64::MAX, &mut cursor, |_, _| true).map(|(timer, _)| timer.id),
            Some(2)
        );
        assert_eq!(
            timers.due(t + Duration::from_millis(5), u64::MAX, &mut cursor, |_, _| true).map(|(timer, _)| timer.id),
            Some(1)
        );
    }

    fn test_page() -> Page {
        let (tx, rx) = std::sync::mpsc::channel();
        let profile = Profile::new(net::Client::new(Arc::default()), Arc::default());
        Page::new(Arc::new(profile), tx, rx)
    }

    fn load_html(page: &mut Page, html: &str) {
        let encoded = url::form_urlencoded::byte_serialize(html.as_bytes()).collect::<String>().replace('+', "%20");
        let url = format!("data:text/html,{encoded}");
        page.navigate(Nav {
            url,
            method: "GET".into(),
            body: None,
            content_type: None,
            replace: true,
            initiator: None,
        })
        .unwrap();
        assert!(!page.settle(Settle { timeout: Duration::from_secs(1) }).timed_out);
    }

    #[test]
    fn history_restores_srcdoc_from_its_container() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"<base href="https://container.invalid/section/">
            <iframe srcdoc="&lt;title&gt;Container child&lt;/title&gt;"></iframe>"#,
        );
        let (id, initial) = page.frames.iter().find(|(id, _)| **id != 0).unwrap();
        let id = *id;
        let parent_origin = page.frames[&0].host.origin.borrow().clone();
        assert_eq!(*initial.host.origin.borrow(), parent_origin);
        let request = |url: &str| Nav {
            url: url.into(),
            method: "GET".into(),
            body: None,
            content_type: None,
            replace: false,
            initiator: Some(id),
        };
        page.start_navigation(id, request("data:text/html,%3Ctitle%3ESeparate%20child%3C/title%3E"), None, None)
            .unwrap();
        let settle = || Settle { timeout: Duration::from_secs(1) };
        page.settle(settle());
        assert_ne!(*page.frames[&id].host.origin.borrow(), parent_origin);
        assert!(page.start_navigation(id, request("about:srcdoc"), None, None).is_err());
        page.hook(id, "evalStart", &[Arg::Str("history.back()")]).unwrap();
        page.settle(settle());
        let child = &page.frames[&id].host;
        assert_eq!(*child.origin.borrow(), parent_origin);
        assert_eq!(child.base().as_str(), "https://container.invalid/section/");
        assert_eq!(
            page.eval("document.querySelector('iframe').contentDocument.title", Duration::from_secs(1)).unwrap(),
            "Container child"
        );
    }

    #[test]
    fn history_restores_the_original_blank_origin() {
        let mut page = test_page();
        load_html(&mut page, r#"<iframe srcdoc="First document"></iframe>"#);
        let id = *page.frames.keys().find(|id| **id != 0).unwrap();
        let navigate = |page: &mut Page, url: &str| {
            page.start_navigation(
                id,
                Nav {
                    url: url.into(),
                    method: "GET".into(),
                    body: None,
                    content_type: None,
                    replace: false,
                    initiator: Some(id),
                },
                None,
                None,
            )
            .unwrap();
            page.settle(Settle { timeout: Duration::from_secs(1) });
        };
        navigate(&mut page, "about:blank");
        let original = page.frames[&id].host.origin.borrow().clone();
        navigate(&mut page, "data:text/html,Other");
        assert_ne!(*page.frames[&id].host.origin.borrow(), original);
        page.navigate_history(id, -1, Some(id)).unwrap();
        assert_eq!(page.frames[&id].host.url.borrow().as_str(), "about:blank");
        assert_eq!(*page.frames[&id].host.origin.borrow(), original);
    }

    #[test]
    fn document_write_recovers_after_reaching_the_queue_budget() {
        let mut page = test_page();
        let host = page.hub.host(0).unwrap();
        assert_eq!(page.eval("document.body.textContent = 'Original'", Duration::from_secs(1)).unwrap(), "Original");
        let filled = host.hub.task_budget.reserve(TASK_QUEUE_BYTES).unwrap();
        assert!(host.doc_write("Not queued").is_err());
        drop(filled);
        page.eval("document.write('<title>Queued</title>'); document.close()", Duration::from_secs(1)).unwrap();
        page.settle(Settle { timeout: Duration::from_secs(1) });
        assert_eq!(page.eval("document.title", Duration::from_secs(1)).unwrap(), "Queued");
    }

    #[test]
    fn navigation_discards_downloads_from_the_replaced_document() {
        let mut page = test_page();
        page.hub.host(0).unwrap().download("old.txt".into(), Err(vec![b'a'])).unwrap();
        page.settle(Settle { timeout: Duration::from_secs(1) });
        assert_eq!(page.downloads()[0].name, "old.txt");
        load_html(&mut page, "<title>New page</title>");
        assert!(page.downloads().is_empty());
    }

    #[test]
    fn inserted_blank_iframe_has_a_live_document_in_the_same_evaluation() {
        let mut page = test_page();
        let timeout = Duration::from_secs(1);
        assert_eq!(
            page.eval(
                r#"
            const plain = document.createElement('iframe');
            document.body.append(plain);
            plain.contentWindow.document.body.textContent = 'ready';
            const isolated = document.createElement('iframe');
            isolated.setAttribute('sandbox', 'allow-scripts');
            document.body.append(isolated);
            [plain.contentWindow.eval('1+1'), isolated.contentDocument === null].join(':')
        "#,
                timeout
            )
            .unwrap(),
            "2:true"
        );
        assert_eq!(
            page.eval("document.querySelector('iframe').contentDocument.body.textContent", timeout).unwrap(),
            "ready"
        );
        assert_eq!(
            page.eval("document.querySelectorAll('iframe')[1].contentDocument === null", timeout).unwrap(),
            "true"
        );
    }

    #[test]
    fn passive_inspection_does_not_run_a_frozen_tabs_due_timer() {
        let mut page = test_page();
        let id = page
            .eval("setTimeout(() => { document.body.textContent = 'fired'; }, 30000)", Duration::from_secs(1))
            .unwrap()
            .parse()
            .unwrap();
        let owner = page.frames[&0].host.key;
        page.hub.timers.borrow_mut().add(owner, id, Duration::ZERO, Instant::now(), TimerCallback::TIMEOUT, None);
        page.frozen = true;
        let text = |page: &Page| {
            let dom = page.dom();
            dom.text_content(dom.body(page.doc()).unwrap())
        };
        page.commands.push_back((false, Box::new(move |page| assert_eq!(text(page), ""))));
        assert!(page.idle());
        page.commands.push_back((true, Box::new(move |page| assert_eq!(text(page), "fired"))));
        assert!(page.idle());
    }

    #[test]
    fn embedding_policy_checks_all_ancestor_origins() {
        let mut page = test_page();
        let parent = page.frames[&0].host.clone();
        let cross = Url::parse("https://outer.example/").unwrap();
        *parent.origin.borrow_mut() = Origin::at(&cross, parent.key.epoch);
        let embedded = Url::parse("https://inner.example/").unwrap();
        page.add_frame(
            Target { id: 1, parent: Some(0), owner: None, attrs: None, scripts: true, sandbox_origin: false },
            embedded.clone(),
            None,
            None,
            None,
        );
        let mut head = local_head(embedded);
        head.headers.push(("x-frame-options".into(), "SAMEORIGIN".into()));
        assert!(!loader::allows_frame(&head, &page.hub, 1));
        head.headers.push((
            "content-security-policy".into(),
            "frame-ancestors https://outer.example https://inner.example".into(),
        ));
        assert!(loader::allows_frame(&head, &page.hub, 1));
        head.headers.push(("content-security-policy".into(), "frame-ancestors 'self'".into()));
        assert!(!loader::allows_frame(&head, &page.hub, 1));
    }

    #[test]
    fn queued_blob_fetch_keeps_the_original_blob_after_revocation() {
        let mut page = test_page();
        let value = page
            .eval(
                r#"
            (async () => {
                const url = URL.createObjectURL(new Blob(['original'], { type: 'text/plain' }));
                const pending = fetch(url);
                URL.revokeObjectURL(url);
                const value = await (await pending).text();
                const revoked = await fetch(url).then(() => false, () => true);
                return value + ':' + revoked;
            })()
        "#,
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(value, "original:true");
    }

    #[test]
    fn linked_message_port_delivers_between_documents() {
        let mut page = test_page();
        let value = page.eval(r#"
            const frame = document.body.appendChild(document.createElement('iframe'));
            frame.contentWindow.eval("onmessage = ({ports}) => { ports[0].onmessage = ({data}) => ports[0].postMessage(data + '!'); };");
            const channel = new MessageChannel();
            const value = new Promise(resolve => channel.port1.onmessage = ({data}) => resolve(data));
            frame.contentWindow.postMessage('start', '*', [channel.port2]);
            channel.port1.postMessage('hello');
            value
        "#, Duration::from_secs(1)).unwrap();
        assert_eq!(value, "hello!");
    }

    #[test]
    fn sandbox_modal_permissions_are_inherited() {
        let mut page = test_page();
        let value = page
            .eval(
                r#"
            const sandboxed = document.createElement('iframe');
            sandboxed.setAttribute('sandbox', 'allow-same-origin allow-scripts');
            document.body.append(sandboxed);
            sandboxed.contentWindow.eval(`
                const child = document.createElement('iframe');
                document.body.append(child);
                String(child.contentWindow.confirm('nested')) + ':' + String(confirm('outer'));
            `)
        "#,
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(value, "false:false");
        assert!(page.take_dialogs().is_empty());
    }

    #[test]
    fn classic_script_stays_current_through_its_microtask_checkpoint() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
            <script id="outer">
              globalThis.seen = [document.currentScript.id];
              const inner = document.createElement('script');
              inner.id = 'inner';
              inner.textContent = 'seen.push(document.currentScript.id)';
              document.head.append(inner);
              seen.push(document.currentScript.id);
              Promise.resolve().then(() => seen.push(document.currentScript.id));
              setTimeout(() => { globalThis.timerScript = document.currentScript; }, 0);
            </script>
            <script id="async" async src="data:text/javascript,seen.push(document.currentScript.id)"></script>
            <script id="defer" defer src="data:text/javascript,seen.push(document.currentScript.id)"></script>
        "#,
        );
        assert_eq!(
            page.eval("seen.slice(0,4).join(':') + ':' + seen.slice(4).sort().join(':')", Duration::from_secs(1))
                .unwrap(),
            "outer:inner:outer:outer:async:defer"
        );
        assert_eq!(
            page.eval("timerScript === null && document.currentScript === null", Duration::from_secs(1)).unwrap(),
            "true"
        );
    }

    #[test]
    fn missing_stylesheet_url_does_not_block_parser_scripts() {
        let mut page = test_page();
        load_html(&mut page, "<link rel=stylesheet href=''><script>globalThis.ran = 'complete';</script>");
        assert_eq!(page.eval("ran", Duration::from_secs(1)).unwrap(), "complete");
    }

    #[test]
    fn dynamically_inserted_external_script_loads_after_a_microtask() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
            <script>
              Promise.resolve().then(() => {
                const script = document.createElement('script');
                script.id = 'dynamic';
                script.src = 'data:text/javascript,globalThis.loadedScript = document.currentScript.id';
                script.async = true;
                document.head.appendChild(script);
              });
            </script>
        "#,
        );
        assert_eq!(page.eval("loadedScript", Duration::from_secs(1)).unwrap(), "dynamic");
    }

    #[test]
    fn repeated_navigation_releases_iframe_documents_and_realms() {
        let mut page = test_page();
        let html = r#"<body><script>
          for (let i = 0; i < 3; i++) {
            const frame = document.body.appendChild(document.createElement('iframe'));
            frame.contentWindow.eval('globalThis.retained = new Uint8Array(256 * 1024)');
          }
        </script>"#;
        load_html(&mut page, html);
        let nodes = page.dom().node_count();
        let memory = page.js.as_ref().unwrap().memory_used();
        for _ in 1..10 {
            load_html(&mut page, html);
            assert_eq!(page.dom().node_count(), nodes);
        }
        let after = page.js.as_ref().unwrap().memory_used();
        assert!(after < memory + 512 * 1024, "retained QuickJS allocation grew from {memory} to {after}");
    }

    #[test]
    fn timed_out_script_does_not_prevent_the_next_evaluation() {
        let mut page = test_page();
        let began = Instant::now();
        let result = page.with_command_timeout(Duration::from_millis(25), |page| {
            page.eval("while (true) {}", Duration::from_secs(3))
        });
        assert!(result.is_err());
        assert!(began.elapsed() < Duration::from_secs(1));
        assert_eq!(page.eval("21 * 2", Duration::from_secs(1)).unwrap(), "42");
    }

    #[test]
    fn navigation_releases_detached_documents_only_after_unload() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"<title>old</title><script>
          window.detached = new DOMParser().parseFromString('<p>detached</p>', 'text/html');
          addEventListener('unload', () => console.log(document.title + ':' + detached.body.textContent));
        </script>"#,
        );
        let old_doc = page.doc();
        let old_runtime = Rc::downgrade(page.js.as_ref().unwrap());
        page.navigate(Nav {
            url: "data:text/html,%3Ctitle%3Enew%3C/title%3E".into(),
            method: "GET".into(),
            body: None,
            content_type: None,
            replace: true,
            initiator: None,
        })
        .unwrap();
        assert!(!page.dom().exists(old_doc));
        assert!(old_runtime.upgrade().is_none());
        assert!(page.take_log().iter().any(|(_, message)| message == "old:detached"));
        assert!(!page.settle(Settle { timeout: Duration::from_secs(1) }).timed_out);
        assert_eq!(page.title(), "new");
    }

    #[test]
    fn blank_navigation_exposes_a_complete_fresh_document_on_first_eval() {
        let mut page = test_page();
        load_html(&mut page, "<script>window.marker = 'old';</script>");
        page.navigate(Nav {
            url: "about:blank".into(),
            method: "GET".into(),
            body: None,
            content_type: None,
            replace: false,
            initiator: None,
        })
        .unwrap();
        assert_eq!(page.status(), 200);
        assert_eq!(
            page.eval(
                "document.readyState + ':' + typeof marker + ':' + document.body.children.length",
                Duration::from_secs(1)
            )
            .unwrap(),
            "complete:undefined:0"
        );
    }

    #[test]
    fn idle_settlement_does_not_wait_out_a_quiet_window() {
        let mut page = test_page();
        let began = Instant::now();
        let settled = page.settle(Settle { timeout: Duration::from_secs(2) });
        assert!(!settled.timed_out);
        assert_eq!(settled.pending, 0);
        assert!(began.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn action_settlement_waits_for_a_debounced_input() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"<input id="filter" oninput="queueMicrotask(() => {
          clearTimeout(window.update);
          window.update = setTimeout(() => { document.title = this.value; }, 180);
        });">"#,
        );
        let input = page.dom().by_id(page.doc(), "filter").unwrap();
        page.act("fill", input, json!({ "text": "filtered" })).unwrap();
        assert!(!page.settle(Settle { timeout: Duration::from_secs(1) }).timed_out);
        assert_eq!(page.title(), "filtered");
    }

    #[test]
    fn dismissing_a_click_declines_deferred_confirm_and_prompt_only_in_scope() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"<button id="show" onclick="setTimeout(() => {
                document.title = JSON.stringify([confirm('Continue?'), prompt('Name?', 'Default')]);
            }, 0)">Show</button>"#,
        );
        let button = page.dom().by_id(page.doc(), "show").unwrap();
        let settle = || Settle { timeout: Duration::from_secs(1) };
        page.with_dismissed_dialogs(|page| {
            page.act("click", button, json!({})).unwrap();
            assert!(!page.settle(settle()).timed_out);
        });
        assert_eq!(page.title(), "[false,null]");
        page.act("click", button, json!({})).unwrap();
        assert!(!page.settle(settle()).timed_out);
        assert_eq!(page.title(), r#"[true,"Default"]"#);
    }

    #[test]
    fn dismissing_beforeunload_preserves_the_document_and_history() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"<a id="leave" href="about:blank">Leave</a>
            <script>
                globalThis.unloadChecks = 0;
                onbeforeunload = () => { unloadChecks++; return 'Leave?'; };
            </script>"#,
        );
        let doc = page.doc();
        let url = page.url();
        let count = page.nav_count();
        let link = page.dom().by_id(doc, "leave").unwrap();
        let settle = || Settle { timeout: Duration::from_secs(1) };
        page.with_dismissed_dialogs(|page| {
            page.act("click", link, json!({})).unwrap();
            assert!(!page.settle(settle()).navigated);
        });
        assert_eq!(page.doc(), doc);
        assert_eq!(page.url(), url);
        assert_eq!(page.nav_count(), count);
        assert_eq!(page.eval("[unloadChecks, history.length]", Duration::from_secs(1)).unwrap(), "[1,1]",);
        page.act("click", link, json!({})).unwrap();
        assert!(page.settle(settle()).navigated);
        assert_eq!(page.url(), "about:blank");
    }

    #[test]
    fn distinct_timer_callbacks_can_prepare_a_later_render() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
          <script>
            setTimeout(() => {
              setTimeout(() => {
                setTimeout(() => requestAnimationFrame(() => {
                  requestIdleCallback(() => { document.title = 'hydrated'; });
                }), 0);
              }, 0);
            }, 0);
          </script>
        "#,
        );
        assert_eq!(page.title(), "hydrated");
    }

    #[test]
    fn settle_runs_sibling_callbacks_before_classifying_a_timer_chain_as_quiet() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
            <script>
              setTimeout(() => {
                for (let i = 0; i < 6; i++) {
                  setTimeout(() => { if (i === 5) document.title = 'finished'; }, 0);
                }
              }, 0);
            </script>
        "#,
        );
        assert_eq!(page.title(), "finished");
    }

    #[test]
    fn a_live_dom_animation_does_not_block_a_loaded_document() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
            <script>
              let frames = 0;
              function paint() {
                document.title = String(++frames);
                requestAnimationFrame(paint);
              }
              requestAnimationFrame(paint);
            </script>
        "#,
        );
        let painted = page.title();
        assert!(painted.parse::<u32>().is_ok_and(|frames| frames > 0));
        assert_eq!(page.eval("document.readyState", Duration::from_secs(1)).unwrap(), "complete");
        assert!(page.wait_until(Duration::from_secs(1), &mut |page| page.title() != painted));
    }

    #[test]
    fn animation_callbacks_keep_the_frame_cadence_after_a_late_wake() {
        let mut timers = Timers::default();
        let owner = Key { frame: 0, epoch: 1 };
        let callback = TimerCallback { kind: TimerKind::Animation, index: Some(1) };
        let began = Instant::now();
        let period = Duration::from_millis(16);
        timers.add(owner, 1, period, began, callback, None);

        let late = began + Duration::from_millis(24);
        timers.active = timers.due(late, u64::MAX, &mut None, |_, _| true);
        timers.add(owner, 2, period, late, callback, None);
        assert_eq!(timers.next(), Some(began + Duration::from_millis(32)));

        let late = began + Duration::from_millis(51);
        timers.active = timers.due(late, u64::MAX, &mut None, |_, _| true);
        timers.add(owner, 3, period, late, callback, None);
        assert_eq!(timers.next(), Some(began + Duration::from_millis(64)));
    }

    #[test]
    fn settle_follows_dom_changes_but_not_a_quiet_timer_chain() {
        let mut page = test_page();
        load_html(
            &mut page,
            r#"
            <script>
              globalThis.quiet = 0;
              function loop() { quiet++; setTimeout(loop, 0); }
              setTimeout(loop, 0);
              let n = 0;
              function update() {
                document.body.textContent = ++n;
                if (n < 7) setTimeout(update, 0);
              }
              setTimeout(update, 0);
            </script>
        "#,
        );
        assert_eq!(page.eval("document.body.textContent + ':' + quiet", Duration::from_secs(1)).unwrap(), "7:2");
    }

    #[test]
    fn file_origins_are_opaque_and_path_decode_preserves_plus() {
        let url = Url::parse("file:///a").unwrap();
        assert_eq!(Origin::at(&url, 1).serial(), "null");
        assert_ne!(Origin::at(&url, 1), Origin::at(&url, 2));
        assert_eq!(percent_text("a+b%20c%3f%e2%9c%93%Q"), "a+b c?✓%Q");
    }
}
