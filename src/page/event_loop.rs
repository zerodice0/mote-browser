use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static LIVE_SOCKETS: AtomicUsize = AtomicUsize::new(0);

struct SocketPermit(Arc<AtomicUsize>);

impl SocketPermit {
    fn acquire(tab: &Arc<AtomicUsize>) -> Option<Self> {
        let increment = |count: &AtomicUsize, max| {
            count.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| (value < max).then(|| value + 1)).is_ok()
        };
        if !increment(tab, 64) {
            return None;
        }
        if !increment(&LIVE_SOCKETS, 256) {
            tab.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        Some(Self(tab.clone()))
    }
}

impl Drop for SocketPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
        LIVE_SOCKETS.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct TimerVisits {
    quiet: HashMap<u64, u8>,
    chain_until: Option<Instant>,
}
impl TimerVisits {
    fn parent_quiet(&self, timer: Timer) -> u8 {
        timer.parent.and_then(|serial| self.quiet.get(&serial).copied()).unwrap_or(0)
    }
    fn accepts(&self, timer: Timer, at: Instant) -> bool {
        if timer.kind == TimerKind::Task {
            return true;
        }
        if timer.kind == TimerKind::Timeout && timer.action_until.is_some_and(|end| at <= end) {
            return true;
        }
        if self.parent_quiet(timer) >= 2 {
            return false;
        }
        let chained = timer.chained || matches!(timer.kind, TimerKind::Interval | TimerKind::Animation);
        !chained || self.chain_until.is_none_or(|end| at <= end)
    }

    fn next(&self, timers: &Timers, now: Instant) -> Option<Instant> {
        timers.ordered.range(..=(now + ACTION_TIMER, u64::MAX)).find_map(|(&(at, _), &timer)| {
            (self.accepts(timer, at)
                && (at <= now + NEAR_TIMER
                    || timer.kind == TimerKind::Animation
                    || timer.kind == TimerKind::Timeout && timer.action_until.is_some_and(|end| at <= end)))
            .then_some(at)
        })
    }

    fn note(&mut self, timer: Timer, changed: bool, may_have_children: bool) {
        if timer.callback.is_some() && !changed && may_have_children {
            self.quiet.insert(timer.serial, self.parent_quiet(timer).saturating_add(1));
        }
    }
}

impl Page {
    fn complete_resource(&mut self, id: FrameId, key: ResourceKey, reply: Result<(Head, Vec<u8>), String>) {
        if worker::is_id(id) {
            return self.worker_script(id, reply);
        }
        self.resources_arrived = self.resources_arrived.wrapping_add(1);
        let resource = match reply {
            Ok((head, body)) if (200..300).contains(&head.status) => {
                let opaque = matches!(head.kind, RespKind::Opaque | RespKind::OpaqueRedirect);
                let cross = !matches!(head.kind, RespKind::Basic);
                let text = if key.kind == ResourceKind::Module {
                    module_text(&head, body, false)
                } else if let Err(error) = loader::check_resource_type(&head, key.kind, cross) {
                    Err(error)
                } else {
                    Ok(net::decode_text_owned(body, header(&head.headers, "content-type"), false))
                };
                match text {
                    Ok(text) => {
                        let imports = if key.kind == ResourceKind::Module { import_ranges(&text) } else { Vec::new() };
                        Resource::Ready {
                            text: Rc::new(text),
                            base: head.url,
                            arrived: self.resources_arrived,
                            opaque,
                            imports,
                        }
                    }
                    Err(error) => Resource::Failed(error),
                }
            }
            Ok((head, _)) => Resource::Failed(format!("HTTP {}: {}", head.status, head.url)),
            Err(error) => Resource::Failed(error),
        };
        self.install_resource(id, key, resource);
    }

    fn install_resource(&mut self, id: FrameId, key: ResourceKey, resource: Resource) {
        let Some(frame) = self.frames.get_mut(&id) else { return };
        if let Some((_, budget)) = frame.speculative.get_mut(&key) {
            let bytes = match &resource {
                Resource::Ready { text, imports, .. } => {
                    text.capacity().saturating_add(imports.capacity() * std::mem::size_of::<std::ops::Range<usize>>())
                }
                _ => 0,
            };
            if !budget.grow(bytes.saturating_sub(budget.bytes)) {
                frame.speculative.remove(&key);
                frame.resources.remove(&key);
                return;
            }
        }
        let deps = if key.kind == ResourceKind::Module
            && frame.modules_started
            && let Resource::Ready { text, base, imports, .. } = &resource
        {
            let map = frame.host.modules.borrow();
            imports
                .iter()
                .filter_map(|range| map.resolve(&text[range.clone()], base).ok())
                .map(|url| ResourceKey::new(url, ResourceKind::Module, key.cross))
                .collect()
        } else {
            Vec::new()
        };
        if key.kind == ResourceKind::Module && key.cross == Some(false) {
            match &resource {
                Resource::Ready { text, base, .. } => {
                    if *base != key.url {
                        frame.host.module_bases.borrow_mut().insert(key.url.clone(), base.clone());
                    }
                    frame.host.sources.borrow_mut().insert(key.url.clone(), Ok(text.clone()));
                }
                Resource::Failed(error) => {
                    frame.host.sources.borrow_mut().insert(key.url.clone(), Err(error.clone()));
                }
                _ => {}
            }
        }
        frame.resources.insert(key, resource);
        for dep in deps {
            self.preload_resource(id, dep);
        }
    }

    pub(super) fn record_request(&mut self, log: ReqLog) {
        if self.logs.len() == LOG_LIMIT {
            self.logs.pop_front();
        }
        self.logs.push_back(log);
    }

