use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    agent::{self, Step, View},
    cli, mem,
    net::{self, Chunk, Client, cookies::Jar},
    page::{Event, Page, Profile, Storage, StorageSnapshot},
    proto::{self, Req, RequestFrame, Resp},
};

const TAB_STACK: usize = 8 * 1024 * 1024;
const SMALL_STACK: usize = 256 * 1024;
const CONNECT_READERS: usize = 8;
const IPC_TIMEOUT: Duration = Duration::from_secs(5);
const WATCHDOG_GRACE: Duration = Duration::from_millis(500);
const RETIRED_GRACE: Duration = Duration::from_millis(500);
const MAX_DETACHED: usize = 4;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const TIMEOUT_ERROR: &str = "ERR timeout: tab stopped responding";
const DEFAULT_IDLE_SECS: u64 = 1800;

type ResultText = Result<String, String>;

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::new());
}

pub(crate) fn run(mut ready: Option<File>) -> io::Result<()> {
    mem::init();
    unsafe {
        libc::umask(0o077);
    }
    let started = Instant::now();
    let (tx, rx) = mpsc::channel();
    let (socket, profiles, plans) = match start(&tx) {
        Ok(setup) => setup,
        Err(err) => {
            if let Some(mut ready) = ready.take() {
                let _ = write!(ready, "E{err}");
            }
            return Err(err);
        }
    };
    if let Some(mut ready) = ready.take() {
        let _ = ready.write_all(b"R");
    }
    let idle = std::env::var("MOTE_IDLE_SECS").ok().and_then(|value| value.parse().ok()).unwrap_or(DEFAULT_IDLE_SECS);
    let server = Server {
        tx,
        profiles,
        plans,
        sessions: BTreeMap::new(),
        started,
        stopping: false,
        restarting: false,
        terminals: Vec::new(),
        writer: StateWriter::default(),
        retired: VecDeque::new(),
    };
    if server.serve(rx, socket, Duration::from_secs(idle)) {
        return Err(Command::new(std::env::current_exe()?).arg("__daemon").exec());
    }
    Ok(())
}

fn start(tx: &Sender<Message>) -> io::Result<(Socket, PathBuf, PathBuf)> {
    let path = proto::socket_path()?;
    let root = proto::home()?;
    proto::private_dir(&root, true, true)?;
    let profiles = root.join("sessions");
    let plans = root.join("plans");
    proto::private_dir(&profiles, true, false)?;
    proto::private_dir(&plans, true, false)?;
    let (socket, listener) = Socket::listen(path)?;
    signal_waiter(tx.clone())?;
    let notice = socket.take_restart_notice()?;
    let tx = tx.clone();
    thread::Builder::new().name("mote-accept".into()).stack_size(SMALL_STACK).spawn(move || {
        accept(listener, &tx, notice);
    })?;
    Ok((socket, profiles, plans))
}

struct Socket {
    path: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

impl Socket {
    fn listen(path: PathBuf) -> io::Result<(Self, UnixListener)> {
        let dir = proto::socket_dir(&path, true)?;
        let mut name = path.file_name().expect("validated socket path").to_os_string();
        name.push(".daemon.lock");
        let lock = proto::lock_file(&dir.join(name), true)?;
        match proto::check_socket(&path) {
            Ok(()) => match UnixStream::connect(&path) {
                Ok(_) => return Err(io::Error::new(io::ErrorKind::AddrInUse, "socket already has a listener")),
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(&path)?,
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => return Err(err),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err),
        }
        // Bind with mode 0600 from the first moment. There are no daemon threads yet.
        let mask = unsafe { libc::umask(0o177) };
        let listener = UnixListener::bind(&path);
        unsafe {
            libc::umask(mask);
        }
        let listener = listener?;
        let metadata = fs::symlink_metadata(&path)?;
        let socket = Self { path, identity: (metadata.dev(), metadata.ino()), _lock: lock };
        proto::check_socket(&socket.path)?;
        Ok((socket, listener))
    }

    fn restart_notice_path(&self) -> PathBuf {
        let mut name = self.path.file_name().expect("validated socket path").to_os_string();
        name.push(".restarted");
        self.path.with_file_name(name)
    }

    fn mark_restart(&self) -> io::Result<()> {
        let path = self.restart_notice_path();
        match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(_) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => proto::private_file(&path),
            Err(err) => Err(err),
        }
    }

