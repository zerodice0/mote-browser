use super::*;

const WORKER_BIT: u32 = 1 << 31;
const MAX_WORKERS: usize = 32;
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_MESSAGES: usize = 1024;

pub(super) fn is_id(id: FrameId) -> bool {
    id & WORKER_BIT != 0
}

pub(crate) struct Fault {
    pub(crate) name: &'static str,
    pub(crate) text: String,
}

impl Fault {
    fn new(name: &'static str, text: impl Into<String>) -> Self {
        Self { name, text: text.into() }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Classic,
    Module,
}
impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Module => "module",
        }
    }
    fn resource(self) -> ResourceKind {
        match self {
            Self::Classic => ResourceKind::Script,
            Self::Module => ResourceKind::Module,
        }
    }
}

pub(super) struct Start {
    id: FrameId,
    url: Url,
    kind: Kind,
    name: String,
    creds: Creds,
    blob: Option<Result<Rc<Blob>, &'static str>>,
}

struct Quota {
    bytes: Cell<usize>,
    count: Cell<usize>,
    hub: *const Hub,
}
thread_local! {
    static QUOTAS: RefCell<HashMap<*const Hub, Weak<Quota>>> = RefCell::new(HashMap::new());
}
impl Drop for Quota {
    fn drop(&mut self) {
        let _ = QUOTAS.try_with(|quotas| quotas.borrow_mut().remove(&self.hub));
    }
}

pub(super) struct Wire {
    bytes: Vec<u8>,
    ports: Vec<u32>,
    cost: usize,
    quota: Rc<Quota>,
}
impl Wire {
    fn new(host: &FrameHost, bytes: Vec<u8>, ports: Vec<u32>) -> Result<Self, Fault> {
        let hub = Rc::as_ptr(&host.hub);
        let quota = QUOTAS.with(|quotas| {
            let mut quotas = quotas.borrow_mut();
            let entry = quotas.entry(hub).or_default();
            if let Some(quota) = entry.upgrade() {
                return quota;
            }
            let quota = Rc::new(Quota { hub, bytes: Cell::new(0), count: Cell::new(0) });
            *entry = Rc::downgrade(&quota);
            quota
        });
        let cost = bytes.len().saturating_add(std::mem::size_of_val(ports.as_slice()));
        if quota.bytes.get().saturating_add(cost) > MAX_MESSAGE_BYTES || quota.count.get() >= MAX_MESSAGES {
            return Err(Fault::new("QuotaExceededError", "Worker message queue is full"));
        }
        quota.bytes.set(quota.bytes.get() + cost);
        quota.count.set(quota.count.get() + 1);
        Ok(Self { bytes, ports, cost, quota })
    }
    fn take(mut self) -> (Vec<u8>, Vec<u32>) {
        (std::mem::take(&mut self.bytes), std::mem::take(&mut self.ports))
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        self.quota.count.set(self.quota.count.get() - 1);
        self.quota.bytes.set(self.quota.bytes.get() - self.cost);
    }
}

pub(super) enum Op {
    Start(Start),
    Post(FrameId, Wire),
    End(FrameId),
    Send(Wire),
    Close,
    Error { message: String, filename: String, line: u32 },
}

fn allowed(host: &FrameHost, url: &Url) -> bool {
    match url.scheme() {
        "data" => true,
        "http" | "https" => Origin::at(url, host.key.epoch) == *host.origin.borrow(),
        "blob" => match &*host.origin.borrow() {
            Origin::Tuple(origin) => url.origin().ascii_serialization() == *origin,
            Origin::Opaque(_) => url.path().starts_with("null/"),
        },
        "file" => host.can_read_file(),
        _ => false,
    }
}