    fn net_event(&mut self, frame: FrameId, req: u32, chunk: Chunk) {
        if !self.pending.get(&req).is_some_and(|pending| pending.frame.frame == frame && self.live_key(pending.frame)) {
            return;
        }
        let Some(mut pending) = self.pending.remove(&req) else { return };
        if let (Purpose::Resource(key, _, _), Chunk::Data(bytes)) = (&pending.purpose, &chunk)
            && let Some(frame) = self.frames.get_mut(&frame)
            && let Some((_, budget)) = frame.speculative.get_mut(key)
            && !budget.grow(bytes.len())
        {
            frame.resources.remove(key);
            frame.speculative.remove(key);
            return;
        }
        match &chunk {
            Chunk::Head(head) => pending.log.status = head.status,
            Chunk::Data(bytes) => pending.log.bytes = pending.log.bytes.saturating_add(bytes.len()),
            _ => {}
        }
        let terminal = matches!(chunk, Chunk::End | Chunk::Error(_));
        match (&mut pending.purpose, chunk) {
            (Purpose::Document, Chunk::Head(head)) => self.document_head(frame, head),
            (Purpose::Document, Chunk::Data(bytes)) => self.document_data(frame, &bytes, false),
            (Purpose::Document, Chunk::End) => self.document_data(frame, &[], true),
            (Purpose::Document, Chunk::Error(err)) => self.document_error(frame, &err),
            (Purpose::Resource(_, response, _), Chunk::Head(head)) => *response = Some(head),
            (Purpose::Resource(_, _, body), Chunk::Data(bytes)) => {
                if body.is_empty() {
                    *body = bytes;
                } else {
                    body.extend_from_slice(&bytes);
                }
            }
            (Purpose::Resource(key, response, body), Chunk::End) => {
                let result = response
                    .take()
                    .map(|head| (head, std::mem::take(body)))
                    .ok_or_else(|| "Response has no headers".into());
                self.complete_resource(frame, key.clone(), result);
            }
            (Purpose::Resource(key, _, _), Chunk::Error(error)) => {
                self.complete_resource(frame, key.clone(), Err(error))
            }
            (Purpose::Fetch { opaque, stream, .. }, Chunk::Head(head)) => {
                *opaque = matches!(head.kind, RespKind::Opaque | RespKind::OpaqueRedirect);
                *stream = header(&head.headers, "content-type").is_some_and(|content| {
                    content.split(';').next().is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
                });
                let info = response_info(&head);
                let _ = self.hook(frame, "net", &[Arg::Num(req as f64), Arg::Str("head"), Arg::Json(&info)]);
            }
            (Purpose::Fetch { opaque: false, .. }, Chunk::Data(bytes)) => {
                let _ = self.hook(frame, "net", &[Arg::Num(req as f64), Arg::Str("data"), Arg::Bytes(bytes)]);
            }
            (Purpose::Fetch { opaque: true, .. }, Chunk::Data(_)) => {}
            (Purpose::Fetch { .. }, Chunk::End) => {
                let _ = self.hook(frame, "net", &[Arg::Num(req as f64), Arg::Str("end")]);
            }
            (Purpose::Fetch { .. }, Chunk::Error(error)) => {
                let _ = self.hook(frame, "net", &[Arg::Num(req as f64), Arg::Str("error"), Arg::Str(&error)]);
            }
        }
        if terminal {
            self.record_completed(pending);
        } else {
            self.pending.insert(req, pending);
        }
    }

    fn record_completed(&mut self, mut pending: Pending) {
        pending.abort = None;
        pending.module = None;
        pending.log.ms = pending.began.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let log = std::mem::replace(
            &mut pending.log,
            ReqLog { method: String::new(), url: String::new(), status: 0, ms: 0, bytes: 0 },
        );
        self.record_request(log);
    }

    fn module_event(&mut self, id: FrameId, req: u32) {
        if !self.pending.get(&req).is_some_and(|p| p.frame.frame == id && self.live_key(p.frame)) {
            return;
        }
        let Some(mut pending) = self.pending.remove(&req) else { return };
        let (Some(flight), Purpose::Resource(key, ..)) = (&pending.module, &pending.purpose) else { return };
        let Some(frame) = self.frames.get_mut(&id) else { return };
        if flight.promoted.get() {
            frame.speculative.remove(key);
        }

        let mut body = flight.body.borrow_mut();
        if body.reply.is_none() {
            let Ok(chunk) = flight.input.try_recv() else {
                drop(body);
                self.pending.insert(req, pending);
                return;
            };
            if let Chunk::Data(bytes) = &chunk
                && let Some((_, budget)) = frame.speculative.get_mut(key)
                && !budget.grow(bytes.len())
            {
                frame.speculative.remove(key);
                frame.resources.remove(key);
                frame.host.module_flights.borrow_mut().remove(&key.url);
                return;
            }
            body.push(chunk);
        }
        pending.log.status = body.status;
        pending.log.bytes = body.bytes;
        let reply = body.reply.take();
        drop(body);
        let Some(reply) = reply else {
            self.pending.insert(req, pending);
            return;
        };
        frame.host.module_flights.borrow_mut().remove(&key.url);
        self.resources_arrived = self.resources_arrived.wrapping_add(1);
        let resource = match reply {
            Ok((base, text)) => Resource::Ready {
                imports: import_ranges(&text),
                text,
                base,
                arrived: self.resources_arrived,
                opaque: false,
            },
            Err(error) => Resource::Failed(error),
        };
        self.install_resource(id, key.clone(), resource);
        self.record_completed(pending);
    }