    fn take_restart_notice(&self) -> io::Result<bool> {
        let path = self.restart_notice_path();
        if !proto::optional_file(&path)? {
            return Ok(false);
        }
        fs::remove_file(path)?;
        Ok(true)
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.identity) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn signal_waiter(tx: Sender<Message>) -> io::Result<()> {
    let set = unsafe {
        let mut set = std::mem::MaybeUninit::uninit();
        libc::sigemptyset(set.as_mut_ptr());
        let mut set: libc::sigset_t = set.assume_init();
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::sigaddset(&mut set, libc::SIGTERM);
        let result = libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        libc::signal(libc::SIGINT, libc::SIG_DFL);
        libc::signal(libc::SIGTERM, libc::SIG_DFL);
        set
    };
    thread::Builder::new().name("mote-signals".into()).stack_size(SMALL_STACK).spawn(move || {
        let mut signal = 0;
        if unsafe { libc::sigwait(&set, &mut signal) } == 0 {
            let _ = tx.send(Message::Signal);
        }
    })?;
    Ok(())
}

#[derive(Default)]
struct ReadSlots {
    used: Mutex<usize>,
    free: Condvar,
}

impl ReadSlots {
    fn take(self: &Arc<Self>) -> ReadSlot {
        let mut used = self
            .free
            .wait_while(lock(&self.used), |used| *used == CONNECT_READERS)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *used += 1;
        ReadSlot(self.clone())
    }
}

struct ReadSlot(Arc<ReadSlots>);

impl Drop for ReadSlot {
    fn drop(&mut self) {
        *lock(&self.0.used) -= 1;
        self.0.free.notify_one();
    }
}

fn accept(listener: UnixListener, server: &Sender<Message>, restarted: bool) {
    let slots = Arc::new(ReadSlots::default());
    let notice = Arc::new(AtomicBool::new(restarted));
    loop {
        let slot = slots.take();
        match listener.accept() {
            Ok((stream, _)) => {
                let server = server.clone();
                let notice = notice.clone();
                let _ = thread::Builder::new().name("mote-ipc".into()).stack_size(SMALL_STACK).spawn(move || {
                    connection(stream, &server, slot, &notice);
                });
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => (),
            Err(err) => {
                let _ = server.send(Message::AcceptError(err));
                break;
            }
        }
    }
}

type Reply = Sender<Answer>;

struct Answer {
    response: Resp,
    delivered: Option<Sender<()>>,
}

fn connection(mut stream: UnixStream, server: &Sender<Message>, slot: ReadSlot, notice: &AtomicBool) {
    if proto::authenticate(&stream).is_err() {
        return;
    }
    if stream.set_read_timeout(Some(IPC_TIMEOUT)).is_err() || stream.set_write_timeout(Some(IPC_TIMEOUT)).is_err() {
        return;
    }
    let request = proto::read_request(BufReader::new(&stream));
    drop(slot);
    match request {
        Ok(request) => {
            let current = matches!(&request, RequestFrame::Current(_));
            let (reply, inbox) = mpsc::channel();
            if server.send(Message::Request(request, reply)).is_err() {
                return;
            }
            if let Ok(answer) = inbox.recv() {
                let restarted = current && notice.swap(false, Ordering::AcqRel);
                if proto::write_response(&mut stream, &answer.response, restarted).is_err() && restarted {
                    notice.store(true, Ordering::Release);
                }
                if let Some(delivered) = answer.delivered {
                    let _ = delivered.send(());
                }
            }
        }
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => (),
        Err(err) => {
            let _ = proto::write_response(&mut stream, &Resp::from(Err(format!("invalid request: {err}"))), false);
        }
    }
}

enum Message {
    Request(RequestFrame, Reply),
    Completed { session: String, tab: u32, finished: Instant, result: ResultText },
    Exited { session: String, tab: u32, panic: Option<String> },
    Signal,
    AcceptError(io::Error),
}

fn reply(reply: Reply, result: ResultText) {
    let _ = reply.send(Answer { response: Resp::from(result), delivered: None });
}

struct Server {
    tx: Sender<Message>,
    profiles: PathBuf,
    plans: PathBuf,
    sessions: BTreeMap<String, Session>,
    started: Instant,
    stopping: bool,
    restarting: bool,
    terminals: Vec<(Reply, bool)>,
    writer: StateWriter,
    retired: VecDeque<RetiredTab>,
}

struct RetiredTab {
    session: String,
    id: u32,
    check_at: Instant,
    state: Arc<TabState>,
}

impl RetiredTab {
    fn new(session: &str, id: u32, tab: &Tab, now: Instant) -> Self {
        Self { session: session.into(), id, check_at: now + RETIRED_GRACE, state: tab.state.clone() }
    }

    fn detached(&self) -> bool {
        !self.state.exited.load(Ordering::Acquire)
    }
}

impl Server {
    fn serve(mut self, rx: Receiver<Message>, socket: Socket, idle: Duration) -> bool {
        let mut last = Instant::now();
        let mut restart_blocked = false;
        while !self.stopping {
            let mut busy = false;
            let active_deadline = self
                .sessions
                .values()
                .flat_map(|s| s.tabs.values())
                .filter_map(|tab| {
                    busy |= tab.running.is_some();
                    tab.deadline()
                })
                .min();
            let restart_deadline = if restart_blocked { None } else { self.restart_deadline() };
            let wake_at = active_deadline.into_iter().chain(restart_deadline).min();
            let message = if let Some(deadline) = wake_at {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            } else if busy {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                rx.recv_timeout(idle.saturating_sub(last.elapsed()))
            };
            match message {
                Ok(Message::Request(RequestFrame::Incompatible, reply)) => {
                    self.terminals.push((reply, true));
                    self.stop();
                }
                Ok(Message::Request(RequestFrame::Current(req), response)) => {
                    last = Instant::now();
                    if !matches!(req.step.cmd.as_str(), "status" | "tabs") {
                        restart_blocked = false;
                    }
                    self.handle(req, response);
                }
                Ok(Message::Completed { session, tab, finished, result }) => {
                    if self.complete(&session, tab, finished, result) {
                        last = Instant::now();
                    }
                }
                Ok(Message::Exited { session, tab, panic }) => {
                    if let Some(index) =
                        self.retired.iter().position(|retired| retired.id == tab && retired.session == session)
                    {
                        self.retired.remove(index);
                    }
                    if let Some(session) = self.sessions.get_mut(&session) {
                        if let Err(err) = self.writer.schedule(&session.writes) {
                            eprintln!("mote: {err}");
                        }
                        if let Some(exited) = session.take_tab(tab) {
                            let reason = format!("tab crashed: {}", panic.as_deref().unwrap_or("thread exited"));
                            exited.retire(&reason);
                        }
                    }
                }
                Ok(Message::AcceptError(err)) => {
                    eprintln!("mote: accept: {err}");
                    self.stop();
                }
                Err(RecvTimeoutError::Timeout) if wake_at.is_some() => (),
                Ok(Message::Signal) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => self.stop(),
            }
            let now = Instant::now();
            if active_deadline.is_some_and(|deadline| now >= deadline) && self.expire_tabs(now) {
                last = now;
            }
            if !self.stopping && !restart_blocked && self.restart_deadline().is_some_and(|deadline| now >= deadline) {
                self.retire_all("daemon is restarting after too many unresponsive tabs", Some(now));
                match self.writer.finish(self.sessions.values().map(|session| session.writes.clone())) {
                    Ok(()) => {
                        self.restarting = true;
                        break;
                    }
                    Err(err) => {
                        eprintln!("mote: restart delayed: {err}");
                        restart_blocked = true;
                    }
                }
            }
        }
        let persisted = if self.restarting {
            Ok(())
        } else {
            self.writer.finish(self.sessions.values().map(|session| session.writes.clone()))
        };
        if let Err(err) = &persisted {
            eprintln!("mote: {err}");
        }
        if self.restarting
            && let Err(err) = socket.mark_restart()
        {
            eprintln!("mote: could not record restart: {err}");
        }
        // A caller that has received stop or a version mismatch may start the replacement.
        drop(socket);
        let mut delivered = Vec::new();
        for (reply, incompatible) in self.terminals {
            let (tx, rx) = mpsc::channel();
            let result = if incompatible {
                Err("daemon protocol version mismatch".into())
            } else {
                persisted.clone().map(|()| "ok\n".into())
            };
            if reply.send(Answer { response: Resp::from(result), delivered: Some(tx) }).is_ok() {
                delivered.push(rx);
            }
        }
        let deadline = Instant::now() + IPC_TIMEOUT;
        for received in delivered {
            let _ = received.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
        self.restarting
    }

    fn restart_deadline(&self) -> Option<Instant> {
        // A routine close gets time to drop its Page before it counts as stalled.
        self.retired.iter().filter(|retired| retired.detached()).nth(MAX_DETACHED).map(|tab| tab.check_at)
    }

    fn complete(&mut self, name: &str, id: u32, finished: Instant, result: ResultText) -> bool {
        let Some(session) = self.sessions.get_mut(name) else {
            return false;
        };
        let Some(tab) = session.tabs.get_mut(&id) else {
            return false;
        };
        let Some(active) = tab.running.take() else {
            return false;
        };
        if finished >= active.deadline {
            tab.running = Some(active);
            if let Some(tab) = session.take_tab(id) {
                self.retired.push_back(RetiredTab::new(name, id, &tab, Instant::now()));
                tab.retire(TIMEOUT_ERROR);
            }
            return true;
        }
        let persisted = self.writer.schedule(&session.writes);
        reply(active.reply, result.and_then(|out| persisted.map(|()| out)));
        if let Some(tab) = session.tabs.get_mut(&id)
            && let Some(task) = tab.queue.pop_front()
        {
            tab.dispatch(name, id, task, &self.tx);
        }
        true
    }

    fn expire_tabs(&mut self, now: Instant) -> bool {
        let mut expired = false;
        for (name, session) in &mut self.sessions {
            session.tabs.retain(|&id, tab| {
                let expired_here = tab.deadline().is_some_and(|deadline| deadline <= now);
                if expired_here {
                    expired = true;
                    self.retired.push_back(RetiredTab::new(name, id, tab, now));
                    tab.cancel(TIMEOUT_ERROR);
                }
                !expired_here
            });
            if session.current.is_some_and(|id| !session.tabs.contains_key(&id)) {
                session.choose_current();
            }
        }
        expired
    }

    fn stop(&mut self) {
        self.stopping = true;
        self.retire_all("daemon is stopping", None);
    }

    fn retire_all(&mut self, reason: &str, now: Option<Instant>) {
        for (name, session) in &mut self.sessions {
            for (id, tab) in std::mem::take(&mut session.tabs) {
                if let Some(now) = now {
                    self.retired.push_back(RetiredTab::new(name, id, &tab, now));
                }
                tab.retire(reason);
            }
            session.current = None;
        }
    }

    fn handle(&mut self, req: Req, response: Reply) {
        if !proto::valid_name(&req.session) {
            reply(response, Err("Usage: mote [-s session] <command>\nInvalid session name".into()));
            return;
        }
        if req.step.cmd == "stop" && req.step.args.is_empty() {
            self.terminals.push((response, false));
            self.stop();
            return;
        }
        if self.stopping {
            reply(response, Err("daemon is stopping".into()));
            return;
        }
        if let Some(result) = cli::local_command(&req.step) {
            reply(response, result);
            return;
        }
        let args = &req.step.args;
        let result = match req.step.cmd.as_str() {
            "stop" => Err("Usage: mote stop".into()),
            "sessions" => no_args(args, "sessions").and_then(|()| self.list_sessions()),
            "plans" => self.plans(args),
            "cookies" => {
                self.session(&req.session).and_then(|session| cookies(&session.profile.client, args, &req.cwd))
            }
            "clear" => self.clear(&req),
            "close" => no_args(args, "close").and_then(|()| self.change_tab(&req.session, req.tab, false)),
            "tabs" => match args.as_slice() {
                [] => {
                    reply(response, Ok(self.tab_rows(Some(&req.session))));
                    return;
                }
                [action, id] if matches!(action.as_str(), "use" | "close") => cli::tab_number(id)
                    .ok_or_else(|| "Usage: mote tabs [use N|close N]".into())
                    .and_then(|id| self.change_tab(&req.session, Some(id), action == "use")),
                _ => Err("Usage: mote tabs [use N|close N]".into()),
            },
            "status" if args.is_empty() => {
                reply(response, Ok(self.tab_rows(None)));
                return;
            }
            "status" => Err("Usage: mote status".into()),
            _ => {
                self.tab_command(req, response);
                return;
            }
        };
        let persisted = self.sessions.get(&req.session).map_or(Ok(()), |session| self.writer.schedule(&session.writes));
        reply(response, result.and_then(|out| persisted.map(|()| out)));
    }

    fn session(&mut self, name: &str) -> Result<&mut Session, String> {
        use std::collections::btree_map::Entry;
        match self.sessions.entry(name.into()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let session = Session::load(self.profiles.join(name))?;
                Ok(entry.insert(session))
            }
        }
    }

    fn clear(&mut self, req: &Req) -> ResultText {
        let step = &req.step;
        let host = match step.args.as_slice() {
            [] if step.flags.is_empty() => {
                let session = self.sessions.get(&req.session).ok_or("No tabs in this session")?;
                let id = req.tab.or(session.current).ok_or("No current tab")?;
                let tab = session.tabs.get(&id).ok_or_else(|| format!("No such tab: {id}"))?;
                Some(lock(&tab.state.info).clear_host.clone().ok_or("The current tab has no clearable site")?)
            }
            [site] if step.flags.is_empty() => {
                Some(parse_clear_host(site).ok_or("Usage: mote clear [site|--all]\nInvalid site")?)
            }
            [] if step.flags.len() == 1 && step.flags.get("all").is_some_and(|value| value == "true") => None,
            _ => return Err("Usage: mote clear [site|--all]".into()),
        };
        let session = self.session(&req.session)?;
        lock(session.profile.client.jar()).clear_site(host.as_deref());
        lock(&session.profile.storage).clear_site(host.as_deref());
        Ok("ok\n".into())
    }

    fn list_sessions(&self) -> ResultText {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&self.profiles).map_err(io_text)? {
            let entry = entry.map_err(io_text)?;
            if entry.file_type().map_err(io_text)?.is_dir()
                && let Ok(name) = entry.file_name().into_string()
                && proto::valid_name(&name)
            {
                names.insert(name);
            }
        }
        names.extend(self.sessions.keys().cloned());
        let mut out = String::new();
        for name in names {
            let tabs = self.sessions.get(&name).map_or(0, |session| session.open_tabs().count());
            let _ = writeln!(out, "{name}\t{tabs} tabs");
        }
        if out.is_empty() {
            out.push_str("No sessions\n");
        }
        Ok(out)
    }

    fn plans(&self, args: &[String]) -> ResultText {
        match args {
            [] => {
                let mut names = BTreeSet::new();
                for entry in fs::read_dir(&self.plans).map_err(io_text)? {
                    let entry = entry.map_err(io_text)?;
                    if entry.file_type().map_err(io_text)?.is_file()
                        && let Ok(name) = entry.file_name().into_string()
                        && proto::valid_name(&name)
                    {
                        names.insert(name);
                    }
                }
                let mut out = String::new();
                for name in names {
                    let _ = writeln!(out, "{name}");
                }
                if out.is_empty() {
                    out.push_str("No saved plans\n");
                }
                Ok(out)
            }
            [action, name] if action == "rm" => {
                let path = plan_path(&self.plans, name)?;
                proto::private_file(&path).map_err(io_text)?;
                fs::remove_file(path).map_err(io_text)?;
                Ok("ok\n".into())
            }
            _ => Err("Usage: mote plans [rm name]".into()),
        }
    }

    fn change_tab(&mut self, name: &str, id: Option<u32>, select: bool) -> ResultText {
        let session = self.sessions.get_mut(name).ok_or("No tabs in this session")?;
        let id = id.or(session.current).ok_or("No current tab")?;
        if select {
            if !session.tabs.contains_key(&id) {
                return Err(format!("No such tab: {id}"));
            }
            session.current = Some(id);
        } else {
            let tab = session.take_tab(id).ok_or_else(|| format!("No such tab: {id}"))?;
            self.retired.push_back(RetiredTab::new(name, id, &tab, Instant::now()));
            tab.retire("tab closed");
        }
        Ok("ok\n".into())
    }

    fn tab_command(&mut self, mut req: Req, response: Reply) {
        if !cli::known_command(&req.step.cmd) {
            reply(response, Err(format!("Usage: mote <command>\n{}", cli::unknown(&req.step.cmd))));
            return;
        }
        let new_tab = req.step.cmd == "open" && req.step.flags.contains_key("n");
        let work = match prepare(&mut req, &self.plans) {
            Ok(work) => work,
            Err(err) => {
                reply(response, Err(err));
                return;
            }
        };
        let budget = match work.budget() {
            Ok(budget) => budget,
            Err(err) => {
                reply(response, Err(err));
                return;
            }
        };
        let tx = self.tx.clone();
        let session = match self.session(&req.session) {
            Ok(session) => session,
            Err(err) => {
                reply(response, Err(err));
                return;
            }
        };
        let first_tab =
            session.current.is_none() && req.tab.is_none_or(|id| Some(id) == session.last_tab.checked_add(1));
        let tab_id = if new_tab || first_tab {
            match session.new_tab(&req.session, &tx) {
                Ok(id) => id,
                Err(err) => {
                    reply(response, Err(err));
                    return;
                }
            }
        } else if let Some(id) = req.tab.or(session.current) {
            id
        } else {
            reply(response, Err("No current tab".into()));
            return;
        };
        let Some(tab) = session.tabs.get_mut(&tab_id) else {
            reply(response, Err(format!("No such tab: {tab_id}")));
            return;
        };
        let work = match work {
            Prepared::Step(step) => Work::Step(step),
            Prepared::Run(steps) => Work::Run(steps),
            Prepared::Save { source, destination } => {
                Work::Save { source, destination, client: session.profile.client.clone() }
            }
        };
        tab.enqueue(&req.session, tab_id, Pending { work, budget, reply: response }, &tx);
    }

    fn tab_rows(&self, session_filter: Option<&str>) -> String {
        let mut out = String::new();
        if session_filter.is_none() {
            let (pss, cpu) = mem::usage();
            let detached = self.retired.iter().filter(|tab| tab.detached()).count();
            let _ = writeln!(
                out,
                "daemon pid={} uptime={}s pss_kb={pss} cpu_ms={cpu} detached_tabs={detached}",
                std::process::id(),
                self.started.elapsed().as_secs()
            );
        }
        let header_len = out.len();
        for (name, session) in &self.sessions {
            if session_filter.is_some_and(|filter| filter != name.as_str()) {
                continue;
            }
            for (&id, tab) in &session.tabs {
                let marker = if session.current == Some(id) { '*' } else { ' ' };
                // Management must not queue behind a command or resume an idle tab.
                let info = lock(&tab.state.info);
                let url = if info.url.is_empty() { "about:blank" } else { &info.url };
                let url = agent::clean(url, TAB_URL_LIMIT);
                if session_filter.is_none() {
                    let _ = writeln!(out, "{marker} {name}/{id}\t{} nodes\t{url}", info.nodes);
                } else {
                    let _ = writeln!(out, "{marker} {id}\t{url}");
                }
            }
        }
        if out.len() == header_len {
            out.push_str("No tabs\n");
        }
        out
    }
}

struct Session {
    profile: Arc<Profile>,
    writes: Arc<SessionWrites>,
    tabs: BTreeMap<u32, Tab>,
    current: Option<u32>,
    last_tab: u32,
}

impl Session {
    fn load(path: PathBuf) -> Result<Self, String> {
        proto::private_dir(&path, true, false).map_err(io_text)?;
        let cookies_path = path.join("cookies.json");
        let storage_path = path.join("storage.json");
        let jar = if proto::optional_file(&cookies_path).map_err(io_text)? {
            Jar::load(&cookies_path).map_err(|err| format!("{}: {err}", cookies_path.display()))?
        } else {
            Jar::new()
        };
        let storage = if proto::optional_file(&storage_path).map_err(io_text)? {
            Storage::load(&storage_path)
        } else {
            Storage::default()
        };
        Ok(Self::new(jar, storage, cookies_path, storage_path))
    }