pub(crate) fn spawn(host: &FrameHost, input: &str, name: String, kind: &str, credentials: &str) -> Result<u32, Fault> {
    host.live().map_err(|error| Fault::new("InvalidStateError", error))?;
    let url = resolve(input, &host.base()).map_err(|error| Fault::new("SyntaxError", error))?;
    let kind = match kind {
        "classic" => Kind::Classic,
        "module" => Kind::Module,
        _ => return Err(Fault::new("TypeError", "Invalid worker type")),
    };
    let requested = match credentials {
        "omit" => Creds::Omit,
        "same-origin" => Creds::SameOrigin,
        "include" => Creds::Include,
        _ => return Err(Fault::new("TypeError", "Invalid worker credentials")),
    };
    if !allowed(host, &url) {
        return Err(Fault::new("SecurityError", "Worker script must be same-origin"));
    }
    if host.hub.tasks.borrow().len() >= MAX_MESSAGES {
        return Err(Fault::new("QuotaExceededError", "Worker task queue is full"));
    }
    let id = host.hub.id();
    if id >= WORKER_BIT {
        return Err(Fault::new("QuotaExceededError", "Worker identifier space exhausted"));
    }
    let id = id | WORKER_BIT;
    let creds = if matches!(kind, Kind::Classic) { Creds::SameOrigin } else { requested };
    let blob = (url.scheme() == "blob").then(|| host.blob_snapshot(&url).ok_or("Blob URL is unavailable"));
    host.enqueue(Task::Worker(Op::Start(Start { id, url, kind, name, creds, blob })));
    Ok(id)
}

pub(crate) fn post(host: &FrameHost, id: u32, bytes: Vec<u8>, ports: Vec<u32>) -> Result<bool, Fault> {
    if !is_id(id) || !host.active.get() {
        return Ok(false);
    }
    let wire = Wire::new(host, bytes, ports)?;
    let target = Key { frame: id, epoch: host.key.epoch };
    if !host.hub.offer_ports(host.key, target, &wire.ports) {
        return Ok(false);
    }
    host.enqueue(Task::Worker(Op::Post(id, wire)));
    Ok(true)
}
pub(crate) fn end(host: &FrameHost, id: u32) {
    if !is_id(id) || !host.active.get() {
        return;
    }
    let mut canceled = false;
    let mut tasks = host.hub.tasks.borrow_mut();
    tasks.retain(|(owner, task)| {
        if *owner != host.key {
            return true;
        }
        match task {
            Task::Worker(Op::Start(start)) if start.id == id => {
                canceled = true;
                false
            }
            Task::Worker(Op::Post(target, _)) if *target == id => false,
            _ => true,
        }
    });
    if !canceled {
        tasks.push_back((host.key, Task::Worker(Op::End(id))));
    }
    drop(tasks);
    if canceled {
        host.hub.remove_port_routes(Key { frame: id, epoch: host.key.epoch });
    }
}
pub(crate) fn send(host: &FrameHost, bytes: Vec<u8>, ports: Vec<u32>) -> Result<bool, Fault> {
    if !host.active.get() {
        return Ok(false);
    }
    host.enqueue(Task::Worker(Op::Send(Wire::new(host, bytes, ports)?)));
    Ok(true)
}
pub(crate) fn close(host: &FrameHost) {
    if !host.active.get() {
        return;
    }
    host.hub.timers.borrow_mut().clear(host.key);
    let mut tasks = host.hub.tasks.borrow_mut();
    if tasks.iter().any(|(owner, task)| *owner == host.key && matches!(task, Task::Worker(Op::Close))) {
        return;
    }
    tasks.retain(|(_, task)| !matches!(task, Task::Worker(Op::Post(target, _)) if *target == host.key.frame));
    tasks.push_back((host.key, Task::Worker(Op::Close)));
}
pub(crate) fn report(host: &FrameHost, message: String, filename: String, line: u32) {
    if !host.active.get() {
        return;
    }
    let mut tasks = host.hub.tasks.borrow_mut();
    if tasks.len() >= MAX_MESSAGES {
        return;
    }
    let bounded = |text: String, limit| {
        if text.len() <= limit { text } else { text[..text.floor_char_boundary(limit)].to_owned() }
    };
    let message = bounded(message, 8192);
    let filename = bounded(filename, 2048);
    tasks.push_back((host.key, Task::Worker(Op::Error { message, filename, line })));
}