    fn sockets(&self, id: FrameId) -> Option<&HashMap<u32, WsHandle>> {
        if worker::is_id(id) { self.worker_sockets(id) } else { self.frames.get(&id).map(|frame| &frame.sockets) }
    }

    fn sockets_mut(&mut self, id: FrameId) -> Option<&mut HashMap<u32, WsHandle>> {
        if worker::is_id(id) {
            self.worker_sockets_mut(id)
        } else {
            self.frames.get_mut(&id).map(|frame| &mut frame.sockets)
        }
    }

    fn ws_event(&mut self, id: FrameId, req: u32, event: WsEvent) {
        if !self.sockets(id).is_some_and(|sockets| sockets.contains_key(&req)) {
            return;
        }
        let arg = Arg::Num(req as f64);
        match event {
            WsEvent::Open { protocol } => {
                let payload = json!({ "protocol": protocol });
                let _ = self.hook(id, "ws", &[arg, Arg::Str("open"), Arg::Json(&payload)]);
            }
            WsEvent::Text(text) => {
                let _ = self.hook(id, "ws", &[arg, Arg::Str("text"), Arg::Str(&text)]);
            }
            WsEvent::Binary(bytes) => {
                let _ = self.hook(id, "ws", &[arg, Arg::Str("binary"), Arg::Bytes(bytes)]);
            }
            WsEvent::Close { code, reason, clean } => {
                if let Some(sockets) = self.sockets_mut(id) {
                    sockets.remove(&req);
                }
                let payload = json!({ "code": code, "reason": reason, "clean": clean });
                let _ = self.hook(id, "ws", &[arg, Arg::Str("close"), Arg::Json(&payload)]);
            }
            WsEvent::Error(error) => {
                let _ = self.hook(id, "ws", &[arg, Arg::Str("error"), Arg::Str(&error)]);
            }
        }
    }

    fn live_key(&self, key: Key) -> bool {
        self.hub.host(key.frame).is_some_and(|host| host.key == key)
    }

    fn allow_automatic_navigation(&mut self, frame: FrameId) -> bool {
        let now = Instant::now();
        let burst = self.auto_navigations.entry(frame).or_insert((now, 0));
        if now.saturating_duration_since(burst.0) > NAVIGATION_BURST_WINDOW {
            burst.1 = 0;
        }
        burst.0 = now;
        burst.1 = burst.1.saturating_add(1);
        if burst.1 == 21 {
            self.hub.log("error", "Rapid automatic navigation limit reached");
        }
        burst.1 <= 20
    }

    fn effective_end(&self, timeout: Duration) -> Instant {
        let limit = safe_deadline(timeout);
        self.command_deadline.map_or(limit, |end| end.min(limit))
    }

    pub fn with_command_timeout<T>(&mut self, timeout: Duration, run: impl FnOnce(&mut Self) -> T) -> T {
        let end = self.effective_end(timeout);
        let old = self.command_deadline.replace(end);
        let result = run(self);
        self.command_deadline = old;
        result
    }

    pub(super) fn collect_retired(&mut self, force: bool) {
        if std::mem::take(&mut self.collect_after_nav) || force {
            if let Some(js) = &self.js {
                js.gc();
                if force {
                    js.compress_idle_sources();
                }
            }
            if !self.trim_after_navigation {
                crate::mem::trim();
            }
        }
    }

    fn trim_released_navigation(&mut self) {
        if std::mem::take(&mut self.trim_after_navigation) {
            crate::mem::trim();
        }
    }