    fn new(jar: Jar, storage: Storage, cookies_path: PathBuf, storage_path: PathBuf) -> Self {
        let snapshot = storage.snapshot();
        let profile = Arc::new(Profile::new(Client::new(Arc::new(Mutex::new(jar))), Arc::new(Mutex::new(storage))));
        let writes = Arc::new(SessionWrites {
            profile: profile.clone(),
            cookies_path,
            storage_path,
            storage_file: Mutex::new(StorageFile { snapshot, dirty: false }),
            queued: AtomicBool::new(false),
            retry: AtomicBool::new(false),
        });
        Self { profile, writes, tabs: BTreeMap::new(), current: None, last_tab: 0 }
    }

    fn open_tabs(&self) -> impl ExactSizeIterator<Item = u32> + DoubleEndedIterator + '_ {
        self.tabs.keys().copied()
    }

    fn choose_current(&mut self) {
        self.current = self.tabs.last_key_value().map(|(&id, _)| id);
    }

    fn take_tab(&mut self, id: u32) -> Option<Tab> {
        let tab = self.tabs.remove(&id)?;
        if self.current == Some(id) {
            self.choose_current();
        }
        Some(tab)
    }

    fn new_tab(&mut self, session: &str, server: &Sender<Message>) -> Result<u32, String> {
        let id = self.last_tab.checked_add(1).ok_or("tab number limit reached")?;
        let tab = Tab::spawn(self.profile.clone(), session.into(), id, server.clone()).map_err(io_text)?;
        self.tabs.insert(id, tab);
        self.current = Some(id);
        self.last_tab = id;
        Ok(id)
    }
}