fn script_request(host: &FrameHost, url: Url, creds: Creds, referrer: Url) -> Request {
    let mode = if url.scheme() == "data" { Mode::Cors } else { Mode::SameOrigin };
    let mut req = host.request("GET".into(), url, "script");
    req.mode = mode;
    req.creds = creds;
    req.referrer = Some(referrer);
    req.timeout = SCRIPT_LIMIT;
    req
}

fn read_script(
    host: &FrameHost,
    response: Result<(Head, Vec<u8>), String>,
    json: bool,
) -> Result<(Url, String), String> {
    let (head, body) = response?;
    if !allowed(host, &head.url) {
        return Err("Worker script redirected to a different origin".into());
    }
    let source = module_text(&head, body, json)?;
    Ok((head.url, source))
}

pub(crate) fn import(host: &FrameHost, input: &str) -> Result<(Url, String), Fault> {
    host.live().map_err(|error| Fault::new("InvalidStateError", error))?;
    let base = host.url.borrow().clone();
    let url = resolve(input, &base).map_err(|error| Fault::new("SyntaxError", error))?;
    if !allowed(host, &url) {
        return Err(Fault::new("NetworkError", "Imported worker script must be same-origin"));
    }
    read_script(host, host.fetch_now(script_request(host, url, Creds::SameOrigin, base)), false)
        .map_err(|error| Fault::new("NetworkError", error))
}

struct WorkerHost {
    frame: Rc<FrameHost>,
    creds: Creds,
}
impl Host for WorkerHost {
    fn dom_event(&self, _: HostEvent) {}
    fn resolve_module(&self, spec: &str, base: &str) -> Result<String, String> {
        let name = self.frame.resolve_module(spec, base)?;
        let url = Url::parse(&name).map_err(|e| e.to_string())?;
        if !allowed(&self.frame, &url) {
            return Err("Imported worker module must be same-origin".into());
        }
        Ok(name)
    }
    fn module_source(&self, url: &str, referrer: &str) -> Result<String, String> {
        let frame = &self.frame;
        frame.live()?;
        let url = Url::parse(url).map_err(|error| error.to_string())?;
        if !allowed(frame, &url) {
            return Err("Imported worker module must be same-origin".into());
        }
        let base = Url::parse(referrer).unwrap_or_else(|_| frame.url.borrow().clone());
        let req = script_request(frame, url.clone(), self.creds, base);
        let (final_url, source) = read_script(frame, frame.fetch_now(req), js::loading_json_module())?;
        if final_url != url {
            frame.module_bases.borrow_mut().insert(url, final_url);
        }
        Ok(source)
    }
    fn log(&self, level: &str, text: &str) {
        self.frame.log(level, text);
    }
    fn any(self: Rc<Self>) -> Rc<dyn Any> {
        self.frame.clone()
    }
}

enum Startup {
    Fetching,
    Module,
    Ready,
}
struct Worker {
    parent: Key,
    host: Rc<WorkerHost>,
    kind: Kind,
    name: String,
    startup: Startup,
    realm: Option<Realm>,
    inbox: VecDeque<Wire>,
    sockets: HashMap<u32, WsHandle>,
}

#[derive(Default)]
pub(super) struct Workers(HashMap<FrameId, Worker>);

impl Page {
    pub(super) fn worker_realm(&self, id: FrameId) -> Option<&Realm> {
        self.workers.as_ref()?.0.get(&id)?.realm.as_ref()
    }

    pub(super) fn worker_sockets(&self, id: FrameId) -> Option<&HashMap<u32, WsHandle>> {
        Some(&self.workers.as_ref()?.0.get(&id)?.sockets)
    }

    pub(super) fn worker_sockets_mut(&mut self, id: FrameId) -> Option<&mut HashMap<u32, WsHandle>> {
        Some(&mut self.workers.as_mut()?.0.get_mut(&id)?.sockets)
    }

    pub(super) fn pending_workers(&self) -> usize {
        self.workers
            .as_ref()
            .map_or(0, |workers| workers.0.values().filter(|worker| matches!(worker.startup, Startup::Module)).count())
    }