    fn task(&mut self, key: Key, task: Task) {
        let id = key.frame;
        if !self.live_key(key) && !task.persists() {
            return;
        }
        match task {
            Task::Nav(target, nav, _budget) => {
                let superseded = self.hub.tasks.borrow().iter().any(|(owner, task)| {
                    self.live_key(*owner) && matches!(task, Task::Nav(frame, ..) if *frame == target)
                });
                if !superseded
                    && self.allow_automatic_navigation(target)
                    && let Err(error) = self.start_navigation(target, nav, None, None)
                {
                    self.hub.log("error", &error);
                }
            }
            Task::Popup(popup) => {
                self.hub.profile.record_popup(&popup);
                self.popups.push(popup);
            }
            Task::Go(delta) => {
                if self.allow_automatic_navigation(id)
                    && let Err(error) = self.navigate_history(id, delta, Some(id))
                {
                    self.hub.log("error", &error);
                }
            }
            Task::Post(target, message, origin, filter, ports, _budget) => {
                if self.hub.host(target.frame).is_some_and(|host| {
                    host.key == target && filter.is_none_or(|origin| origin == *host.origin.borrow())
                }) && (ports.is_empty() || self.live_key(key))
                {
                    let args = [Arg::Message(Rc::new(message)), Arg::Str(&origin), Arg::Num(id as f64)];
                    if ports.is_empty() {
                        let _ = self.hook(target.frame, "message", &args);
                    } else {
                        let [message, origin, source] = args;
                        let ports = json!(ports);
                        let _ = self.hook(target.frame, "message", &[message, origin, source, Arg::Json(&ports)]);
                    }
                } else {
                    self.hub.cancel_port_offer(key, target, &ports);
                }
            }
            Task::Port(target, token, op, ports, _budget) => {
                if self.live_key(target) {
                    let (kind, payload) = match op {
                        PortOp::Adopt(local) => ("adopt", Arg::Num(f64::from(local))),
                        PortOp::Send(wire) => ("send", Arg::Message(Rc::new(wire))),
                        PortOp::Deliver(wire) => ("deliver", Arg::Message(Rc::new(wire))),
                        PortOp::Close => ("close", Arg::Null),
                    };
                    let token = Arg::Num(f64::from(token));
                    let kind = Arg::Str(kind);
                    let source = Arg::Num(f64::from(id));
                    if ports.is_empty() {
                        let _ = self.hook(target.frame, "port", &[token, kind, payload, source]);
                    } else {
                        let ports = json!(ports);
                        let _ = self.hook(target.frame, "port", &[token, kind, payload, source, Arg::Json(&ports)]);
                    }
                } else {
                    self.hub.cancel_port_offer(key, target, &ports);
                }
            }
            Task::PortClosed(token, source) => {
                let _ = self.hook(
                    id,
                    "port",
                    &[Arg::Num(f64::from(token)), Arg::Str("close"), Arg::Null, Arg::Num(f64::from(source))],
                );
            }
            Task::Fetch(req, request, keepalive, _budget) => {
                self.start_request(id, req, request, Purpose::Fetch { opaque: false, keepalive, stream: false })
            }
            Task::BlobFetch(req, method, url, keepalive, blob, _budget) => {
                let now = Instant::now();
                self.pending.insert(
                    req,
                    Pending {
                        frame: key,
                        abort: None,
                        module: None,
                        began: now,
                        purpose: Purpose::Fetch { opaque: false, keepalive, stream: false },
                        render_blocking: false,
                        log: ReqLog { method, url: url.to_string(), status: 0, ms: 0, bytes: 0 },
                    },
                );
                self.hub.queue(key, Task::DeliverBlob(req, url, blob));
            }
            Task::DeliverBlob(req, url, blob) => {
                if !self.pending.contains_key(&req) {
                    return;
                }
                if let Some(blob) = blob.filter(|blob| blob.bytes.len() <= loader::LIMIT) {
                    let mut head = local_head(url);
                    head.headers[0].1 = blob.mime.clone();
                    self.net_event(id, req, Chunk::Head(head));
                    for bytes in blob.bytes.chunks(64 * 1024) {
                        if self.command_expired() {
                            self.net_event(id, req, Chunk::Error("Blob fetch deadline exceeded".into()));
                            return;
                        }
                        self.net_event(id, req, Chunk::Data(bytes.to_vec()));
                    }
                    self.net_event(id, req, Chunk::End);
                } else {
                    self.net_event(
                        id,
                        req,
                        Chunk::Error("Blob URL is unavailable or exceeds the response size limit".into()),
                    );
                }
            }
            Task::Abort(req) => {
                if self.pending.get(&req).is_some_and(|p| p.frame == key && matches!(p.purpose, Purpose::Fetch { .. }))
                {
                    if let Some(abort) = self.pending.get(&req).and_then(Pending::abort_handle) {
                        abort.abort();
                    }
                    self.net_event(id, req, Chunk::Error("AbortError".into()));
                }
            }
            Task::WsOpen(req, mut url, protocols, _budget) => {
                let Some(host) = self.hub.host(id) else { return };
                let mut cookie_url = url.clone();
                let _ = cookie_url.set_scheme(if url.scheme() == "wss" { "https" } else { "http" });
                let _ = url.set_username("");
                let _ = url.set_password(None);
                let Some(permit) = SocketPermit::acquire(&self.hub.socket_count) else {
                    let _ = self.hook(
                        id,
                        "ws",
                        &[Arg::Num(f64::from(req)), Arg::Str("error"), Arg::Str("WebSocket limit exceeded")],
                    );
                    let payload = json!({ "code": 1006, "reason": "", "clean": false });
                    let _ = self.hook(id, "ws", &[Arg::Num(f64::from(req)), Arg::Str("close"), Arg::Json(&payload)]);
                    return;
                };
                let origin = host.origin();
                let same_site = net::cookies::same_site_context(&cookie_url, Some(&origin), Some(&host.top_site()));
                let cookie =
                    self.hub.profile.client.jar().lock().unwrap_or_else(|e| e.into_inner()).header_for_context(
                        &cookie_url,
                        same_site,
                        false,
                    );
                let tx = self.hub.tx.clone();
                let budget = self.hub.inbound_budget.clone();
                let handle = ws::open(
                    url,
                    origin,
                    cookie,
                    protocols,
                    Box::new(move |event| {
                        let _permit = &permit;
                        let bytes = match &event {
                            WsEvent::Text(text) | WsEvent::Error(text) => text.capacity(),
                            WsEvent::Binary(data) => data.capacity(),
                            WsEvent::Open { protocol } => protocol.capacity(),
                            WsEvent::Close { reason, .. } => reason.capacity(),
                        };
                        budget.reserve(bytes, true).is_some_and(|lease| {
                            tx.send(Event::Buffered(Inbound {
                                frame: id,
                                req,
                                lease,
                                payload: InboundPayload::Ws(event),
                            }))
                            .is_ok()
                        })
                    }),
                );
                if let Some(sockets) = self.sockets_mut(id) {
                    sockets.insert(req, handle);
                }
            }
            Task::WsSend(req, payload, _budget) => {
                if let Some(handle) = self.sockets(id).and_then(|sockets| sockets.get(&req)) {
                    match payload {
                        Ok(text) => handle.send_text(text),
                        Err(bytes) => handle.send_binary(bytes),
                    }
                }
            }
            Task::WsClose(req, code, reason) => {
                if let Some(handle) = self.sockets(id).and_then(|sockets| sockets.get(&req)) {
                    handle.close(code, reason);
                }
            }
            Task::Script(draft, asynchronous) => {
                self.prepare_script(id, draft, Some(asynchronous));
            }
            Task::Link(node) => self.sheet(id, node),
            Task::Frame(node) => self.iframe(id, node),
            Task::Write(source, budget) => {
                let host = self.frames[&id].host.clone();
                if !host.writing.get() {
                    self.doc_open(id);
                }
                if let Some(parser) = host.parser.borrow_mut().as_mut() {
                    parser.feed(&source);
                    host.parser_writes.borrow_mut().push(budget);
                }
            }
            Task::Open => self.doc_open(id),
            Task::Close => {
                let host = &self.frames[&id].host;
                if let Some(parser) = host.parser.borrow_mut().as_mut() {
                    parser.end();
                }
                if let Some(frame) = self.frames.get_mut(&id) {
                    frame.loading.ended = true;
                }
            }
            Task::Download(download) => self.downloads.push(download),
            Task::RequestLog(log) => self.record_request(log),
            Task::Worker(op) => self.worker_task(key, op),
        }
    }