#[derive(Default)]
struct StateWriter {
    sender: Option<Sender<DiskWork>>,
}

enum DiskWork {
    Save(Arc<SessionWrites>),
    Finish(Vec<Arc<SessionWrites>>, Sender<Result<(), String>>),
}

impl StateWriter {
    fn schedule(&mut self, writes: &Arc<SessionWrites>) -> Result<(), String> {
        if writes.queued.load(Ordering::Acquire) || !writes.needs_write() {
            return Ok(());
        }
        if self.sender.is_none() {
            let (tx, rx) = mpsc::channel();
            thread::Builder::new()
                .name("mote-storage".into())
                .stack_size(SMALL_STACK)
                .spawn(move || {
                    for work in rx {
                        match work {
                            DiskWork::Save(writes) => {
                                if let Err(err) = writes.flush() {
                                    eprintln!("mote: {err}");
                                }
                            }
                            DiskWork::Finish(sessions, done) => {
                                let _ = done.send(flush_sessions(sessions));
                                break;
                            }
                        }
                    }
                })
                .map_err(io_text)?;
            self.sender = Some(tx);
        }
        let Some(sender) = &self.sender else {
            return Err("storage writer unavailable".into());
        };
        writes.queued.store(true, Ordering::Release);
        if sender.send(DiskWork::Save(writes.clone())).is_err() {
            writes.queued.store(false, Ordering::Release);
            self.sender = None;
            return Err("storage writer stopped before saving session state".into());
        }
        Ok(())
    }