    pub(super) fn worker_task(&mut self, key: Key, op: Op) {
        match op {
            Op::Start(start) => self.start_worker(key, start),
            Op::Post(id, wire) => {
                let Some(worker) =
                    self.workers.as_mut().and_then(|workers| workers.0.get_mut(&id)).filter(|w| w.parent == key)
                else {
                    return;
                };
                if matches!(worker.startup, Startup::Ready) {
                    let (bytes, ports) = wire.take();
                    let message = Arg::Message(Rc::new(bytes));
                    if ports.is_empty() {
                        let _ = self.hook(id, "workerMessage", &[message]);
                    } else {
                        let ports = json!(ports);
                        let _ =
                            self.hook(id, "workerMessage", &[message, Arg::Json(&ports), Arg::Num(key.frame as f64)]);
                    }
                } else {
                    worker.inbox.push_back(wire);
                }
            }
            Op::End(id) => {
                if self.workers.as_ref().and_then(|workers| workers.0.get(&id)).is_some_and(|w| w.parent == key) {
                    self.drop_worker(id);
                }
            }
            Op::Send(wire) => {
                if let Some(parent) = self.parent_of_worker(key.frame) {
                    let (bytes, ports) = wire.take();
                    if self.hub.offer_ports(key, parent, &ports) {
                        let id = Arg::Num(key.frame as f64);
                        let message = Arg::Message(Rc::new(bytes));
                        if ports.is_empty() {
                            let _ = self.hook(parent.frame, "worker", &[id, Arg::Str("message"), message]);
                        } else {
                            let ports = json!(ports);
                            let _ = self.hook(
                                parent.frame,
                                "worker",
                                &[id, Arg::Str("message"), message, Arg::Json(&ports), Arg::Num(key.frame as f64)],
                            );
                        }
                    } else {
                        for token in ports {
                            let _ = self.hook(
                                key.frame,
                                "port",
                                &[
                                    Arg::Num(f64::from(token)),
                                    Arg::Str("close"),
                                    Arg::Null,
                                    Arg::Num(f64::from(parent.frame)),
                                ],
                            );
                        }
                    }
                }
            }
            Op::Close => {
                if let Some(parent) = self.parent_of_worker(key.frame) {
                    self.drop_worker(key.frame);
                    let _ = self.hook(parent.frame, "worker", &[Arg::Num(key.frame as f64), Arg::Str("close")]);
                }
            }
            Op::Error { message, filename, line } => {
                if let Some(parent) = self.parent_of_worker(key.frame) {
                    self.worker_error(parent, key.frame, &message, &filename, line);
                }
            }
        }
    }

    fn parent_of_worker(&self, id: FrameId) -> Option<Key> {
        let parent = self.workers.as_ref()?.0.get(&id)?.parent;
        self.hub.host(parent.frame).filter(|host| host.key == parent).map(|_| parent)
    }

    fn worker_error(&self, parent: Key, id: FrameId, error: &str, url: &str, line: u32) {
        let payload = json!({"message":error, "filename":url, "lineno":line, "colno":0});
        let _ = self.hook(parent.frame, "worker", &[Arg::Num(id as f64), Arg::Str("error"), Arg::Json(&payload)]);
    }