    fn doc_open(&mut self, id: FrameId) {
        self.pending
            .retain(|_, p| p.frame.frame != id || !matches!(p.purpose, Purpose::Document | Purpose::Resource(..)));
        let frame = self.frames.get_mut(&id).expect("live frame");
        let host = &frame.host;
        let mut dom = self.dom.borrow_mut();
        while let Some(child) = dom.first_child(host.doc) {
            dom.remove(child);
        }
        drop(dom);
        self.style.borrow_mut().drop_document(host.doc);
        frame.loading = Loading { kind: Content::Html, ..Loading::default() };
        frame.sheets.clear();
        frame.script_users.clear();
        frame.resources.clear();
        frame.speculative.clear();
        frame.images.clear();
        frame.assets_at = None;
        frame.modules_started = false;
        host.started.borrow_mut().clear();
        host.module_flights.borrow_mut().clear();
        *host.parser.borrow_mut() = Some(DocParser::new(self.dom.clone(), host.doc, host.scripts));
        host.parser_writes.borrow_mut().clear();
        host.writing.set(true);
        host.opening.set(false);
        let _ = self.hook(id, "ready", &[Arg::Str("loading")]);
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Net { frame, req, chunk } => self.net_event(frame, req, chunk),
            Event::Module { frame, req } => self.module_event(frame, req),
            Event::Ws { frame, req, event } => self.ws_event(frame, req, event),
            Event::Buffered(Inbound { frame, req, lease, payload }) => {
                drop(lease);
                match payload {
                    InboundPayload::Net(chunk) => self.net_event(frame, req, chunk),
                    InboundPayload::Ws(event) => self.ws_event(frame, req, event),
                }
            }
            Event::Cmd(command) => self.commands.push_back((true, command)),
            Event::Inspect(command) => self.commands.push_back((false, command)),
            Event::Wake => {}
            Event::Stop => self.disconnected = true,
        }
    }

    fn drain_available(&mut self) -> bool {
        let mut progress = false;
        for _ in 0..64 {
            if self.command_expired() {
                break;
            }
            match self.rx.try_recv() {
                Ok(event) => {
                    self.receive(event);
                    progress = true;
                    if self.disconnected || !self.commands.is_empty() {
                        break;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.disconnected = true;
                    break;
                }
            }
        }
        progress
    }

    fn clean_frames(&mut self) {
        let removed: Vec<_> = {
            let dom = self.dom.borrow();
            self.frames
                .values()
                .filter_map(|frame| {
                    let owner = frame.host.owner?;
                    let parent_doc = frame.host.parent.and_then(|id| self.frames.get(&id)).map(|frame| frame.host.doc);
                    (!dom.connected(owner) || parent_doc != dom.document_of(owner)).then_some(frame.host.key.frame)
                })
                .collect()
        };
        for id in removed {
            self.remove_frame(id, true);
        }
    }

    pub(super) fn drive(&mut self) -> bool {
        let mut progress = false;
        for _ in 0..64 {
            if self.disconnected || self.command_expired() {
                break;
            }
            let task = self.hub.tasks.borrow_mut().pop_front();
            if let Some((key, task)) = task {
                self.task(key, task);
                progress = true;
                continue;
            }
            self.clean_frames();
            if self.step_workers() {
                progress = true;
                continue;
            }
            let mut ids = [0; MAX_FRAMES + 1];
            let count = self.frames.len();
            for (place, &id) in ids.iter_mut().zip(self.frames.keys()) {
                *place = id;
            }
            let mut stepped = false;
            for &id in &ids[..count] {
                if self.command_expired() {
                    break;
                }
                if self.frame_step(id) {
                    stepped = true;
                }
                if !self.hub.tasks.borrow().is_empty() {
                    stepped = true;
                    break;
                }
            }
            if !stepped {
                break;
            }
            progress = true;
        }
        progress
    }

    fn jobs(&self, end: Instant) -> bool {
        if self.canceled() {
            return false;
        }
        let Some(js) = &self.js else {
            return false;
        };
        self.set_js_deadline(Some(end.min(self.script_deadline())));
        let ran = js.run_jobs();
        self.set_js_deadline(None);
        ran
    }

    fn fire_timers(&self, now: Instant, mut visits: Option<&mut TimerVisits>) -> bool {
        let through = self.hub.timers.borrow().next;
        let mut fired = false;
        let mut cursor = None;
        for _ in 0..64 {
            if self.command_expired() {
                break;
            }
            let due = self.hub.timers.borrow_mut().due(now, through, &mut cursor, |timer, at| {
                visits.as_ref().is_none_or(|visits| visits.accepts(timer, at))
            });
            let Some((timer, scheduled)) = due else { break };
            if !self.live_key(timer.owner) {
                continue;
            }
            let before = visits.as_ref().map(|_| self.dom.borrow().version());
            let next = {
                let mut timers = self.hub.timers.borrow_mut();
                timers.active = Some((timer, scheduled));
                timers.next
            };
            let _ = self.hook(timer.owner.frame, "timer", &[Arg::Num(timer.id as f64)]);
            let mut timers = self.hub.timers.borrow_mut();
            timers.active = None;
            if let Some(visits) = visits.as_deref_mut() {
                let changed = before != Some(self.dom.borrow().version());
                visits.note(timer, changed, next != timers.next);
            }
            fired = true;
        }
        fired
    }

    fn recv_until(&mut self, until: Option<Instant>) {
        if self.disconnected || self.canceled() {
            return;
        }
        let event = if let Some(until) = until {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    self.disconnected = true;
                    None
                }
            }
        } else {
            match self.rx.recv() {
                Ok(event) => Some(event),
                Err(_) => {
                    self.disconnected = true;
                    None
                }
            }
        };
        if let Some(event) = event.filter(|_| !self.canceled()) {
            if self.command_deadline.is_none() {
                self.with_command_timeout(IDLE_SLICE, |page| page.receive(event));
            } else {
                self.receive(event);
            }
        }
    }

    fn next_timer(&self) -> Option<Instant> {
        self.hub.timers.borrow().next()
    }

    fn resume(&mut self) {
        self.last_cmd = Instant::now();
        self.frozen = false;
    }

    pub fn idle(&mut self) -> bool {
        while !self.disconnected && !self.canceled() {
            if let Some((active, command)) = self.commands.pop_front() {
                if !active {
                    self.with_command_timeout(IDLE_SLICE, command);
                    return !self.disconnected && !self.canceled();
                }
                let _active = self.hub.profile.active();
                let suspended = self.frozen;
                self.resume();
                if suspended {
                    self.with_command_timeout(IDLE_SLICE, |page| {
                        page.fire_timers(page.last_cmd, None);
                        page.drive();
                    });
                }
                if self.canceled() {
                    return false;
                }
                command(self);
                // The command closure publishes its result before returning.
                self.trim_released_navigation();
                self.last_cmd = Instant::now();
                return !self.disconnected && !self.canceled();
            }
            let progress = self.with_command_timeout(IDLE_SLICE, |page| {
                let received = page.drain_available();
                let now = Instant::now();
                if page.disconnected || page.canceled() || !page.commands.is_empty() {
                    return received;
                }
                let since = now.saturating_duration_since(page.last_cmd);
                let progress = page.drive();
                if !page.frozen && since >= FREEZE {
                    page.frozen = true;
                    for &id in page.frames.keys() {
                        let _ = page.hook(id, "sweep", &[]);
                    }
                    page.hub.profile.trim_idle(now);
                    page.collect_retired(true);
                } else {
                    page.collect_retired(false);
                }
                let fired = if page.frozen { false } else { page.fire_timers(now, None) };
                page.trim_released_navigation();
                received || progress || fired
            });
            if self.disconnected || self.canceled() {
                break;
            }
            if !self.commands.is_empty() {
                continue;
            }
            if progress {
                return true;
            }
            let wait = if self.frozen {
                None
            } else {
                let phase = self.last_cmd + FREEZE;
                Some(self.next_timer().map_or(phase, |at| at.min(phase)))
            };
            self.recv_until(wait);
        }
        false
    }

    fn pending_state(&self, content_ready: Option<Instant>, now: Instant) -> (usize, Option<Instant>) {
        let root = &self.frames[&0];
        let mut required = usize::from(!root.loading.dcl);
        let mut optional = self.pending_workers();
        let mut until = None;
        for pending in self.pending.values() {
            match &pending.purpose {
                Purpose::Fetch { keepalive: true, .. } | Purpose::Fetch { stream: true, .. } => {}
                Purpose::Fetch { .. } => {
                    if let Some(ready) = content_ready {
                        // Late hydration gets a full window, but polling cannot renew it indefinitely.
                        let limit = (ready.max(pending.began) + FETCH_GRACE).min(ready + FETCH_GRACE * 3);
                        if now >= limit {
                            continue;
                        }
                        until = Some(until.map_or(limit, |prior: Instant| prior.min(limit)));
                    }
                    required += 1;
                }
                Purpose::Document if pending.frame.frame == 0 => required += 1,
                Purpose::Resource(key, ..) => {
                    let id = pending.frame.frame;
                    if self.frames.get(&id).is_some_and(|frame| frame.speculative.contains_key(key)) {
                        continue;
                    }
                    let ordered = id == 0 && root.loading.ordered.iter().any(|script|
                        matches!(&script.input, Ok(ScriptInput::External(dependency)) if dependency == key));
                    if id == 0 && (!root.loading.dcl || pending.render_blocking || ordered) {
                        required += 1;
                    } else {
                        optional += 1;
                    }
                }
                _ => optional += 1,
            }
        }
        for frame in self.frames.values() {
            optional += frame.loading.awaiting_modules.len();
        }
        let Some(ready) = content_ready else { return (required + optional, None) };
        let limit = ready + OPTIONAL_NETWORK;
        if optional != 0 && now < limit {
            required += optional;
            until = Some(until.map_or(limit, |prior| prior.min(limit)));
        }
        (required, until)
    }

    pub fn settle(&mut self, spec: Settle) -> Settled {
        self.resume();
        let end = self.effective_end(spec.timeout);
        let old_deadline = self.command_deadline.replace(end);
        let mut visits = TimerVisits::default();
        let mut content_ready = None;
        let mut navigation = self.navigation;
        let (timed_out, pending) = loop {
            let received = self.drain_available();
            if self.disconnected || self.canceled() {
                break (false, self.pending.len());
            }
            let continued = self.drive();
            let jobs = self.jobs(end);
            let fired = self.fire_timers(Instant::now(), Some(&mut visits));
            let now = Instant::now();
            if self.navigation != navigation {
                navigation = self.navigation;
                content_ready = None;
                visits = TimerVisits::default();
            }
            if self.frames[&0].loading.dcl {
                content_ready.get_or_insert(now);
            } else {
                content_ready = None;
            }
            let (pending, network) = self.pending_state(content_ready, now);
            if pending == 0 {
                visits.chain_until.get_or_insert(now + NEAR_TIMER);
            } else {
                visits.chain_until = None;
            }
            let timer = visits.next(&self.hub.timers.borrow(), now);
            let progressed = received || continued || jobs || fired;
            if now >= end {
                break (pending != 0 || timer.is_some() || progressed, pending);
            }
            if !progressed {
                if pending == 0 && timer.is_none() {
                    break (false, 0);
                }
                self.recv_until(Some(end.min(network.unwrap_or(end)).min(timer.unwrap_or(end))));
            }
        };
        self.command_deadline = old_deadline;
        if !self.canceled() {
            self.collect_retired(false);
        }
        let navigated = self.settled_nav != self.navigation;
        self.settled_nav = self.navigation;
        Settled { navigated, timed_out, pending }
    }

    fn wait_turn(&mut self, end: Instant) -> bool {
        if self.canceled() {
            return false;
        }
        let old_deadline = self.command_deadline.replace(end);
        let mut progress = self.drain_available();
        if !self.disconnected {
            progress |= self.drive();
            progress |= self.jobs(end);
            progress |= self.fire_timers(Instant::now(), None);
            if !progress && Instant::now() < end {
                self.recv_until(Some(self.next_timer().map_or(end, |at| at.min(end))));
            }
        }
        self.command_deadline = old_deadline;
        !self.disconnected && !self.canceled() && Instant::now() < end
    }

    pub fn wait_until(&mut self, timeout: Duration, f: &mut dyn FnMut(&mut Page) -> bool) -> bool {
        if self.canceled() {
            return false;
        }
        self.resume();
        if f(self) {
            return true;
        }
        let end = self.effective_end(timeout);
        let mut stamp = (self.dom.borrow().version(), self.url());
        while self.wait_turn(end) {
            let current = (self.dom.borrow().version(), self.url());
            if stamp != current {
                if f(self) {
                    return true;
                }
                stamp = current;
            }
        }
        let current = (self.dom.borrow().version(), self.url());
        !self.disconnected && !self.canceled() && stamp != current && f(self)
    }

    pub fn act(&mut self, kind: &str, node: NodeId, args: Json) -> Result<(), ActError> {
        self.resume();
        self.initial_realm();
        let doc = self.dom.borrow().document_of(node).ok_or("Node is not in an active document")?;
        let id = self
            .frames
            .iter()
            .find_map(|(&id, frame)| (frame.host.doc == doc).then_some(id))
            .ok_or("Node is not in an active frame")?;
        let activated = matches!(
            kind,
            "click" | "dblclick" | "press" | "type" | "fill" | "select" | "check" | "uncheck" | "submit"
        );
        self.hub.activation.set(activated.then_some(self.frames[&id].host.key));
        self.hub.action_timers.set(activated.then(|| Instant::now() + ACTION_TIMER));
        let result = self.hook(id, "act", &[Arg::Str(kind), Arg::Node(Some(node)), Arg::Json(&args)]);
        self.hub.activation.set(None);
        let result = match result {
            Ok(Ret::Json(result)) if result.get("ok").and_then(Json::as_bool) == Some(true) => {
                self.drive();
                Ok(())
            }
            Ok(Ret::Json(result)) => Err(ActError {
                why: result.get("why").and_then(Json::as_str).unwrap_or("Action failed").to_owned(),
                acted: result.get("acted").and_then(Json::as_bool) == Some(true),
            }),
            Ok(_) => Err("Action is unavailable in this frame".into()),
            Err(why) => Err(ActError { why, acted: true }),
        };
        self.hub.action_timers.set(None);
        result
    }

    pub fn eval(&mut self, src: &str, timeout: Duration) -> Result<String, String> {
        self.resume();
        self.initial_realm();
        let end = self.effective_end(timeout);
        let owner = self.frames[&0].host.key;
        let Ret::Num(token) = self.hook_before(0, "evalStart", &[Arg::Str(src)], end)? else {
            return Err("JavaScript is unavailable in this frame".into());
        };
        loop {
            if !self.live_key(owner) {
                return Err("Evaluation document navigated away".into());
            }
            if let Ret::Json(value) = self.hook_before(0, "evalPoll", &[Arg::Num(token)], end)?
                && !value.is_null()
            {
                let text = value.get("text").and_then(Json::as_str).unwrap_or("").to_owned();
                self.with_command_timeout(end.saturating_duration_since(Instant::now()), |page| {
                    page.drive();
                });
                return if value.get("ok").and_then(Json::as_bool) == Some(true) { Ok(text) } else { Err(text) };
            }
            if !self.wait_turn(end) {
                return Err("Evaluation timed out".into());
            }
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.hub.inbound_budget.close();
        let (_, closed) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.rx, closed));
        self.remove_frame(0, false);
        self.hub.profile.storage.lock().unwrap_or_else(|e| e.into_inner()).drop_tab(self.hub.storage_tab);
        self.trim_released_navigation();
    }
}