    fn finish(&mut self, sessions: impl Iterator<Item = Arc<SessionWrites>>) -> Result<(), String> {
        let Some(sender) = self.sender.take() else {
            return flush_sessions(sessions);
        };
        let (done, result) = mpsc::channel();
        if let Err(err) = sender.send(DiskWork::Finish(sessions.collect(), done)) {
            let DiskWork::Finish(sessions, _) = err.0 else { unreachable!() };
            return flush_sessions(sessions);
        }
        result.recv().map_err(|_| "storage writer stopped before flushing sessions".to_owned())?
    }
}

fn flush_sessions(sessions: impl IntoIterator<Item = Arc<SessionWrites>>) -> Result<(), String> {
    let mut result = Ok(());
    for writes in sessions {
        if let Err(err) = writes.flush() {
            result = Err(err);
        }
    }
    result
}

struct SessionWrites {
    profile: Arc<Profile>,
    cookies_path: PathBuf,
    storage_path: PathBuf,
    storage_file: Mutex<StorageFile>,
    queued: AtomicBool,
    retry: AtomicBool,
}

struct StorageFile {
    snapshot: StorageSnapshot,
    dirty: bool,
}

impl SessionWrites {
    fn needs_write(&self) -> bool {
        self.retry.load(Ordering::Acquire)
            || lock(self.profile.client.jar()).dirty
            || lock(&self.profile.storage).needs_write()
    }

    fn flush(&self) -> Result<(), String> {
        self.queued.store(false, Ordering::Release);
        let cookies = lock(self.profile.client.jar()).take_dirty_snapshot();
        let changes = lock(&self.profile.storage).take_changes();
        let cookie_result = match cookies {
            Some(snapshot) => snapshot.save(&self.cookies_path).map_err(|err| {
                lock(self.profile.client.jar()).dirty = true;
                format!("save {}: {err}", self.cookies_path.display())
            }),
            None => Ok(()),
        };
        let mut file = lock(&self.storage_file);
        if let Some(changes) = changes {
            file.snapshot.apply(changes);
            file.dirty = true;
        }
        let storage_result = if file.dirty {
            file.snapshot
                .save(&self.storage_path)
                .map(|()| file.dirty = false)
                .map_err(|err| format!("save {}: {err}", self.storage_path.display()))
        } else {
            Ok(())
        };
        let result = cookie_result.and(storage_result);
        self.retry.store(result.is_err(), Ordering::Release);
        result
    }
}

struct Pending {
    work: Work,
    budget: Duration,
    reply: Reply,
}

struct Running {
    deadline: Instant,
    reply: Reply,
}

const TAB_URL_LIMIT: usize = 2048;

fn parse_clear_host(site: &str) -> Option<String> {
    if site.chars().any(char::is_whitespace) {
        return None;
    }
    let url = if site.contains("://") {
        url::Url::parse(site)
    } else if site.contains(['/', '\\', '@', '?', '#', '%']) {
        return None;
    } else {
        url::Url::parse(&format!("http://{site}"))
    }
    .ok()?;
    clear_host(&url).map(str::to_owned)
}

fn clear_host(url: &url::Url) -> Option<&str> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.trim_end_matches('.');
    if matches!(url.host(), Some(url::Host::Domain(_)))
        && psl::suffix(host.as_bytes()).is_some_and(|suffix| suffix.is_known() && suffix.as_bytes() == host.as_bytes())
    {
        return None;
    }
    (!host.is_empty()).then_some(host)
}

#[derive(Default)]
struct TabInfo {
    url: String,
    nodes: usize,
    clear_host: Option<String>,
}

#[derive(Default)]
struct TabState {
    canceled: Arc<AtomicBool>,
    finished: AtomicBool,
    exited: AtomicBool,
    info: Mutex<TabInfo>,
}

impl TabState {
    fn publish(&self, page: &Page) {
        let page_url = page.url_ref();
        let full_url = page_url.as_str();
        let url = match (full_url.len() > TAB_URL_LIMIT).then(|| full_url.char_indices().nth(TAB_URL_LIMIT)).flatten() {
            Some((index, _)) => &full_url[..index],
            None => full_url,
        };
        let nodes = page.dom().node_count();
        let mut info = lock(&self.info);
        if info.url != url || url.len() != full_url.len() {
            let host = clear_host(&page_url);
            if info.clear_host.as_deref() != host {
                info.clear_host = host.map(str::to_owned);
            }
        }
        if info.url != url {
            info.url.clear();
            info.url.push_str(url);
        }
        info.nodes = nodes;
    }
}