    fn start_worker(&mut self, parent: Key, start: Start) {
        let Some(owner) = self.hub.host(parent.frame).filter(|h| h.key == parent) else { return };
        let Start { id, url, kind, name, creds, blob } = start;
        let workers = self.workers.get_or_insert_with(Box::default);
        if workers.0.len() >= MAX_WORKERS || workers.0.contains_key(&id) {
            self.hub.remove_port_routes(Key { frame: id, epoch: parent.epoch });
            self.worker_error(parent, id, "Worker limit exceeded", url.as_str(), 0);
            let _ = self.hook(parent.frame, "worker", &[Arg::Num(id as f64), Arg::Str("close")]);
            return;
        }
        let key = Key { frame: id, epoch: parent.epoch };
        let creator_url = without_fragment(&owner.url.borrow());
        let frame = Rc::new(FrameHost {
            key,
            parent: None,
            owner: None,
            doc: owner.doc,
            dom: self.dom.clone(),
            hub: self.hub.clone(),
            active: Cell::new(true),
            context: Cell::new(None),
            url: RefCell::new(url.clone()),
            origin: RefCell::new(owner.origin.borrow().clone()),
            base_fallback: None,
            base_cache: RefCell::default(),
            referrer: creator_url.to_string(),
            charset: Cell::new("UTF-8"),
            modified: RefCell::default(),
            inherited_network: !owner.can_read_file(),
            sandbox_origin: owner.sandbox_origin,
            sandbox_allow: owner.sandbox_allow,
            scripts: true,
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
            history: RefCell::new(History::new(url.clone(), key.epoch)),
            when: Instant::now(),
            epoch_ms: time_ms(),
        });
        self.hub.hosts.borrow_mut().insert(id, Rc::downgrade(&frame));
        let host = Rc::new(WorkerHost { frame: frame.clone(), creds });
        workers.0.insert(
            id,
            Worker {
                parent,
                host,
                kind,
                name,
                startup: Startup::Fetching,
                realm: None,
                inbox: VecDeque::new(),
                sockets: HashMap::new(),
            },
        );
        if let Some(blob) = blob {
            let response = blob.map_err(String::from).and_then(|blob| {
                if blob.bytes.len() > MAX_MESSAGE_BYTES {
                    return Err("Worker script exceeds 64 MB".into());
                }
                let head = Head {
                    status: 200,
                    status_text: "OK".into(),
                    url: url.clone(),
                    headers: vec![("content-type".into(), blob.mime.clone())],
                    kind: RespKind::Basic,
                    redirected: false,
                };
                let bytes = Rc::try_unwrap(blob)
                    .map_or_else(|blob| blob.bytes.clone(), |mut blob| std::mem::take(&mut blob.bytes));
                Ok((head, bytes))
            });
            let (status, bytes) = response.as_ref().map_or((0, 0), |(head, bytes)| (head.status, bytes.len()));
            frame.enqueue(Task::RequestLog(ReqLog { method: "GET".into(), url: url.into(), status, ms: 0, bytes }));
            self.worker_script(id, response);
            return;
        }
        let request = script_request(&frame, url.clone(), creds, creator_url);
        let resource = ResourceKey::new(url, kind.resource(), None);
        self.start_request(id, self.hub.id(), request, Purpose::Resource(resource, None, Vec::new()));
    }

    pub(super) fn worker_script(&mut self, id: FrameId, response: Result<(Head, Vec<u8>), String>) {
        let Some(worker) = self.workers.as_mut().and_then(|workers| workers.0.get_mut(&id)) else { return };
        let host = worker.host.clone();
        let name = std::mem::take(&mut worker.name);
        let kind = worker.kind;
        let (url, source) = match read_script(&host.frame, response, false) {
            Ok(script) => script,
            Err(error) => {
                self.fail_worker(id, &error);
                return;
            }
        };
        *host.frame.url.borrow_mut() = url.clone();
        self.set_js_deadline(Some(self.script_deadline()));
        let result = self.js.as_ref().expect("worker owner realm").worker_realm(host, &name, kind.as_str());
        self.set_js_deadline(None);
        let realm = match result {
            Ok(realm) => realm,
            Err(error) => {
                self.fail_worker(id, &error);
                return;
            }
        };
        self.set_js_deadline(Some(self.script_deadline()));
        let result = match kind {
            Kind::Classic => realm.eval_classic(&source, url.as_str(), None).map(|()| false),
            Kind::Module => realm.eval_module_pending(&source, url.as_str()),
        };
        self.set_js_deadline(None);
        let Some(worker) = self.workers.as_mut().and_then(|workers| workers.0.get_mut(&id)) else { return };
        worker.realm = Some(realm);
        match result {
            Ok(true) => worker.startup = Startup::Module,
            Ok(false) => self.ready_worker(id),
            Err(error) => self.fail_worker(id, &error),
        }
    }