fn safe_deadline(timeout: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(timeout).unwrap_or_else(|| now + Duration::from_secs(u32::MAX as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_import_uses_body_already_read_before_page_events_stop() {
        let (send, input) = std::sync::mpsc::channel();
        let base = Url::parse("https://example.org/redirected/module.js").unwrap();
        let mut head = local_head(base.clone());
        head.headers[0].1 = "text/javascript".into();
        let mut body = ModuleBody::default();
        body.push(Chunk::Head(head));
        body.push(Chunk::Data(b"export default ".to_vec()));
        send.send(Chunk::Data(b"42".to_vec())).unwrap();
        send.send(Chunk::End).unwrap();
        let (redirected, text) = body.wait(&input, Instant::now()).unwrap();
        assert_eq!((redirected, text.as_str()), (base, "export default 42"));
        assert_eq!(body.reply.take().unwrap().unwrap().1.as_str(), "export default 42");
    }

    #[test]
    fn unrelated_pending_work_does_not_discard_a_render_blocking_sheet() {
        let (tx, rx) = std::sync::mpsc::channel();
        let profile = Profile::new(net::Client::new(Arc::default()), Arc::default());
        let mut page = Page::new(Arc::new(profile), tx, rx);
        let frame = page.frames[&0].host.key;
        let now = Instant::now();
        let url = Url::parse("https://example.org/test.css").unwrap();
        page.pending.insert(
            1,
            Pending {
                frame,
                abort: None,
                module: None,
                purpose: Purpose::Resource(ResourceKey::new(url.clone(), ResourceKind::Style, None), None, Vec::new()),
                render_blocking: true,
                log: ReqLog { method: "GET".into(), url: String::new(), status: 0, ms: 0, bytes: 0 },
                began: now,
            },
        );
        page.pending.insert(
            2,
            Pending {
                frame,
                abort: None,
                module: None,
                purpose: Purpose::Fetch { opaque: false, keepalive: false, stream: false },
                render_blocking: false,
                log: ReqLog { method: "GET".into(), url: String::new(), status: 0, ms: 0, bytes: 0 },
                began: now + OPTIONAL_NETWORK,
            },
        );
        page.pending.insert(
            3,
            Pending {
                frame,
                abort: None,
                module: None,
                purpose: Purpose::Resource(ResourceKey::new(url, ResourceKind::Style, None), None, Vec::new()),
                render_blocking: false,
                log: ReqLog { method: "GET".into(), url: String::new(), status: 0, ms: 0, bytes: 0 },
                began: now,
            },
        );
        assert_eq!(page.pending_state(Some(now), now), (3, Some(now + OPTIONAL_NETWORK)));
        assert_eq!(page.pending_state(Some(now), now + FETCH_GRACE), (2, Some(now + OPTIONAL_NETWORK + FETCH_GRACE)));
        assert_eq!(page.pending_state(Some(now), now + OPTIONAL_NETWORK + FETCH_GRACE), (1, None));

        let script =
            ResourceKey::new(Url::parse("https://example.org/ordered.js").unwrap(), ResourceKind::Script, None);
        let node = page.doc();
        page.frames.get_mut(&0).unwrap().loading.ordered.push_back(Script {
            id: node,
            kind: ResourceKind::Script,
            input: Ok(ScriptInput::External(script.clone())),
            external: true,
        });
        page.pending.insert(
            4,
            Pending {
                frame,
                abort: None,
                module: None,
                purpose: Purpose::Resource(script, None, Vec::new()),
                render_blocking: false,
                log: ReqLog { method: "GET".into(), url: String::new(), status: 0, ms: 0, bytes: 0 },
                began: now,
            },
        );
        assert_eq!(page.pending_state(Some(now), now + OPTIONAL_NETWORK + FETCH_GRACE), (2, None));
    }

    #[test]
    fn a_full_inbound_queue_resumes_after_consumption_and_stops_on_close() {
        let queue = Arc::new(InboundBudget::default());
        let full = queue.reserve(INBOUND_BYTES, false).unwrap();
        assert!(queue.reserve(1, false).is_none());
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let producer = queue.clone();
            scope.spawn(move || {
                tx.send(producer.reserve(1, true).is_some()).unwrap();
            });
            drop(full);
            assert!(rx.recv_timeout(Duration::from_secs(1)).unwrap());
        });
        let full = queue.reserve(INBOUND_BYTES, false).unwrap();
        queue.close();
        assert!(queue.reserve(1, true).is_none());
        drop(full);
    }

    #[test]
    fn keepalive_and_event_stream_do_not_hold_settlement_open() {
        let (tx, rx) = std::sync::mpsc::channel();
        let profile = Profile::new(net::Client::new(Arc::default()), Arc::default());
        let mut page = Page::new(Arc::new(profile), tx, rx);
        let frame = page.frames[&0].host.key;
        let now = Instant::now();
        for (request, keepalive) in [(1, true), (2, false)] {
            page.pending.insert(
                request,
                Pending {
                    frame,
                    abort: None,
                    module: None,
                    purpose: Purpose::Fetch { opaque: false, keepalive, stream: false },
                    render_blocking: false,
                    log: ReqLog { method: "GET".into(), url: "about:blank".into(), status: 0, ms: 0, bytes: 0 },
                    began: now,
                },
            );
        }
        let settle = || Settle { timeout: Duration::from_millis(25) };
        let waiting = page.settle(settle());
        assert!(waiting.timed_out);
        assert_eq!(waiting.pending, 1);
        let mut head = local_head(Url::parse("about:blank").unwrap());
        head.headers[0].1 = "text/event-stream; charset=utf-8".into();
        page.net_event(0, 2, Chunk::Head(head));
        let ready = page.settle(settle());
        assert!(!ready.timed_out);
        assert_eq!(ready.pending, 0);
    }
}