struct Tab {
    tx: Sender<Event>,
    running: Option<Running>,
    queue: VecDeque<Pending>,
    state: Arc<TabState>,
}

impl Tab {
    fn spawn(profile: Arc<Profile>, session: String, tab: u32, server: Sender<Message>) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let page_tx = tx.clone();
        let state = Arc::new(TabState::default());
        let publisher = state.clone();
        thread::Builder::new().name(format!("mote-tab-{tab}")).stack_size(TAB_STACK).spawn(move || {
            let result = panic::catch_unwind(AssertUnwindSafe(|| {
                let mut page = Page::new(profile, page_tx, rx);
                page.set_canceled(publisher.canceled.clone());
                publisher.publish(&page);
                while page.idle() {
                    publisher.publish(&page);
                }
            }));
            let panic = result.err().map(|payload| {
                if let Some(message) = payload.downcast_ref::<String>() {
                    agent::clean(message, 400)
                } else if let Some(message) = payload.downcast_ref::<&str>() {
                    agent::clean(message, 400)
                } else {
                    "non-string panic".into()
                }
            });
            publisher.exited.store(true, Ordering::Release);
            let _ = server.send(Message::Exited { session, tab, panic });
        })?;
        Ok(Self { tx, running: None, queue: VecDeque::new(), state })
    }

    fn deadline(&self) -> Option<Instant> {
        let active = self.running.as_ref()?;
        // Do not abandon a result that is queued behind another client's request.
        (!self.state.finished.load(Ordering::Acquire)).then_some(active.deadline)
    }

    fn enqueue(&mut self, name: &str, id: u32, task: Pending, server: &Sender<Message>) {
        if self.running.is_some() {
            self.queue.push_back(task);
        } else {
            self.dispatch(name, id, task, server);
        }
    }

    fn dispatch(&mut self, name: &str, tab: u32, task: Pending, server: &Sender<Message>) {
        let Pending { work, budget, reply } = task;
        let now = Instant::now();
        let end = now.checked_add(budget).unwrap_or(now);
        let deadline = end.checked_add(WATCHDOG_GRACE).unwrap_or(end);
        self.running = Some(Running { deadline, reply });
        let session = name.to_owned();
        self.state.finished.store(false, Ordering::Release);
        let state = self.state.clone();
        let server = server.clone();
        let command = Box::new(move |page: &mut Page| {
            if state.canceled.load(Ordering::Acquire) {
                return;
            }
            let result =
                page.with_command_timeout(end.saturating_duration_since(Instant::now()), |page| work.run(page, &state));
            let finished = Instant::now();
            state.publish(page);
            state.finished.store(true, Ordering::Release);
            let _ = server.send(Message::Completed { session, tab, finished, result });
        });
        // Exited owns the error if the receiver has already dropped.
        let _ = self.tx.send(Event::Cmd(command));
    }

    fn retire(mut self, reason: &str) {
        self.cancel(reason);
    }

    fn cancel(&mut self, reason: &str) {
        self.state.canceled.store(true, Ordering::Release);
        let _ = self.tx.send(Event::Stop);
        if let Some(active) = self.running.take() {
            reply(active.reply, Err(reason.into()));
        }
        for task in self.queue.drain(..) {
            reply(task.reply, Err(reason.into()));
        }
    }
}

enum Prepared {
    Step(Step),
    Run(Vec<Step>),
    Save { source: String, destination: PathBuf },
}

impl Prepared {
    fn budget(&self) -> Result<Duration, String> {
        let budget = match self {
            Self::Step(step) => agent::command_budget(step)?,
            Self::Run(steps) => steps.iter().fold(Duration::ZERO, |sum, step| {
                // Invalid steps still need their normal plan error and optional-step behavior.
                sum.saturating_add(agent::command_budget(step).unwrap_or(IPC_TIMEOUT))
            }),
            Self::Save { .. } => DOWNLOAD_TIMEOUT,
        };
        if Instant::now().checked_add(budget.saturating_add(WATCHDOG_GRACE)).is_none() {
            return Err("Usage: mote <command>\nCommand timeout is too large".into());
        }
        Ok(budget)
    }
}

enum Work {
    Step(Step),
    Run(Vec<Step>),
    Save { source: String, destination: PathBuf, client: Client },
}

impl Work {
    fn run(self, page: &mut Page, state: &Arc<TabState>) -> ResultText {
        match self {
            Self::Step(step) => VIEW.with_borrow_mut(|view| agent::exec(page, view, &step)),
            Self::Run(steps) => VIEW.with_borrow_mut(|view| agent::plan::run(page, view, &steps)),
            Self::Save { source, destination, client } => save(page, &source, &destination, &client, state),
        }
    }
}

fn prepare(req: &mut Req, plans: &Path) -> Result<Prepared, String> {
    let step = &mut req.step;
    match step.cmd.as_str() {
        "run" => {
            cli::run_variables(step, &mut req.vars)?;
            let source = step.args.pop().ok_or("Usage: mote run <plan|@name|->")?;
            let text = if source == "-" {
                req.stdin.take().ok_or("run - requires stdin")?
            } else if let Some(name) = source.strip_prefix('@') {
                let path = plan_path(plans, name)?;
                proto::private_file(&path).map_err(io_text)?;
                read_text(&path)?
            } else {
                source
            };
            let mut steps = agent::plan::parse(&text, &req.vars)?;
            if steps.is_empty() {
                return Err("plan has no steps".into());
            }
            let cwd = cwd_text(&req.cwd)?;
            for step in &mut steps {
                step.flags.insert("cwd".into(), cwd.into());
                if req.quiet {
                    step.flags.insert("q".into(), "true".into());
                }
            }
            if let Some(name) = step.flags.get("save") {
                let path = plan_path(plans, name)?;
                proto::optional_file(&path).map_err(io_text)?;
                let mut stage = Stage::new(&path).map_err(io_text)?;
                stage.file.write_all(text.as_bytes()).and_then(|()| stage.file.sync_all()).map_err(io_text)?;
                stage.commit(&path).map_err(io_text)?;
            }
            Ok(Prepared::Run(steps))
        }
        "save" => {
            let [source] = step.args.as_mut_slice() else {
                return Err("Usage: mote save <url|N> -o <file>".into());
            };
            let path =
                step.flags.get("o").filter(|name| !name.is_empty()).ok_or("Usage: mote save <url|N> -o <file>")?;
            Ok(Prepared::Save { source: std::mem::take(source), destination: caller_path(&req.cwd, path)? })
        }
        _ => {
            if step.cmd == "eval" && step.args.first().is_some_and(|arg| arg == "-") {
                step.args[0] = req.stdin.take().ok_or("eval - requires stdin")?;
            }
            if step.cmd == "upload" {
                step.flags.insert("cwd".into(), cwd_text(&req.cwd)?.into());
            }
            if req.quiet {
                step.flags.insert("q".into(), "true".into());
            }
            Ok(Prepared::Step(std::mem::take(step)))
        }
    }
}