    pub(super) fn step_workers(&mut self) -> bool {
        let Some(workers) = self.workers.as_ref() else { return false };
        let result = workers.0.iter().filter(|(_, worker)| matches!(worker.startup, Startup::Module)).find_map(
            |(&id, worker)| {
                let realm = worker.realm.as_ref()?;
                self.set_js_deadline(Some(self.script_deadline()));
                let result = realm.poll_module(worker.host.frame.url.borrow().as_str());
                self.set_js_deadline(None);
                match result {
                    Ok(false) => None,
                    result => Some((id, result)),
                }
            },
        );
        match result {
            Some((id, Ok(_))) => self.ready_worker(id),
            Some((id, Err(error))) => self.fail_worker(id, &error),
            None => return false,
        }
        true
    }

    fn ready_worker(&mut self, id: FrameId) {
        let Some(worker) = self.workers.as_mut().and_then(|workers| workers.0.get_mut(&id)) else { return };
        worker.startup = Startup::Ready;
        let parent = worker.parent;
        let mut tasks = self.hub.tasks.borrow_mut();
        if tasks.iter().any(|(key, task)| {
            key.frame == id && matches!(task, Task::Worker(Op::Close))
                || matches!(task, Task::Worker(Op::End(target)) if *target == id)
        }) {
            worker.inbox.clear();
            return;
        }
        while let Some(wire) = worker.inbox.pop_back() {
            tasks.push_front((parent, Task::Worker(Op::Post(id, wire))));
        }
    }

    fn fail_worker(&mut self, id: FrameId, error: &str) {
        if let Some(parent) = self.parent_of_worker(id) {
            let url = self.hub.host(id).map_or_else(String::new, |host| host.loc());
            let (file, line) = js::error_location(error);
            let file = if file.is_empty() { &url } else { file };
            let report = if self.worker_realm(id).is_some() {
                !matches!(
                    self.hook(id, "workerError", &[Arg::Str(error), Arg::Str(file), Arg::Num(line as f64)]),
                    Ok(Ret::Bool(false))
                )
            } else {
                true
            };
            if report {
                self.worker_error(parent, id, error, file, line);
            }
            self.drop_worker(id);
            let _ = self.hook(parent.frame, "worker", &[Arg::Num(id as f64), Arg::Str("close")]);
        } else {
            self.drop_worker(id);
        }
    }

    pub(super) fn remove_workers(&mut self, parent: Key) {
        let Some(workers) = self.workers.as_ref() else { return };
        let children: Vec<_> =
            workers.0.iter().filter_map(|(&id, worker)| (worker.parent == parent).then_some(id)).collect();
        for id in children {
            self.drop_worker(id);
        }
    }