fn no_args(args: &[String], command: &str) -> Result<(), String> {
    if args.is_empty() { Ok(()) } else { Err(format!("Usage: mote {command}")) }
}

fn plan_path(plans: &Path, name: &str) -> Result<PathBuf, String> {
    if !proto::valid_name(name) {
        return Err(
            "Invalid plan name; use 1–64 letters, digits, dots, underscores or hyphens, without a leading dot".into()
        );
    }
    Ok(plans.join(name))
}

fn caller_path(cwd: &Path, arg: &str) -> Result<PathBuf, String> {
    let path = Path::new(arg);
    if path.is_absolute() {
        return Ok(path.into());
    }
    if !cwd.is_absolute() {
        return Err("relative path requires the caller's absolute working directory".into());
    }
    Ok(cwd.join(path))
}

fn cwd_text(cwd: &Path) -> Result<&str, String> {
    if !cwd.is_absolute() {
        return Err("the caller's working directory must be absolute".into());
    }
    cwd.to_str().ok_or_else(|| "the caller's working directory must be UTF-8".into())
}

fn io_text(err: io::Error) -> String {
    err.to_string()
}

fn read_text(path: &Path) -> ResultText {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take((proto::MAX_REQUEST + 1) as u64).read_to_string(&mut text))
        .map_err(|err| format!("{}: {err}", path.display()))?;
    if text.len() > proto::MAX_REQUEST {
        return Err(format!("{} exceeds 32 MiB", path.display()));
    }
    Ok(text)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cookies(client: &Client, args: &[String], cwd: &Path) -> ResultText {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["list"] | ["list", _] => {
            let domain = args.get(1).map(|text| text.trim_matches('.').to_ascii_lowercase());
            let jar = lock(client.jar());
            let mut out = String::new();
            for cookie in jar.all() {
                if domain.as_ref().is_some_and(|domain| {
                    cookie.domain != *domain
                        && !cookie.domain.strip_suffix(domain.as_str()).is_some_and(|prefix| prefix.ends_with('.'))
                }) {
                    continue;
                }
                let _ = writeln!(
                    out,
                    "{}\t{}\t{}",
                    agent::clean(&cookie.domain, 253),
                    agent::clean(&cookie.name, 256),
                    agent::clean(&cookie.path, 1024)
                );
            }
            if out.is_empty() {
                out.push_str("No cookies\n");
            }
            Ok(out)
        }
        ["import", file] => {
            let text = read_text(&caller_path(cwd, file)?)?;
            lock(client.jar()).import(&text).map(|count| format!("Imported {count} cookies\n"))
        }
        ["clear"] | ["clear", _] => {
            lock(client.jar()).clear(args.get(1).map(String::as_str));
            Ok("ok\n".into())
        }
        _ => Err("Usage: mote cookies [list [domain]|import file|clear [domain]]".into()),
    }
}

fn save(page: &Page, source: &str, destination: &Path, client: &Client, state: &Arc<TabState>) -> ResultText {
    let recorded = if !source.is_empty() && source.bytes().all(|byte| byte.is_ascii_digit()) {
        let index = source.parse::<usize>().ok().and_then(|index| index.checked_sub(1));
        Some(index.and_then(|index| page.downloads().get(index)).ok_or("download number not found")?)
    } else {
        None
    };
    let raw = if let Some(download) = recorded {
        if let Some(bytes) = &download.data {
            write_download(destination, bytes, &state.canceled)?;
            return Ok("ok\n".into());
        }
        download.url.as_deref().ok_or("download contains neither data nor a URL")?
    } else {
        source
    };
    if raw.starts_with("data:") {
        let (_, bytes) = net::parse_data_url(raw).ok_or("invalid data URL")?;
        write_download(destination, &bytes, &state.canceled)?;
        return Ok("ok\n".into());
    }
    let url = url::Url::parse(raw)
        .or_else(|_| url::Url::parse(&page.url())?.join(raw))
        .map_err(|err| format!("invalid download URL: {err}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("save needs an HTTP(S) URL or a recorded download".into());
    }
    let request = download_request(url, recorded.map(|download| (download.origin.as_str(), &download.top_site)));
    let mut stage = Stage::new(destination).map_err(io_text)?;
    let destination = destination.to_path_buf();
    let state = state.clone();
    let (done, wait) = mpsc::channel();
    let _abort = client.start(
        request,
        Box::new(move |chunk| {
            let result = if state.canceled.load(Ordering::Acquire) {
                Err("tab closed".into())
            } else {
                match chunk {
                    Chunk::Head(head) if !(200..300).contains(&head.status) => {
                        Err(format!("download HTTP {}", head.status))
                    }
                    Chunk::Head(_) => return true,
                    Chunk::Data(bytes) => match stage.file.write_all(&bytes) {
                        Ok(()) => return true,
                        Err(err) => Err(format!("write {}: {err}", destination.display())),
                    },
                    Chunk::End => stage.commit(&destination).map_err(io_text),
                    Chunk::Error(err) => Err(err),
                }
            };
            let _ = done.send(result.map(|()| "ok\n".into()));
            false
        }),
    );
    wait.recv().unwrap_or_else(|_| Err("download ended without a result".into()))
}

fn download_request(url: url::Url, initiator: Option<(&str, &url::Url)>) -> net::Request {
    let (origin, top_site) =
        initiator.map_or((None, None), |(origin, top_site)| (Some(origin.to_owned()), Some(top_site.clone())));
    net::Request {
        method: "GET".into(),
        url,
        headers: Vec::new(),
        body: None,
        mode: net::Mode::Navigate,
        creds: net::Creds::Include,
        redirect: net::Redirect::Follow,
        origin,
        top_site,
        referrer: None,
        dest: "empty",
        timeout: DOWNLOAD_TIMEOUT,
    }
}

fn write_download(destination: &Path, bytes: &[u8], canceled: &AtomicBool) -> Result<(), String> {
    let mut stage = Stage::new(destination).map_err(io_text)?;
    stage.file.write_all(bytes).map_err(io_text)?;
    if canceled.load(Ordering::Acquire) {
        return Err("tab closed".into());
    }
    stage.commit(destination).map_err(io_text)
}

struct Stage {
    path: PathBuf,
    file: File,
}

impl Stage {
    fn new(destination: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = destination.parent().ok_or_else(|| io::Error::other("output path has no parent"))?;
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".mote-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(file) => return Ok(Self { path, file }),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
                Err(err) => return Err(err),
            }
        }
    }

    fn commit(&mut self, destination: &Path) -> io::Result<()> {
        fs::rename(&self.path, destination)?;
        self.path.clear();
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(step: Step) -> Req {
        Req {
            session: "work".into(),
            tab: None,
            step,
            quiet: true,
            vars: BTreeMap::new(),
            stdin: None,
            cwd: PathBuf::from("/caller"),
        }
    }

    #[test]
    fn prepared_run_uses_caller_paths_and_keeps_substitutions_inside_arguments() {
        let mut req = request(Step {
            cmd: "run".into(),
            args: vec!["upload e3 $file; click e2".into(), "file=a b; stop".into()],
            flags: BTreeMap::new(),
        });
        let Prepared::Run(steps) = prepare(&mut req, Path::new("/unused")).unwrap() else {
            panic!("expected plan");
        };
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].args, ["e3", "a b; stop"]);
        assert_eq!(steps[0].flags["cwd"], "/caller");
        assert!(steps[1].flags.contains_key("q"));
    }

    #[test]
    fn watchdog_retires_the_stalled_tab_and_keeps_another_tab_running() {
        let (tx, _) = mpsc::channel();
        let now = Instant::now();
        let (stalled_tx, stalled_events) = mpsc::channel();
        let (stalled_reply, stalled_result) = mpsc::channel();
        let (queued_reply, queued_result) = mpsc::channel();
        let (healthy_tx, healthy_events) = mpsc::channel();
        let (healthy_reply, healthy_result) = mpsc::channel();
        let mut server = Server {
            tx,
            profiles: PathBuf::new(),
            plans: PathBuf::new(),
            sessions: BTreeMap::from([(
                "work".into(),
                Session {
                    current: Some(1),
                    last_tab: 2,
                    tabs: BTreeMap::from([
                        (
                            1,
                            Tab {
                                tx: stalled_tx,
                                running: Some(Running { deadline: now, reply: stalled_reply }),
                                queue: VecDeque::from([Pending {
                                    work: Work::Step(Step::default()),
                                    budget: IPC_TIMEOUT,
                                    reply: queued_reply,
                                }]),
                                state: Arc::default(),
                            },
                        ),
                        (
                            2,
                            Tab {
                                tx: healthy_tx,
                                running: Some(Running { deadline: now + IPC_TIMEOUT, reply: healthy_reply }),
                                queue: VecDeque::new(),
                                state: Arc::default(),
                            },
                        ),
                    ]),
                    ..Session::new(Jar::new(), Storage::default(), PathBuf::new(), PathBuf::new())
                },
            )]),
            started: now,
            stopping: false,
            restarting: false,
            terminals: Vec::new(),
            writer: StateWriter::default(),
            retired: VecDeque::new(),
        };
        *lock(&server.sessions["work"].tabs[&1].state.info) =
            TabInfo { url: "https://example.test/".into(), nodes: 12, clear_host: Some("example.test".into()) };
        assert!(server.tab_rows(None).contains("* work/1\t12 nodes\thttps://example.test/"));
        assert_eq!(server.tab_rows(Some("work")), "* 1\thttps://example.test/\n  2\tabout:blank\n");
        assert!(server.expire_tabs(now));
        assert!(server.tab_rows(None).contains("detached_tabs=1"));
        assert_eq!(server.restart_deadline(), None);
        for response in [stalled_result, queued_result] {
            let answer = response.try_recv().expect("timed out reply").response;
            assert!(!answer.ok);
            assert_eq!(answer.out, TIMEOUT_ERROR);
        }
        assert!(matches!(stalled_events.try_recv(), Ok(Event::Stop)));
        assert!(healthy_events.try_recv().is_err());
        assert!(matches!(healthy_result.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert_eq!(server.sessions["work"].current, Some(2));
        assert!(!server.complete("work", 1, now, Ok("late".into())));
        let grace = now + RETIRED_GRACE;
        for id in 3..=6 {
            let (tx, _rx) = mpsc::channel();
            let tab = Tab { tx, running: None, queue: VecDeque::new(), state: Arc::default() };
            server.retired.push_back(RetiredTab::new("work", id, &tab, now));
        }
        assert_eq!(server.restart_deadline(), Some(grace));
        server.retired[0].state.exited.store(true, Ordering::Release);
        assert_eq!(server.restart_deadline(), None);
    }

    #[test]
    fn clear_accepts_sites_without_widening_a_public_suffix() {
        assert_eq!(parse_clear_host("https://a.example.com:123/a").as_deref(), Some("a.example.com"));
        assert_eq!(parse_clear_host("[::1]:123").as_deref(), Some("[::1]"));
        assert_eq!(parse_clear_host("localhost").as_deref(), Some("localhost"));
        for input in ["co.uk", "com.", "about:blank", "file:///tmp/a", "site.test/path", "x@y.test"] {
            assert_eq!(parse_clear_host(input), None, "{input}");
        }
    }

    #[test]
    fn only_a_direct_save_has_no_request_initiator() {
        let destination = url::Url::parse("https://cdn.example.test/archive").unwrap();
        let page = url::Url::parse("https://top.example.test/index").unwrap();
        let recorded = download_request(destination.clone(), Some(("https://frame.other.test", &page)));
        assert_eq!(recorded.origin.as_deref(), Some("https://frame.other.test"));
        assert_eq!(recorded.top_site.as_ref(), Some(&page));
        let direct = download_request(destination, None);
        assert!(direct.origin.is_none() && direct.top_site.is_none());
    }

    #[test]
    fn eval_dash_passes_stdin_as_one_script() {
        let mut req = request(Step { cmd: "eval".into(), args: vec!["-".into()], flags: BTreeMap::new() });
        req.stdin = Some("let a = 1;\na + 1".into());
        let Prepared::Step(step) = prepare(&mut req, Path::new("/unused")).unwrap() else {
            panic!("expected eval");
        };
        assert_eq!(step.args, ["let a = 1;\na + 1"]);
    }
}