    fn drop_worker(&mut self, id: FrameId) {
        let Some(workers) = self.workers.as_mut() else { return };
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            let Some(worker) = workers.0.remove(&id) else { continue };
            let host = &worker.host.frame;
            let key = host.key;
            todo.extend(workers.0.iter().filter_map(|(&child, worker)| (worker.parent == key).then_some(child)));
            host.active.set(false);
            host.context.set(None);
            self.hub.hosts.borrow_mut().remove(&id);
            self.hub.timers.borrow_mut().clear(key);
            self.hub.remove_port_routes(key);
            self.pending.retain(|_, pending| {
                if pending.frame != key {
                    return true;
                }
                if let Some(abort) = pending.abort.take() {
                    abort.abort();
                }
                false
            });
            for handle in worker.sockets.into_values() {
                handle.close(1001, String::new());
            }
            self.hub.blobs.borrow_mut().retain(|_, blob| blob.owner != key);
            self.hub.tasks.borrow_mut().retain(|(owner, task)| {
                (*owner != key || task.persists())
                    && !matches!(task, Task::Worker(Op::Post(target, _) | Op::End(target)) if *target == id)
            });
        }
        if workers.0.is_empty() {
            self.workers = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn page() -> Page {
        let client = net::Client::new(Arc::new(Mutex::new(net::cookies::Jar::default())));
        let profile = Arc::new(Profile::new(client, Arc::new(Mutex::new(Storage::default()))));
        let (tx, rx) = mpsc::channel();
        Page::new(profile, tx, rx)
    }

    #[test]
    fn messages_cross_a_separate_realm_with_fetch_and_timers() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            globalThis.onlyWindow = 7;
            const source = `
                queueMicrotask(() => { onmessage = async ({data}) => {
                    const text = await (await fetch('data:text/plain,worker')).text();
                    setTimeout(() => postMessage({
                        isolated: typeof document === 'undefined' && typeof window === 'undefined' &&
                            typeof onlyWindow === 'undefined' && self instanceof DedicatedWorkerGlobalScope,
                        cycle: data === data.self, byte: new Uint8Array(data.buffer)[0], text, name
                    }), 0);
                }; });
            `;
            new Promise((resolve, reject) => {
                const w = new Worker('data:application/javascript,' + encodeURIComponent(source), {name:'separate'});
                w.onmessage = e => { w.terminate(); resolve(e.data); };
                w.onerror = e => reject(Error(e.message));
                const data = {buffer:new Uint8Array([23]).buffer};
                data.self = data;
                w.postMessage(data);
            })
        "#,
                Duration::from_secs(3),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(&result).unwrap(),
            json!({
                "isolated":true, "cycle":true, "byte":23, "text":"worker", "name":"separate",
            })
        );
    }

    #[test]
    fn worker_snapshots_blob_url_and_transfers_queued_ports_and_streams() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            (async () => {
              const url = URL.createObjectURL(new Blob([`
                onmessage = async ({data, ports}) => {
                  const reader = data.stream.getReader();
                  const first = await reader.read(), last = await reader.read();
                  ports[0].onmessage = e => ports[0].postMessage([
                    data.port === ports[0], new Uint8Array(data.bytes)[0],
                    first.value, last.done, e.data
                  ]);
                };
              `], {type:'text/javascript'}));
              const worker = new Worker(url);
              URL.revokeObjectURL(url);
              const channel = new MessageChannel(), bytes = new Uint8Array([19]).buffer;
              const stream = new ReadableStream({start(c) { c.enqueue('chunk'); c.close(); }});
              const result = new Promise((resolve, reject) => {
                channel.port1.onmessage = e => resolve(e.data);
                worker.onerror = e => reject(Error(e.message));
              });
              worker.postMessage({port:channel.port2, bytes, stream}, [channel.port2, bytes, stream]);
              channel.port1.postMessage('before adoption');
              const delivered = await result;
              worker.terminate();
              const stale = await new Promise(resolve => {
                const unavailable = new Worker(url);
                unavailable.onerror = e => { e.preventDefault(); resolve(e.message.includes('unavailable')); };
                unavailable.onmessage = () => resolve(false);
              });
              let rejected = false;
              try { channel.port1.postMessage(null, [channel.port2]); }
              catch (error) { rejected = error.name === 'DataCloneError'; }
              return [delivered, bytes.byteLength, stream.locked, rejected, stale];
            })()
        "#,
                Duration::from_secs(3),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(&result).unwrap(),
            json!([[true, 19, "chunk", true, "before adoption"], 0, true, true, true])
        );
    }

    #[test]
    fn stream_upload_consumption_rejects_abort_and_locked_requests() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            (async () => {
              let canceled;
              const abort = new AbortController();
              const stream = new ReadableStream({cancel(reason) { canceled = reason; }});
              const request = new Request('data:text/plain,accepted', {method:'POST', body:stream, duplex:'half'});
              const pending = fetch(request, {signal:abort.signal});
              queueMicrotask(() => abort.abort('upload stopped'));
              let reason;
              try { await pending; } catch (error) { reason = error; }
              const body = new ReadableStream({start(c) { c.enqueue(new Uint8Array([65,66])); c.close(); }});
              const source = new Request('data:text/plain,unused', {method:'POST', body, duplex:'half'});
              const clone = source.clone();
              const values = await Promise.all([source.text(), clone.text()]);
              let rejected = false;
              try { source.clone(); } catch (error) { rejected = error instanceof TypeError; }
              return [reason, canceled, request.bodyUsed, values, rejected];
            })()
        "#,
                Duration::from_secs(3),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Json>(&result).unwrap(),
            json!(["upload stopped", "upload stopped", true, ["AB", "AB"], true])
        );
    }

    #[test]
    fn termination_releases_timers_and_document_removal_closes_workers() {
        let mut page = page();
        let result = page.eval(r#"
            const src = 'setInterval(() => {}, 60000); postMessage(1)';
            globalThis.w = new Worker('data:application/javascript,' + encodeURIComponent(src));
            new Promise((resolve, reject) => { w.onmessage = e => resolve(e.data); w.onerror = e => reject(Error(e.message)); })
        "#, Duration::from_secs(3)).unwrap();
        assert_eq!(result, "1");
        assert!(page.hub.timers.borrow().ordered.values().any(|timer| is_id(timer.owner.frame)));
        let id = *page.workers.as_ref().unwrap().0.keys().next().unwrap();
        let host = page.hub.host(id).unwrap();
        host.fetch(FetchOptions {
            url: "data:text/plain,pending".into(),
            method: "GET".into(),
            headers: Vec::new(),
            body: None,
            mode: "cors".into(),
            creds: "same-origin".into(),
            redirect: "follow".into(),
            referrer: None,
            keepalive: true,
        })
        .unwrap();
        page.drive();
        assert!(page.pending.values().any(|pending| pending.frame == host.key));
        page.eval("w.terminate()", Duration::from_secs(1)).unwrap();
        page.drive();
        assert!(page.workers.is_none());
        assert!(!page.hub.timers.borrow().ordered.values().any(|timer| is_id(timer.owner.frame)));
        assert!(page.pending.values().all(|pending| pending.frame != host.key));

        page.eval(r#"
            const url = 'data:application/javascript,postMessage(2)';
            globalThis.w = new Worker(url);
            new Promise((resolve, reject) => { w.onmessage = e => resolve(e.data); w.onerror = e => reject(Error(e.message)); })
        "#, Duration::from_secs(3)).unwrap();
        assert!(page.workers.is_some());
        page.remove_frame(0, false);
        assert!(page.workers.is_none());
        assert!(!page.hub.hosts.borrow().keys().copied().any(is_id));
    }

    #[test]
    fn classic_worker_imports_script_into_its_global() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            const path = 'data:application/javascript,globalThis.imported%20%3D%206';
            const source = `importScripts(${JSON.stringify(path)}); postMessage(imported); close();`;
            new Promise((resolve, reject) => {
                const w = new Worker('data:application/javascript,' + encodeURIComponent(source));
                w.onmessage = e => resolve(e.data);
                w.onerror = e => reject(Error(e.message));
            })
        "#,
                Duration::from_secs(3),
            )
            .unwrap();
        assert_eq!(result, "6");
    }

    #[test]
    fn module_worker_delivers_queued_messages_after_top_level_await() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            const dep = 'data:application/javascript,export%20const%20value%20%3D%206';
            const source = `import {value} from ${JSON.stringify(dep)};
                await new Promise(resolve => setTimeout(resolve, 0));
                onmessage = e => { postMessage(value + e.data); close(); };`;
            new Promise((resolve, reject) => {
                const w = new Worker('data:application/javascript,' + encodeURIComponent(source), {type:'module'});
                w.onmessage = e => resolve(e.data);
                w.onerror = e => reject(Error(e.message));
                w.postMessage(4);
            })
        "#,
                Duration::from_secs(3),
            )
            .unwrap();
        assert_eq!(result, "10");
        page.drive();
        assert!(page.workers.is_none());
    }

    #[test]
    fn termination_before_start_does_not_load_the_script() {
        let mut page = page();
        page.eval(
            r#"
            const w = new Worker('data:application/javascript,throw%20Error(7)');
            w.terminate();
        "#,
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(page.pending.is_empty());
        assert!(page.workers.is_none());
    }

    #[test]
    fn rejects_cross_origin_worker_script_synchronously() {
        let mut page = page();
        let result = page
            .eval(
                r#"
            try { new Worker('https://test.invalid/blocked.js'); 'allowed'; }
            catch (error) { error.name; }
        "#,
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(result, "SecurityError");
        assert!(page.workers.is_none());
    }
}
