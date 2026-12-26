mod bind_codec;
pub mod bind_dom;
pub mod bind_host;
mod bind_worker;

use crate::dom::{NodeId, SharedDom, select::SelectorCache, style::Style};
use rquickjs::{
    ArrayBuffer, Class, Coerced, Context, Ctx, Error, Exception, Function, Object, Promise, Runtime, Value,
    function::{Args, This},
    qjs,
};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    mem::MaybeUninit,
    ptr::{self, NonNull},
    rc::{Rc, Weak},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub type FrameId = u32;

pub trait Host {
    fn dom_event(&self, ev: HostEvent);
    fn module_source(&self, url: &str, referrer: &str) -> Result<String, String>;
    fn resolve_module(&self, spec: &str, base: &str) -> Result<String, String>;
    fn log(&self, level: &str, text: &str);
    fn any(self: Rc<Self>) -> Rc<dyn Any>;
}

pub enum HostEvent {
    Script(NodeId),
    Link(NodeId),
    Frame(NodeId),
}

pub enum Arg<'a> {
    Null,
    Bool(bool),
    Num(f64),
    Str(&'a str),
    Node(Option<NodeId>),
    Bytes(Vec<u8>),
    Message(Rc<Vec<u8>>),
    Json(&'a serde_json::Value),
}

pub enum Ret {
    Undefined,
    Bool(bool),
    Num(f64),
    Str(String),
    Json(serde_json::Value),
}

const DEFAULT_BUDGET: Duration = Duration::from_secs(5);
const TIMEOUT: &str = "JavaScript deadline exceeded";
const CANCELED: &str = "JavaScript execution canceled";
const MAX_MODULE_DEPTH: u8 = 64;

type RejectionKey = (*mut qjs::JSContext, *mut c_void);
type Rejections = HashMap<RejectionKey, (qjs::JSValue, qjs::JSValue)>;

thread_local! {
    // rquickjs owns the C context's opaque pointer for its class-prototype cache.
    static REALMS: RefCell<HashMap<NonNull<qjs::JSContext>, Weak<RealmState>>> = RefCell::new(HashMap::new());
    static JSON_MODULE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn loading_json_module() -> bool {
    JSON_MODULE.get()
}

#[derive(Default)]
struct Driver {
    raw: Cell<*mut qjs::JSRuntime>,
    deadline: Cell<Option<Instant>>,
    interrupted: Cell<bool>,
    canceled: RefCell<Option<Arc<AtomicBool>>>,
    codec_quota: Rc<Cell<usize>>,
    rejections: RefCell<Rejections>,
    retired: RefCell<Vec<Context>>,
}

struct Budget<'a> {
    driver: &'a Driver,
    installed: bool,
}

impl Drop for Budget<'_> {
    fn drop(&mut self) {
        if self.installed || self.driver.interrupted.get() {
            self.driver.deadline.set(None);
        }
    }
}

impl Driver {
    fn budget(&self) -> Budget<'_> {
        let installed = self.deadline.get().is_none();
        if installed {
            self.deadline.set(Some(Instant::now() + DEFAULT_BUDGET));
        }
        self.interrupted.set(false);
        Budget { driver: self, installed }
    }

    fn canceled(&self) -> bool {
        self.canceled.borrow().as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn expired(&self) -> bool {
        self.canceled() || self.deadline.get().is_some_and(|t| Instant::now() >= t)
    }

    fn interruption(&self) -> &'static str {
        if self.canceled() { CANCELED } else { TIMEOUT }
    }

    fn track<'js>(&self, ctx: Ctx<'js>, promise: Value<'js>, reason: Value<'js>, handled: bool) {
        let raw = ctx.as_raw().as_ptr();
        if state(&ctx).is_none() {
            return;
        }
        let key = (raw, unsafe { qjs::JS_VALUE_GET_PTR(promise.as_raw()) });
        let previous = if handled {
            self.rejections.borrow_mut().remove(&key)
        } else if self.interrupted.get() && unsafe { qjs::JS_IsUncatchableError(reason.as_raw()) } {
            return;
        } else {
            let pair = unsafe { (qjs::JS_DupValue(raw, promise.as_raw()), qjs::JS_DupValue(raw, reason.as_raw())) };
            self.rejections.borrow_mut().insert(key, pair)
        };
        if let Some((promise, reason)) = previous {
            unsafe {
                qjs::JS_FreeValue(raw, promise);
                qjs::JS_FreeValue(raw, reason);
            }
        }
    }

    fn clear_rejections(&self, ctx: *mut qjs::JSContext) {
        self.rejections.borrow_mut().retain(|(raw, _), (promise, reason)| {
            if *raw != ctx {
                return true;
            }
            unsafe {
                qjs::JS_FreeValue(ctx, *promise);
                qjs::JS_FreeValue(ctx, *reason);
            }
            false
        });
    }

    fn report_rejections(&self) {
        if self.interrupted.get() {
            return;
        }
        let pending = std::mem::take(&mut *self.rejections.borrow_mut());
        for ((raw, _), (promise, reason)) in pending {
            // Realm::drop removes these entries before releasing its Context.
            let ctx = unsafe { Ctx::from_raw(NonNull::new_unchecked(raw)) };
            let reason = unsafe { Value::from_raw(ctx.clone(), reason) };
            unsafe { qjs::JS_FreeValue(raw, promise) };
            let details = exception_text(&ctx, &reason);
            let hook = hooks_in(&ctx).and_then(|h| h.get::<_, Function>("error").ok());
            if let Some(hook) = hook {
                let (url, line) = error_location(&details);
                if let Err(e) = hook.call::<_, ()>((details.as_str(), url, line)) {
                    let error = format_error(&ctx, e);
                    if let Some(s) = state(&ctx) {
                        s.host.log("error", &error);
                    }
                }
            } else {
                clear_exception(&ctx);
                if let Some(s) = state(&ctx) {
                    s.host.log("error", &details);
                }
            }
        }
    }

    fn drain_jobs(&self) -> bool {
        let rt = self.raw.get();
        if rt.is_null() {
            return false;
        }
        let mut ran = false;
        loop {
            if self.interrupted.get() || self.expired() {
                self.interrupted.set(true);
                break;
            }
            let Some(raw) = NonNull::new(unsafe { qjs::JS_GetPendingJobContext(rt) }) else {
                break;
            };
            // The queue's context pointer is borrowed, even on the failure path.
            let ctx = unsafe { Ctx::from_raw(raw) };
            let mut job_ctx = ptr::null_mut();
            let count = unsafe { qjs::JS_ExecutePendingJob(rt, &mut job_ctx) };
            ran = true;
            if count < 0 {
                let message = format_error(&ctx, Error::Exception);
                if let Some(s) = state(&ctx) {
                    s.host.log("error", &message);
                }
            }
        }
        if !unsafe { qjs::JS_IsJobPending(rt) } {
            self.retired.borrow_mut().clear();
        }
        ran
    }
}

pub struct Js {
    runtime: Runtime,
    driver: Rc<Driver>,
}

struct RealmState {
    host: Rc<dyn Host>,
    hooks: Cell<Option<qjs::JSValue>>,
    error_stack_getter: Cell<Option<qjs::JSValue>>,
    root_module: RefCell<Option<RootModule>>,
    referrer: RefCell<String>,
    module_depth: Cell<u8>,
    pending_modules: RefCell<HashMap<String, qjs::JSValue>>,
}

struct RootModule {
    url: String,
    source: String,
    normalize: bool,
}

pub struct Realm {
    context: Context,
    state: Rc<RealmState>,
    driver: Rc<Driver>,
    bindings: Option<Rc<bind_dom::Bindings>>,
}

fn state(ctx: &Ctx<'_>) -> Option<Rc<RealmState>> {
    REALMS.with(|realms| realms.borrow().get(&ctx.as_raw())?.upgrade())
}

pub(crate) fn hooks_in<'js>(ctx: &Ctx<'js>) -> Option<Object<'js>> {
    let value = state(ctx)?.hooks.get()?;
    let raw = unsafe { qjs::JS_DupValue(ctx.as_raw().as_ptr(), value) };
    unsafe { Value::from_raw(ctx.clone(), raw) }.into_object()
}

impl Default for Js {
    fn default() -> Self {
        Self::new()
    }
}

impl Js {
    pub fn new() -> Self {
        let runtime = Runtime::new().expect("create QuickJS runtime");
        let driver = Rc::new(Driver::default());
        runtime.set_memory_limit(256 * 1024 * 1024);
        runtime.set_max_stack_size(1024 * 1024);
        let interrupt = Rc::downgrade(&driver);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            interrupt.upgrade().is_some_and(|driver| {
                let expired = driver.expired();
                if expired {
                    driver.interrupted.set(true);
                }
                expired
            })
        })));
        let tracker = Rc::downgrade(&driver);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(move |ctx, promise, reason, handled| {
            if let Some(driver) = tracker.upgrade() {
                driver.track(ctx, promise, reason, handled);
            }
        })));
        Js { runtime, driver }
    }

    pub(crate) fn set_canceled(&self, canceled: Arc<AtomicBool>) {
        self.driver.canceled.replace(Some(canceled));
    }

    pub fn realm(
        &self,
        host: Rc<dyn Host>,
        dom: SharedDom,
        style: Rc<RefCell<Style>>,
        sel: Rc<RefCell<SelectorCache>>,
        frame: FrameId,
    ) -> Result<Realm, String> {
        let doc =
            dom.borrow().documents().nth(frame as usize).ok_or_else(|| format!("no document for frame {frame}"))?;
        self.realm_for_document(host, dom, style, sel, doc)
    }

    pub(crate) fn realm_for_document(
        &self,
        host: Rc<dyn Host>,
        dom: SharedDom,
        style: Rc<RefCell<Style>>,
        sel: Rc<RefCell<SelectorCache>>,
        doc: NodeId,
    ) -> Result<Realm, String> {
        self.create_realm(host, dom, style, sel, doc, Prelude::Browser)
    }

    fn create_realm(
        &self,
        host: Rc<dyn Host>,
        dom: SharedDom,
        style: Rc<RefCell<Style>>,
        sel: Rc<RefCell<SelectorCache>>,
        doc: NodeId,
        prelude: Prelude<'_>,
    ) -> Result<Realm, String> {
        let context = Context::full(&self.runtime).map_err(|e| e.to_string())?;
        let bindings = Rc::new(bind_dom::Bindings::new(dom, style, sel, doc));
        let realm = self.realm_shell(context, host, Some(bindings));
        realm.enter(|ctx| self.initialize_realm(&realm, ctx, prelude))?;
        Ok(realm)
    }

    pub(crate) fn realm_for_document_in(
        &self,
        locked: &Ctx<'_>,
        host: Rc<dyn Host>,
        dom: SharedDom,
        style: Rc<RefCell<Style>>,
        sel: Rc<RefCell<SelectorCache>>,
        doc: NodeId,
    ) -> Result<Realm, String> {
        let rt = unsafe { qjs::JS_GetRuntime(locked.as_raw().as_ptr()) };
        if rt != self.driver.raw.get() {
            return Err("realm belongs to a different runtime".into());
        }
        let raw = NonNull::new(unsafe { qjs::JS_NewContext(rt) }).ok_or_else(|| Error::Allocation.to_string())?;
        // The caller is already executing JS on this lock and stack.
        let context = unsafe { Context::from_raw(raw, self.runtime.clone()) };
        let bindings = Rc::new(bind_dom::Bindings::new(dom, style, sel, doc));
        let realm = self.realm_shell(context, host, Some(bindings));
        let ctx = unsafe { Ctx::from_raw(raw) };
        self.initialize_realm(&realm, &ctx, Prelude::Browser).map_err(|e| format_error(&ctx, e))?;
        Ok(realm)
    }

    pub(crate) fn worker_realm(&self, host: Rc<dyn Host>, name: &str, kind: &str) -> Result<Realm, String> {
        let context = Context::full(&self.runtime).map_err(|e| e.to_string())?;
        let realm = self.realm_shell(context, host, None);
        realm.enter(|ctx| self.initialize_realm(&realm, ctx, Prelude::Worker { name, kind }))?;
        Ok(realm)
    }

    fn realm_shell(&self, context: Context, host: Rc<dyn Host>, bindings: Option<Rc<bind_dom::Bindings>>) -> Realm {
        Realm {
            context,
            state: Rc::new(RealmState {
                host,
                hooks: Cell::new(None),
                error_stack_getter: Cell::new(None),
                root_module: RefCell::new(None),
                referrer: RefCell::new(String::new()),
                module_depth: Cell::new(0),
                pending_modules: RefCell::new(HashMap::new()),
            }),
            driver: Rc::clone(&self.driver),
            bindings,
        }
    }

    fn initialize_realm<'js>(&self, realm: &Realm, ctx: &Ctx<'js>, prelude: Prelude<'_>) -> rquickjs::Result<()> {
        let raw = ctx.as_raw().as_ptr();
        unsafe {
            let rt = qjs::JS_GetRuntime(raw);
            if self.driver.raw.get().is_null() {
                qjs::JS_SetModuleLoaderFunc2(rt, None, Some(load_module), None, ptr::null_mut());
                qjs::JS_SetModuleNormalizeFunc2(rt, Some(normalize_module));
                qjs::JS_SetCanBlock(rt, false);
                self.driver.raw.set(rt);
            }
        }
        REALMS.with(|realms| realms.borrow_mut().insert(ctx.as_raw(), Rc::downgrade(&realm.state)));
        let g = ctx.globals();
        let error: Object = g.get("Error")?;
        let prototype: Object = error.get("prototype")?;
        if let Some((_, getter)) = own_property(ctx, prototype.as_value(), c"stack")? {
            realm.state.error_stack_getter.set(Some(unsafe { qjs::JS_DupValue(raw, getter.as_raw()) }));
        }
        let n = Object::new_proto(ctx.clone(), None)?;
        let h = Object::new_proto(ctx.clone(), None)?;
        let s = Object::new_proto(ctx.clone(), None)?;
        s.prop("H", h.as_value())?;
        realm.state.hooks.set(Some(unsafe { qjs::JS_DupValue(raw, h.as_raw()) }));
        let driver = Rc::downgrade(&self.driver);
        n.prop(
            "lazy",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, This(n): This<Object<'js>>, name: String| {
                if name == "worker" {
                    let state = state(&ctx).ok_or(Error::Unknown)?;
                    bind_worker::install_window(&ctx, &n, Rc::clone(&state.host))?;
                } else if name == "streams" {
                    let driver = driver.upgrade().ok_or(Error::Unknown)?;
                    bind_codec::install(&ctx, &n, Rc::clone(&driver.codec_quota))?;
                }
                prelude_function(&ctx, &name)
            })?,
        )?;
        if let Some(bindings) = &realm.bindings {
            bind_dom::install(ctx, &n, Rc::clone(bindings), Rc::clone(&realm.state.host))?;
        }
        if !matches!(prelude, Prelude::Script(_)) {
            bind_host::install(ctx, &n, Rc::clone(&realm.state.host))?;
        }
        match prelude {
            Prelude::Browser => {
                prelude_function(ctx, "core")?.call::<_, ()>((n.as_value(), g.as_value(), s.as_value()))?
            }
            Prelude::Worker { name, kind } => {
                bind_worker::install_scope(ctx, &n, Rc::clone(&realm.state.host), kind)?;
                let worker = Object::new_proto(ctx.clone(), None)?;
                worker.prop("name", name)?;
                worker.prop("type", kind)?;
                s.prop("worker", worker)?;
                let bytes = bind_worker::BOOTSTRAP.as_ref().map_err(|error| Exception::throw_internal(ctx, error))?;
                bytecode_function(ctx, bytes)?.call::<_, ()>((n.as_value(), g.as_value(), s.as_value()))?;
            }
            Prelude::Script(text) => return ctx.eval::<Function, _>(text)?.call::<_, ()>((n, g, s)),
        }
        prelude_function(ctx, "web")?.call::<_, ()>((n, g, s))
    }

    pub fn set_deadline(&self, t: Option<Instant>) {
        self.driver.deadline.set(t);
    }

    pub fn run_jobs(&self) -> bool {
        let _budget = self.driver.budget();
        if let Some(rt) = NonNull::new(self.driver.raw.get()) {
            unsafe { qjs::JS_UpdateStackTop(rt.as_ptr()) };
        }
        let ran = self.driver.drain_jobs();
        self.driver.report_rejections();
        ran
    }

    pub fn gc(&self) {
        self.runtime.run_gc();
    }

    pub(crate) fn compress_idle_sources(&self) {
        let raw = self.driver.raw.get();
        if !raw.is_null() {
            unsafe { mote_js_trim_idle(raw, deflate_source, inflate_source) };
        }
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        let raw = self.driver.raw.get();
        if raw.is_null() { 0 } else { unsafe { mote_js_allocated_bytes(raw) } }
    }

    pub fn memory_used(&self) -> usize {
        self.runtime.memory_usage().memory_used_size.max(0) as usize
    }
}

type DeflateSource = unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> usize;
type InflateSource = unsafe extern "C" fn(*const u8, usize, usize, *mut u8, usize) -> bool;

unsafe extern "C" {
    fn mote_js_allocated_bytes(rt: *const qjs::JSRuntime) -> usize;
    fn mote_js_trim_idle(rt: *mut qjs::JSRuntime, deflate: DeflateSource, inflate: InflateSource);
}

unsafe extern "C" fn deflate_source(src: *const u8, len: usize, dest: *mut u8, cap: usize) -> usize {
    let input = unsafe { std::slice::from_raw_parts(src, len) };
    let output = unsafe { std::slice::from_raw_parts_mut(dest.cast(), cap) };
    let mut encoder = flate2::Compress::new(flate2::Compression::fast(), false);
    match encoder.compress_uninit(input, output, flate2::FlushCompress::Finish) {
        Ok(flate2::Status::StreamEnd) => encoder.total_out() as usize,
        _ => 0,
    }
}

unsafe extern "C" fn inflate_source(src: *const u8, len: usize, mut skip: usize, dest: *mut u8, size: usize) -> bool {
    use std::mem::MaybeUninit;

    let input = unsafe { std::slice::from_raw_parts(src, len) };
    let output = unsafe { std::slice::from_raw_parts_mut(dest.cast(), size) };
    let mut decoder = flate2::Decompress::new(false);
    let mut fill = |mut output: &mut [MaybeUninit<u8>]| {
        while !output.is_empty() {
            let consumed = decoder.total_in();
            let produced = decoder.total_out();
            if decoder.decompress_uninit(&input[consumed as usize..], output, flate2::FlushDecompress::None).is_err() {
                return false;
            }
            let wrote = (decoder.total_out() - produced) as usize;
            if wrote == 0 && consumed == decoder.total_in() {
                return false;
            }
            output = &mut output[wrote..];
        }
        true
    };
    let mut discard = [MaybeUninit::<u8>::uninit(); 4096];
    while skip != 0 {
        let chunk = skip.min(discard.len());
        if !fill(&mut discard[..chunk]) {
            return false;
        }
        skip -= chunk;
    }
    fill(output)
}

impl Drop for Realm {
    fn drop(&mut self) {
        // Context ownership keeps the runtime alive. Release raw roots without a
        // nested runtime lock, including on failed synchronous iframe creation.
        let context = self.context.as_raw();
        let raw = context.as_ptr();
        let _ = REALMS.try_with(|realms| realms.borrow_mut().remove(&context));
        self.driver.clear_rejections(raw);
        for (_, promise) in self.state.pending_modules.borrow_mut().drain() {
            unsafe { qjs::JS_FreeValue(raw, promise) };
        }
        for value in [self.state.hooks.take(), self.state.error_stack_getter.take()].into_iter().flatten() {
            unsafe { qjs::JS_FreeValue(raw, value) };
        }
        if let Some(bindings) = &self.bindings {
            bindings.release_pins();
        }
        let rt = self.driver.raw.get();
        if !rt.is_null() && unsafe { qjs::JS_IsJobPending(rt) } {
            // Jobs can outlive the page frame and retain only a borrowed context pointer.
            self.driver.retired.borrow_mut().push(self.context.clone());
        }
    }
}

impl Realm {
    fn enter<T>(&self, f: impl for<'js> FnOnce(&Ctx<'js>) -> rquickjs::Result<T>) -> Result<T, String> {
        let _budget = self.driver.budget();
        self.context.with(|ctx| {
            if self.driver.expired() {
                self.driver.interrupted.set(true);
                return Err(self.driver.interruption().into());
            }
            let result = f(&ctx);
            if self.driver.interrupted.get() || self.driver.expired() {
                self.driver.interrupted.set(true);
                clear_exception(&ctx);
                return Err(self.driver.interruption().into());
            }
            result.map_err(|e| format_error(&ctx, e))
        })
    }

    pub fn eval_script(&self, src: &str, url: &str) -> Result<(), String> {
        self.enter(|ctx| eval_script_in(ctx, src, url))
    }

    pub(crate) fn eval_classic(&self, src: &str, url: &str, node: Option<NodeId>) -> Result<(), String> {
        self.enter(|ctx| {
            let current = if let Some(bindings) = &self.bindings {
                let hooks = hooks_in(ctx).ok_or(Error::Unknown)?;
                let current: Function = hooks.get("current")?;
                current.call::<_, ()>((bindings.pin_node(node),))?;
                Some(current)
            } else {
                None
            };
            let result = eval_script_in(ctx, src, url);
            if self.driver.canceled() {
                return result;
            }
            let exception = matches!(&result, Err(Error::Exception)).then(|| ctx.catch());
            if !self.driver.interrupted.get() && !self.driver.expired() {
                self.driver.drain_jobs();
                self.driver.report_rejections();
            }
            let timed_out = self.driver.interrupted.get() || self.driver.expired();
            let saved = (timed_out && current.is_some())
                .then(|| self.driver.deadline.replace(Some(Instant::now() + Duration::from_millis(25))));
            let restore = current.map_or(Ok(()), |current| current.call::<_, ()>((0_u32,)));
            if let Some(saved) = saved {
                self.driver.deadline.set(saved);
                self.driver.interrupted.set(true);
            } else if matches!(&restore, Err(Error::Exception)) && result.is_err() {
                clear_exception(ctx);
            }
            if let Some(exception) = exception {
                return Err(ctx.throw(exception));
            }
            result.and(restore)
        })
    }

    pub fn eval_module(&self, src: &str, url: &str) -> Result<(), String> {
        self.start_module(src, url, false).map(|_| ())
    }

    pub(crate) fn eval_module_pending(&self, src: &str, url: &str) -> Result<bool, String> {
        self.start_module(src, url, true)
    }

    fn start_module(&self, src: &str, url: &str, track: bool) -> Result<bool, String> {
        let url = url::Url::parse(url).map_err(|e| format!("invalid module URL: {e}"))?.to_string();
        self.enter(|ctx| {
            if track && self.state.pending_modules.borrow().contains_key(&url) {
                return Ok(true);
            }
            let name = CString::new(url.as_bytes())?;
            let previous = self.state.root_module.replace(Some(RootModule {
                url: url.clone(),
                source: src.to_owned(),
                normalize: true,
            }));
            let raw = ctx.as_raw().as_ptr();
            let promise = unsafe { qjs::JS_LoadModule(raw, name.as_ptr(), name.as_ptr(), qjs::JS_UNDEFINED) };
            self.state.root_module.replace(previous);
            let promise = Promise::from_value(checked_value(ctx, promise)?)?;
            self.driver.drain_jobs();
            if let Some(result) = promise.result::<()>() {
                result?;
                self.driver.report_rejections();
                return Ok(false);
            }
            if track && !self.driver.interrupted.get() {
                let promise = unsafe {
                    qjs::JS_PromiseMarkAsHandled(raw, promise.as_raw());
                    qjs::JS_DupValue(raw, promise.as_raw())
                };
                self.state.pending_modules.borrow_mut().insert(url, promise);
            }
            self.driver.report_rejections();
            Ok(true)
        })
    }

    pub(crate) fn poll_module(&self, url: &str) -> Result<bool, String> {
        let url = url::Url::parse(url).map_err(|e| format!("invalid module URL: {e}"))?.to_string();
        self.enter(|ctx| {
            let Some(promise) = self.state.pending_modules.borrow().get(&url).copied() else {
                return Ok(true);
            };
            let raw = ctx.as_raw().as_ptr();
            let promise = unsafe { Value::from_raw(ctx.clone(), qjs::JS_DupValue(raw, promise)) };
            match Promise::from_value(promise)?.result::<()>() {
                None => Ok(false),
                Some(result) => {
                    if let Some(promise) = self.state.pending_modules.borrow_mut().remove(&url) {
                        unsafe { qjs::JS_FreeValue(raw, promise) };
                    }
                    result.map(|()| true)
                }
            }
        })
    }

    pub fn eval_value(&self, src: &str) -> Result<String, String> {
        let Ret::Num(token) = self.hook("evalStart", &[Arg::Str(src)])? else {
            return Err("evalStart did not return a token".into());
        };
        match self.hook("evalPoll", &[Arg::Num(token)])? {
            Ret::Json(serde_json::Value::Null) => Ok(format!("PENDING:{token}")),
            Ret::Json(result) => match (result["ok"].as_bool(), result["text"].as_str()) {
                (Some(true), Some(text)) => Ok(text.to_owned()),
                (Some(false), Some(text)) => Err(text.to_owned()),
                _ => Err("evalPoll returned an invalid result".into()),
            },
            _ => Err("evalPoll returned an invalid result".into()),
        }
    }

    pub fn hook(&self, name: &str, args: &[Arg<'_>]) -> Result<Ret, String> {
        self.call_hook(name, args, true)
    }

    pub(crate) fn hook_inspect(&self, name: &str, args: &[Arg<'_>]) -> Result<Ret, String> {
        self.call_hook(name, args, false)
    }

    fn call_hook(&self, name: &str, args: &[Arg<'_>], checkpoint: bool) -> Result<Ret, String> {
        self.enter(|ctx| {
            let h = hooks_in(ctx).ok_or(Error::Unknown)?;
            let f: Function = h.get(name)?;
            let mut js_args = Args::new(ctx.clone(), args.len());
            js_args.this(h)?;
            for arg in args {
                match arg {
                    Arg::Null => js_args.push_arg(Value::new_null(ctx.clone()))?,
                    Arg::Bool(value) => js_args.push_arg(*value)?,
                    Arg::Num(value) => js_args.push_arg(*value)?,
                    Arg::Str(value) => js_args.push_arg(*value)?,
                    Arg::Node(id) => js_args.push_arg(self.bindings.as_ref().map_or(0, |dom| dom.pin_node(*id)))?,
                    Arg::Bytes(bytes) => js_args.push_arg(ArrayBuffer::new_copy(ctx.clone(), bytes)?)?,
                    Arg::Message(bytes) => js_args.push_arg(MessageHandle::value(ctx, bytes)?)?,
                    Arg::Json(value) => js_args.push_arg(ctx.json_parse(value.to_string())?)?,
                }
            }
            let res = js_args.apply::<Value>(&f);
            if checkpoint {
                let exception = matches!(&res, Err(Error::Exception)).then(|| ctx.catch());
                self.driver.drain_jobs();
                self.driver.report_rejections();
                if let Some(exception) = exception {
                    return Err(ctx.throw(exception));
                }
            }
            ret(ctx, res?)
        })
    }
}

#[derive(rquickjs::class::Trace)]
#[rquickjs::class]
struct MessageHandle {
    #[qjs(skip_trace)]
    bytes: Weak<Vec<u8>>,
    realm: usize,
}

// The handle contains no JavaScript references.
unsafe impl<'js> rquickjs::JsLifetime<'js> for MessageHandle {
    type Changed<'to> = Self;
}

impl MessageHandle {
    fn value<'js>(ctx: &Ctx<'js>, bytes: &Rc<Vec<u8>>) -> rquickjs::Result<Value<'js>> {
        Class::instance(ctx.clone(), Self { bytes: Rc::downgrade(bytes), realm: ctx.as_raw().as_ptr() as usize })
            .map(Class::into_value)
    }
}

pub(crate) fn message_bytes(value: &Value<'_>) -> rquickjs::Result<Rc<Vec<u8>>> {
    let ctx = value.ctx();
    let invalid = || Exception::throw_type(ctx, "Invalid or expired message handle");
    let handle = Class::<MessageHandle>::from_value(value).map_err(|_| invalid())?;
    let bytes = {
        let mut handle = handle.borrow_mut();
        if handle.realm == ctx.as_raw().as_ptr() as usize { std::mem::take(&mut handle.bytes).upgrade() } else { None }
    };
    bytes.ok_or_else(invalid)
}

pub(crate) fn eval_script_in<'js>(ctx: &Ctx<'js>, src: &str, url: &str) -> rquickjs::Result<()> {
    let mut options = rquickjs::context::EvalOptions::default();
    options.strict = false;
    options.filename = Some(url.to_owned());
    ctx.eval_with_options(src, options)
}

fn ret<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Ret> {
    if value.is_undefined() {
        Ok(Ret::Undefined)
    } else if let Some(x) = value.as_bool() {
        Ok(Ret::Bool(x))
    } else if let Some(x) = value.as_number() {
        Ok(Ret::Num(x))
    } else if let Some(x) = value.as_string() {
        Ok(Ret::Str(x.to_string_lossy()?))
    } else if let Some(json) = ctx.json_stringify(value)? {
        Ok(Ret::Json(
            serde_json::from_str(&json.to_string_lossy()?).map_err(|e| Exception::throw_type(ctx, &e.to_string()))?,
        ))
    } else {
        Ok(Ret::Undefined)
    }
}

fn checked_value<'js>(ctx: &Ctx<'js>, value: qjs::JSValue) -> rquickjs::Result<Value<'js>> {
    if unsafe { qjs::JS_IsException(value) } {
        return Err(Error::Exception);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), value) })
}

fn clear_exception(ctx: &Ctx<'_>) {
    let raw = ctx.as_raw().as_ptr();
    unsafe {
        qjs::JS_ResetUncatchableError(raw);
        if qjs::JS_HasException(raw) {
            qjs::JS_FreeValue(raw, qjs::JS_GetException(raw));
        }
    }
}

pub(crate) fn format_error(ctx: &Ctx<'_>, error: Error) -> String {
    if !matches!(error, Error::Exception) {
        return error.to_string();
    }
    unsafe { qjs::JS_ResetUncatchableError(ctx.as_raw().as_ptr()) };
    let exception = ctx.catch();
    exception_text(ctx, &exception)
}

fn own_property<'js>(
    ctx: &Ctx<'js>,
    obj: &Value<'js>,
    key: &CStr,
) -> rquickjs::Result<Option<(Value<'js>, Value<'js>)>> {
    let raw = ctx.as_raw().as_ptr();
    unsafe {
        let atom = qjs::JS_NewAtom(raw, key.as_ptr());
        if atom == 0 {
            return Err(Error::Exception);
        }
        let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
        let found = qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), obj.as_raw(), atom);
        qjs::JS_FreeAtom(raw, atom);
        if found <= 0 {
            return if found < 0 { Err(Error::Exception) } else { Ok(None) };
        }
        let desc = desc.assume_init();
        qjs::JS_FreeValue(raw, desc.setter);
        Ok(Some((Value::from_raw(ctx.clone(), desc.value), Value::from_raw(ctx.clone(), desc.getter))))
    }
}

fn own_string<'js>(ctx: &Ctx<'js>, obj: &Value<'js>, key: &CStr) -> Option<String> {
    let result = own_property(ctx, obj, key)
        .and_then(|prop| prop.as_ref().and_then(|(v, _)| v.as_string()).map(|s| s.to_string_lossy()).transpose());
    result.unwrap_or_else(|_| {
        clear_exception(ctx);
        None
    })
}

fn error_stack<'js>(ctx: &Ctx<'js>, reason: &Value<'js>) -> Option<String> {
    // QuickJS stores Error stacks in [[ErrorData]], behind an inherited getter.
    // Call the cached intrinsic to avoid invoking a page-supplied `stack` accessor.
    if let Some(getter) = state(ctx).and_then(|s| s.error_stack_getter.get()) {
        let raw = ctx.as_raw().as_ptr();
        let value = unsafe { qjs::JS_Call(raw, getter, reason.as_raw(), 0, ptr::null_mut()) };
        match checked_value(ctx, value).and_then(|v| v.as_string().map(|s| s.to_string_lossy()).transpose()) {
            Ok(Some(stack)) => return Some(stack),
            Ok(None) => {}
            Err(_) => clear_exception(ctx),
        }
    }
    own_string(ctx, reason, c"stack")
}

fn exception_text<'js>(ctx: &Ctx<'js>, reason: &Value<'js>) -> String {
    if unsafe { qjs::JS_IsError(reason.as_raw()) } {
        let raw = ctx.as_raw().as_ptr();
        let mut message = own_string(ctx, reason, c"name")
            .or_else(|| {
                let proto = checked_value(ctx, unsafe { qjs::JS_GetPrototype(raw, reason.as_raw()) }).ok()?;
                if !proto.is_object() || unsafe { qjs::JS_IsProxy(proto.as_raw()) } {
                    return None;
                }
                own_string(ctx, &proto, c"name")
            })
            .unwrap_or_else(|| "Error".into());
        if let Some(text) = own_string(ctx, reason, c"message") {
            message.push_str(": ");
            message.push_str(&text);
        }
        if let Some(stack) = error_stack(ctx, reason)
            && let Some(line) = stack.lines().find(|line| !line.trim().is_empty())
        {
            message.push('\n');
            message.push_str(line.trim());
        }
        return message;
    }
    if !reason.is_object() {
        use rquickjs::FromJs;
        if let Ok(Coerced(text)) = Coerced::<String>::from_js(ctx, reason.clone()) {
            return text;
        }
        clear_exception(ctx);
    }
    "JavaScript exception".into()
}

pub(crate) fn error_location(details: &str) -> (&str, u32) {
    let Some((_, frame)) = details.rsplit_once('\n') else { return ("", 0) };
    let frame = frame
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once('(').map(|(_, loc)| loc))
        .unwrap_or_else(|| frame.strip_prefix("at ").unwrap_or(frame));
    let Some((head, last)) = frame.rsplit_once(':') else { return ("", 0) };
    if let Some((url, line)) = head.rsplit_once(':')
        && let Ok(line) = line.parse()
    {
        return (url, line);
    }
    (head, last.parse().unwrap_or(0))
}

enum Prelude<'a> {
    Browser,
    Worker {
        name: &'a str,
        kind: &'a str,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Script(&'a str),
}

type Bytecode = LazyLock<Result<Vec<u8>, String>>;

macro_rules! prelude {
    ($file:literal) => {
        LazyLock::new(|| compile_prelude(c"mote:prelude", include_str!(concat!("prelude/", $file, ".js"))))
    };
}

static CORE: Bytecode = prelude!("core");
static WEB: Bytecode = prelude!("web");
static INTL: Bytecode = prelude!("lazy/intl");
static IDB: Bytecode = prelude!("lazy/idb");
static CANVAS: Bytecode = prelude!("lazy/canvas");
static STREAMS: Bytecode = prelude!("lazy/streams");
static WORKER: Bytecode = prelude!("lazy/worker");
static MISC: Bytecode = prelude!("lazy/misc");
static XPATH: Bytecode = prelude!("lazy/xpath");
static TRANSPORT: Bytecode = prelude!("lazy/transport");
static MESSAGING: Bytecode = prelude!("lazy/messaging");
static PERFORMANCE: Bytecode = prelude!("lazy/performance");
static EXTRAS: Bytecode = prelude!("lazy/extras");

fn prelude_function<'js>(ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Function<'js>> {
    let file = match name {
        "core" => &CORE,
        "web" => &WEB,
        "intl" => &INTL,
        "idb" => &IDB,
        "canvas" => &CANVAS,
        "streams" => &STREAMS,
        "worker" => &WORKER,
        "misc" => &MISC,
        "xpath" => &XPATH,
        "transport" => &TRANSPORT,
        "messaging" => &MESSAGING,
        "performance" => &PERFORMANCE,
        "extras" => &EXTRAS,
        _ => return Err(Exception::throw_reference(ctx, "unknown prelude")),
    };
    let bytes = LazyLock::force(file).as_ref().map_err(|e| Exception::throw_internal(ctx, e))?;
    bytecode_function(ctx, bytes)
}

fn bytecode_function<'js>(ctx: &Ctx<'js>, bytes: &[u8]) -> rquickjs::Result<Function<'js>> {
    let raw = ctx.as_raw().as_ptr();
    unsafe {
        // The bytes were produced by this exact QuickJS build from trusted sources.
        let function = qjs::JS_ReadObject(raw, bytes.as_ptr(), bytes.len() as _, qjs::JS_READ_OBJ_BYTECODE as i32);
        if qjs::JS_IsException(function) {
            return Err(Error::Exception);
        }
        Function::from_value(checked_value(ctx, qjs::JS_EvalFunction(raw, function))?)
    }
}

fn compile_prelude(name: &CStr, source: &str) -> Result<Vec<u8>, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    let context = Context::full(&rt).map_err(|e| e.to_string())?;
    context.with(|ctx| unsafe {
        let raw = ctx.as_raw().as_ptr();
        let mut source = source.as_bytes().to_vec();
        source.push(0);
        let function = qjs::JS_Eval(
            raw,
            source.as_ptr().cast(),
            (source.len() - 1) as _,
            name.as_ptr(),
            (qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_STRICT | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
        );
        let function = checked_value(&ctx, function).map_err(|e| format_error(&ctx, e))?;
        let mut len = 0;
        let buf = qjs::JS_WriteObject(
            raw,
            &mut len,
            function.as_raw(),
            (qjs::JS_WRITE_OBJ_BYTECODE | qjs::JS_WRITE_OBJ_STRIP_SOURCE | qjs::JS_WRITE_OBJ_STRIP_DEBUG) as i32,
        );
        if buf.is_null() {
            return Err(format_error(&ctx, Error::Exception));
        }
        let bytes = std::slice::from_raw_parts(buf, len as usize).to_vec();
        qjs::js_free(raw, buf.cast());
        Ok(bytes)
    })
}

unsafe extern "C" fn normalize_module(
    raw: *mut qjs::JSContext,
    base: *const c_char,
    name: *const c_char,
    _attrs: qjs::JSValue,
    _: *mut c_void,
) -> *mut c_char {
    unsafe {
        let ctx = Ctx::from_raw(NonNull::new_unchecked(raw));
        let result = (|| {
            let state = state(&ctx).ok_or_else(|| Exception::throw_reference(&ctx, "module realm is closed"))?;
            let base = CStr::from_ptr(base).to_str()?;
            let name = CStr::from_ptr(name).to_str()?;
            if let Some(root) = state.root_module.borrow_mut().as_mut()
                && root.normalize
            {
                root.normalize = false;
                return Ok(qjs::js_strndup(raw, name.as_ptr().cast(), name.len() as _));
            }
            let url = state.host.resolve_module(name, base).map_err(|e| Exception::throw_reference(&ctx, &e))?;
            let mut referrer = state.referrer.borrow_mut();
            referrer.clear();
            referrer.push_str(base);
            Ok(qjs::js_strndup(raw, url.as_ptr().cast(), url.len() as _))
        })();
        match result {
            Ok(name) => name,
            Err(e) => {
                raise_native(&ctx, e);
                ptr::null_mut()
            }
        }
    }
}

unsafe extern "C" fn load_module(
    raw: *mut qjs::JSContext,
    name: *const c_char,
    _: *mut c_void,
    attrs: qjs::JSValue,
) -> *mut qjs::JSModuleDef {
    unsafe {
        let ctx = Ctx::from_raw(NonNull::new_unchecked(raw));
        let result = (|| {
            let state = state(&ctx).ok_or_else(|| Exception::throw_reference(&ctx, "module realm is closed"))?;
            let depth = state.module_depth.get();
            if depth == MAX_MODULE_DEPTH {
                return Err(Exception::throw_range(&ctx, "module graph nesting limit exceeded"));
            }
            // QuickJS resolves imports recursively even when compiling without evaluation.
            state.module_depth.set(depth + 1);
            let result = load_module_in(&ctx, &state, CStr::from_ptr(name), attrs);
            state.module_depth.set(depth);
            result
        })();
        match result {
            Ok(module) => module,
            Err(e) => {
                raise_native(&ctx, e);
                ptr::null_mut()
            }
        }
    }
}

fn raise_native(ctx: &Ctx<'_>, e: Error) {
    if !matches!(e, Error::Exception) {
        Exception::throw_internal(ctx, &e.to_string());
    }
}

fn load_module_in(
    ctx: &Ctx<'_>,
    state: &RealmState,
    name: &CStr,
    attrs: qjs::JSValue,
) -> rquickjs::Result<*mut qjs::JSModuleDef> {
    let raw = ctx.as_raw().as_ptr();
    let url = name.to_str()?;
    let mut json = false;
    if let Some(attrs) = unsafe { Value::from_raw(ctx.clone(), qjs::JS_DupValue(raw, attrs)) }.into_object() {
        for key in attrs.keys::<String>() {
            let key = key?;
            if key != "type" || attrs.get::<_, String>(key.as_str())? != "json" {
                return Err(Exception::throw_type(ctx, "unsupported import attribute"));
            }
            json = true;
        }
    }
    let explicit = {
        let mut root = state.root_module.borrow_mut();
        if root.as_ref().is_some_and(|root| root.url == url) { root.take() } else { None }
    };
    let source = match explicit {
        Some(root) => root.source,
        None => {
            let referrer = std::mem::take(&mut *state.referrer.borrow_mut());
            let previous = JSON_MODULE.replace(json);
            let result = state.host.module_source(url, &referrer);
            JSON_MODULE.set(previous);
            result.map_err(|e| Exception::throw_reference(ctx, &e))?
        }
    };
    let mut source = source.into_bytes();
    source.push(0);
    unsafe {
        if json {
            let value = qjs::JS_ParseJSON(raw, source.as_ptr().cast(), (source.len() - 1) as _, name.as_ptr());
            if qjs::JS_IsException(value) {
                return Err(Error::Exception);
            }
            let module = qjs::JS_NewCModule(raw, name.as_ptr(), Some(init_json_module));
            if module.is_null() {
                qjs::JS_FreeValue(raw, value);
                return Err(Error::Exception);
            }
            qjs::JS_SetModulePrivateValue(raw, module, value);
            if qjs::JS_AddModuleExport(raw, module, c"default".as_ptr()) < 0 {
                return Err(Error::Exception);
            }
            return Ok(module);
        }
        let compiled = qjs::JS_Eval(
            raw,
            source.as_ptr().cast(),
            (source.len() - 1) as _,
            name.as_ptr(),
            (qjs::JS_EVAL_TYPE_MODULE | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
        );
        let compiled = checked_value(ctx, compiled)?;
        let module = qjs::JS_VALUE_GET_PTR(compiled.as_raw()).cast();
        let meta = Object::from_value(checked_value(ctx, qjs::JS_GetImportMeta(raw, module))?)?;
        meta.set("url", url)?;
        Ok(module)
    }
}

unsafe extern "C" fn init_json_module(raw: *mut qjs::JSContext, module: *mut qjs::JSModuleDef) -> i32 {
    unsafe {
        let value = qjs::JS_GetModulePrivateValue(raw, module);
        qjs::JS_SetModulePrivateValue(raw, module, qjs::JS_UNDEFINED);
        qjs::JS_SetModuleExport(raw, module, c"default".as_ptr(), value)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dom::Dom;

    const URL: &str = "https://test.invalid/main.js";

    #[derive(Default)]
    pub(super) struct TestHost {
        pub modules: HashMap<&'static str, &'static str>,
        pub loads: RefCell<Vec<(String, String, bool)>>,
        pub events: RefCell<Vec<HostEvent>>,
        pub dom: Option<SharedDom>,
    }

    impl Host for TestHost {
        fn dom_event(&self, event: HostEvent) {
            if let Some(dom) = &self.dom {
                dom.borrow_mut().bump();
            }
            self.events.borrow_mut().push(event);
        }

        fn module_source(&self, url: &str, referrer: &str) -> Result<String, String> {
            self.loads.borrow_mut().push((url.into(), referrer.into(), loading_json_module()));
            self.modules.get(url).map(|s| (*s).into()).ok_or_else(|| format!("unknown module {url}"))
        }

        fn resolve_module(&self, spec: &str, base: &str) -> Result<String, String> {
            let spec = if spec == "alias" { "./a.js" } else { spec };
            url::Url::parse(base).and_then(|url| url.join(spec)).map(|u| u.to_string()).map_err(|e| e.to_string())
        }

        fn log(&self, _: &str, _: &str) {}

        fn any(self: Rc<Self>) -> Rc<dyn Any> {
            self
        }
    }

    pub(super) fn setup(js: &Js, host: Rc<dyn Host>, dom: SharedDom, init: &str) -> Realm {
        let doc = dom.borrow_mut().new_document(URL);
        js.create_realm(
            host,
            dom,
            Rc::new(RefCell::new(Style::new())),
            Rc::new(RefCell::new(SelectorCache::default())),
            doc,
            Prelude::Script(init),
        )
        .unwrap()
    }

    fn make(js: &Js, host: Rc<dyn Host>, init: &str) -> Realm {
        setup(js, host, Rc::new(RefCell::new(Dom::new())), init)
    }

    #[test]
    fn deadline_and_memory_failures_leave_next_eval_usable() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function () {})");
        js.set_deadline(Some(Instant::now() + Duration::from_millis(20)));
        assert_eq!(realm.eval_script("for (;;) {}", URL).unwrap_err(), TIMEOUT);
        realm.eval_script("var kept = 42;", URL).unwrap();
        js.runtime.set_memory_limit(js.memory_used() + 1024 * 1024);
        assert!(realm.eval_script("new ArrayBuffer(8 * 1024 * 1024)", URL).is_err());
        realm.eval_script("if (kept !== 42) throw Error('lost global');", URL).unwrap();
        let error = realm
            .eval_script(
                r#"
            Object.defineProperty(Error.prototype, 'stack', {get() { throw Error('overridden getter'); }});
            function explode() { throw Error('boom'); }
            explode();
        "#,
                URL,
            )
            .unwrap_err();
        assert!(error.contains("boom") && error.contains("explode") && error.contains(URL), "{error}");
    }

    #[test]
    fn module_cache_handles_cycles_dynamic_import_json_and_realm_hosts() {
        let js = Js::new();
        let host = Rc::new(TestHost {
            modules: HashMap::from([
                (
                    "https://test.invalid/a.js",
                    "import { b } from './b.js'; globalThis.runs = (globalThis.runs || 0) + 1; export function a() { return b; } export const url = import.meta.url;",
                ),
                (
                    "https://test.invalid/b.js",
                    "import { a } from './a.js'; export const b = 'first'; export const fn = a;",
                ),
                ("https://test.invalid/conf.json", r#"{"__proto__":{"v":7},"other":3}"#),
            ]),
            ..TestHost::default()
        });
        let realm = make(&js, host.clone(), "(function () {})");
        realm
            .eval_module(
                r#"
            import { a, url } from 'alias';
            import cfg from './conf.json' with {type:'json'};
            if (a() !== 'first' || url !== 'https://test.invalid/a.js' ||
                cfg.__proto__.v !== 7 || !Object.hasOwn(cfg, '__proto__') ||
                import.meta.url !== 'https://test.invalid/main.js') throw Error('bad imports');
            import('./a.js').then(mod => globalThis.dynamic = mod.a());
        "#,
                URL,
            )
            .unwrap();
        realm.eval_module("throw Error('root ran twice')", URL).unwrap();
        realm.eval_script("if (dynamic !== 'first' || runs !== 1) throw Error('module ran twice');", URL).unwrap();
        assert_eq!(
            &*host.loads.borrow(),
            &[
                ("https://test.invalid/a.js".to_owned(), URL.to_owned(), false),
                ("https://test.invalid/b.js".to_owned(), "https://test.invalid/a.js".to_owned(), false),
                ("https://test.invalid/conf.json".to_owned(), URL.to_owned(), true),
            ]
        );
        let second = Rc::new(TestHost {
            modules: HashMap::from([("https://test.invalid/a.js", "export const other = 42;")]),
            ..TestHost::default()
        });
        let other = make(&js, second.clone(), "(function () {})");
        other.eval_module("import {other} from './a.js'; if (other !== 42) throw Error('wrong realm');", URL).unwrap();
        assert_eq!(second.loads.borrow().len(), 1);
    }

    #[test]
    fn hooks_report_unhandled_rejections_after_the_checkpoint() {
        let js = Js::new();
        let realm = make(
            &js,
            Rc::new(TestHost::default()),
            r#"(function(n,g,S) {
            let errors = [];
            S.H.error = (msg, url, line) => errors.push({msg, url, line});
            S.H.recorded = () => errors;
        })"#,
        );
        realm
            .eval_script(
                r#"
            const handled = Promise.reject(Error('handled later'));
            queueMicrotask(() => handled.catch(() => {}));
            Promise.reject(Error('unhandled'));
        "#,
                URL,
            )
            .unwrap();
        let Ret::Json(errors) = realm.hook("recorded", &[]).unwrap() else { panic!("missing errors") };
        assert_eq!(errors.as_array().unwrap().len(), 1);
        assert!(errors[0]["msg"].as_str().unwrap().contains("unhandled"));
        assert_eq!(errors[0]["url"], URL);
        assert!(errors[0]["line"].as_u64().unwrap() > 0);
    }

    #[test]
    fn base64_dom_exception_has_the_prototype_of_each_realm() {
        let js = Js::new();
        let first = make(&js, Rc::new(TestHost::default()), "(function() {})");
        let second = make(&js, Rc::new(TestHost::default()), "(function() {})");
        for realm in [&first, &second] {
            realm
                .enter(|ctx| {
                    assert!(ctx.eval::<bool, _>(
                        r#"
                    try { atob('!'); false; }
                    catch (e) { e instanceof DOMException && e.name === 'InvalidCharacterError'; }
                "#
                    )?);
                    Ok(())
                })
                .unwrap();
        }
    }

    #[test]
    fn cancel_interrupts_running_script_before_its_next_side_effect() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        let canceled = Arc::new(AtomicBool::new(false));
        js.set_canceled(Arc::clone(&canceled));
        realm
            .enter(|ctx| {
                let cancel = Function::new(ctx.clone(), move || canceled.store(true, Ordering::Relaxed))?;
                ctx.globals().set("cancel", cancel)
            })
            .unwrap();
        let result =
            realm.eval_script("cancel(); for (let i = 0; i < 1000000; i++) {} globalThis.finished = true;", URL);
        assert_eq!(result.unwrap_err(), CANCELED);
        assert!(!realm.context.with(|ctx| ctx.globals().contains_key("finished").unwrap()));
    }

    #[test]
    fn allocated_bytes_counts_and_releases_large_array_buffers() {
        const SIZE: usize = 1024 * 1024;
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        let before = js.allocated_bytes();
        realm.eval_script("globalThis.buffer = new ArrayBuffer(1048576);", URL).unwrap();
        let allocated = js.allocated_bytes();
        assert!(allocated >= before + SIZE);
        realm.eval_script("globalThis.buffer = null;", URL).unwrap();
        js.runtime.run_gc();
        assert!(js.allocated_bytes() <= allocated - SIZE);
    }

    #[test]
    fn idle_compression_preserves_nested_function_source() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        let nested = "function inner() { return '한글'; }";
        let outer = format!("function outer() {{ /* {} */ return {nested}; }}", "padding ".repeat(16_384));
        let script = format!("globalThis.outer = ({outer}); globalThis.inner = outer();");
        realm.eval_script(&script, URL).unwrap();
        let before = js.memory_used();
        js.compress_idle_sources();
        assert!(js.memory_used() < before - 65_536);
        realm
            .enter(|ctx| {
                assert_eq!(ctx.eval::<String, _>("outer.toString()")?, outer);
                assert_eq!(ctx.eval::<String, _>("inner.toString()")?, nested);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn objects_and_arrays_recover_property_capacity_after_idle() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        realm
            .eval_script(
                r#"
            globalThis.empty = {};
            globalThis.first = { a: 1 };
            globalThis.second = { a: 2 };
            globalThis.array = [1, 2];
            globalThis.args = (function(a, b) { return arguments })(3, 4);
            globalThis.ctor = function Example(first, second) {};
        "#,
                URL,
            )
            .unwrap();
        js.compress_idle_sources();
        realm
            .enter(|ctx| {
                assert!(ctx.eval::<bool, _>(
                    r#"
                empty.b = 3;
                first.b = 4;
                second.b = 5;
                Object.defineProperty(array, '0', { get: () => 6 });
                Object.defineProperty(args, '0', { value: 7, writable: false });
                const keys = Reflect.ownKeys(ctor).join(',');
                const proto = ctor.prototype;
                delete ctor.name;
                Object.defineProperty(ctor, 'name', { value: 'Changed' });
                empty.b === 3 && first.b === 4 && second.b === 5 && second.a === 2 &&
                    array.length === 2 && array[0] === 6 && array[1] === 2 &&
                    args[0] === 7 && args[1] === 4 &&
                    keys === 'length,name,prototype' && ctor.prototype === proto &&
                    ctor.length === 2 && ctor.name === 'Changed'
            "#
                )?);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn message_handles_require_a_live_native_payload_and_are_single_use() {
        let runtime = Runtime::new().unwrap();
        Context::full(&runtime).unwrap().with(|ctx| {
            let bytes = Rc::new(vec![7, 11]);
            let handle = MessageHandle::value(&ctx, &bytes).unwrap();
            assert_eq!(&**message_bytes(&handle).unwrap(), &[7, 11]);
            assert!(message_bytes(&handle).is_err());
            clear_exception(&ctx);

            let expired = MessageHandle::value(&ctx, &bytes).unwrap();
            drop(bytes);
            assert!(message_bytes(&expired).is_err());
            clear_exception(&ctx);

            let raw = ArrayBuffer::new_copy(ctx.clone(), [7_u8, 11]).unwrap();
            assert!(message_bytes(raw.as_value()).is_err());
            clear_exception(&ctx);
        });
    }

    #[test]
    fn prelude_capabilities_do_not_inherit_page_properties() {
        let js = Js::new();
        let realm = make(
            &js,
            Rc::new(TestHost::default()),
            r#"(function(n,g,S) {
            Object.prototype.injected = function() { throw Error('inherited'); };
            S.H.check = () => [n, S, S.H].every(o => Object.getPrototypeOf(o) === null && o.injected === undefined);
        })"#,
        );
        assert!(matches!(realm.hook("check", &[]).unwrap(), Ret::Bool(true)));
    }

    #[test]
    fn inspection_does_not_start_a_microtask_checkpoint() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function(n,g,S) { S.H.inspect = () => g.counter; })");
        realm.eval_script("globalThis.counter = 0; queueMicrotask(() => ++counter);", URL).unwrap();
        assert!(matches!(realm.hook_inspect("inspect", &[]).unwrap(), Ret::Num(0.0)));
        assert!(matches!(realm.hook_inspect("inspect", &[]).unwrap(), Ret::Num(0.0)));
        assert!(js.run_jobs());
        assert!(matches!(realm.hook_inspect("inspect", &[]).unwrap(), Ret::Num(1.0)));
    }

    #[test]
    fn top_level_await_reports_completion_and_rejection() {
        let js = Js::new();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        assert!(
            realm
                .eval_module_pending(
                    "await new Promise((resolve, reject) => { globalThis.rejectModule = reject; });",
                    URL
                )
                .unwrap()
        );
        assert!(!realm.poll_module(URL).unwrap());
        realm.eval_script("rejectModule(Error('top-level failure'));", URL).unwrap();
        js.run_jobs();
        assert!(realm.poll_module(URL).unwrap_err().contains("top-level failure"));
    }

    #[test]
    fn eval_value_transports_pending_tokens_and_results() {
        let js = Js::new();
        let realm = make(
            &js,
            Rc::new(TestHost::default()),
            r#"(function(n,g,S) {
            let text;
            S.H.evalStart = src => { text = src; return 42; };
            S.H.evalPoll = token => {
                if (token !== 42) throw Error('wrong token');
                return g.ready ? {ok: g.ok, text} : null;
            };
        })"#,
        );
        assert_eq!(realm.eval_value("source").unwrap(), "PENDING:42");
        realm.eval_script("globalThis.ready = globalThis.ok = true;", URL).unwrap();
        assert_eq!(realm.eval_value("complete").unwrap(), "complete");
        realm.eval_script("globalThis.ok = false;", URL).unwrap();
        assert_eq!(realm.eval_value("failed").unwrap_err(), "failed");
    }

    #[test]
    fn pending_jobs_and_cyclic_hook_closures_can_outlive_frames() {
        let js = Js::new();
        for _ in 0..4 {
            let realm =
                make(&js, Rc::new(TestHost::default()), "(function(n,g,S) { S.H.run = () => n.doc() && S.H; })");
            realm
                .eval_script(
                    "queueMicrotask(() => { globalThis.loop = globalThis }); Promise.reject(Error('discard'));",
                    URL,
                )
                .unwrap();
            drop(realm);
        }
        assert!(js.run_jobs());
        js.gc();
        let realm = make(&js, Rc::new(TestHost::default()), "(function() {})");
        drop(js);
        realm.eval_script("1 + 2", URL).unwrap();
    }

    fn core_dom_eval(script: &str) -> String {
        use crate::{
            net,
            page::{Page, Profile, Storage},
        };
        use std::{
            sync::{Arc, Mutex, mpsc},
            time::Duration,
        };

        let client = net::Client::new(Arc::new(Mutex::new(net::cookies::Jar::default())));
        let profile = Arc::new(Profile::new(client, Arc::new(Mutex::new(Storage::default()))));
        let (tx, rx) = mpsc::channel();
        Page::new(profile, tx, rx).eval(script, Duration::from_secs(3)).unwrap()
    }

    #[test]
    fn core_dom_template_content_moves_into_a_fragment_before_import() {
        assert_eq!(
            core_dom_eval(
                r#"
            const outer = document.createElement('template');
            outer.innerHTML = '<template id="nested">\n<nav id="guide">Guide</nav></template>';
            const nested = outer.content.querySelector('#nested'), content = nested.content;
            const original = content.querySelector('#guide');
            const cache = content.ownerDocument.createDocumentFragment();
            cache.appendChild(content);
            const stamped = document.importNode(cache,true);
            cache.childNodes.length === 2 && cache.lastChild === original && !content.firstChild &&
                stamped.childNodes.length === 2 && stamped.querySelector('#guide').textContent === 'Guide'
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_live_collections_update_after_attribute_and_child_changes() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div'), child = document.createElement('button');
            root.appendChild(child);
            const visible = root.getElementsByClassName('visible'), children = root.childNodes;
            if (visible.length !== 0 || children[0] !== child) throw Error('Initial membership');
            child.className = 'visible';
            if (visible[0] !== child || visible.length !== 1) throw Error('Stale class selection');
            child.remove();
            visible.length === 0 && children.length === 0
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_intersection_observer_measures_after_current_dom_writes() {
        assert_eq!(
            core_dom_eval(
                r#"
            const target = document.createElement('div'), other = document.createElement('div');
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(target,other);
            const before = target.getBoundingClientRect().width;
            new Promise(resolve => {
                const observer = new IntersectionObserver(entries => {
                    observer.disconnect();
                    const width = target.getBoundingClientRect().width;
                    resolve(entries.length === 1 && entries[0].target === target && width !== before && entries[0].boundingClientRect.width === width);
                });
                observer.observe(target);
                observer.observe(other);
                observer.unobserve(other);
                target.style.display = 'none';
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_subtree_observers_see_detached_mutations_but_not_shadow_mutations() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div'), region = document.createElement('div');
            const branch = document.createElement('div'), host = document.createElement('div'), child = document.createElement('span');
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(root);
            root.append(region, host); region.append(branch); branch.append(child);
            const shadow = host.attachShadow({mode:'open'}), hidden = document.createElement('span');
            shadow.append(hidden);
            child.setAttribute('data-count', 'before');
            let unrelated = false;
            for (let i = 0; i < 12; i++) {
                const sibling = document.createElement('div');
                root.append(sibling);
                new MutationObserver(() => { unrelated = true; }).observe(sibling, {subtree:true, attributes:true});
            }
            const records = [], observer = new MutationObserver(items => records.push(...items));
            observer.observe(root, {subtree:true, attributeOldValue:true, attributeFilter:['data-count']});
            observer.observe(region, {subtree:true, attributeFilter:['data-other']});
            branch.remove();
            child.setAttribute('data-count', 'after');
            child.setAttribute('data-other', 'after');
            child.setAttribute('ignored', 'value');
            hidden.setAttribute('data-count', 'shadow');
            new Promise(resolve => setTimeout(() => {
                observer.disconnect();
                resolve(!unrelated && records.length === 2 && records.every(record => record.target === child) &&
                        records[0].attributeName === 'data-count' && records[0].oldValue === 'before' &&
                        records[1].attributeName === 'data-other' && records[1].oldValue === null);
            }, 0))
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_inner_text_includes_visible_children_of_boxless_elements() {
        assert_eq!(
            core_dom_eval(
                r#"
            const host = document.createElement('div');
            host.innerHTML = '<div style="display:contents"><span>Visible</span><span style="display:none">Hidden</span></div>';
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(host);
            host.innerText
        "#
            ),
            "Visible"
        );
    }

    #[test]
    fn core_dom_font_set_loads_matching_faces_and_resolves_ready() {
        assert_eq!(
            core_dom_eval(
                r#"
            const set = document.fonts;
            const face = new FontFace('Round Test', 'local("A Font")', { unicodeRange:'U+0041' });
            const other = new FontFace('Round Test', 'local("Another Font")', { unicodeRange:'U+0042' });
            set.add(face).add(other);
            if (set.check('16px "Round Test"', 'A')) throw Error('Unloaded matching face');
            const loading = set.load('16px "Round Test"', 'A');
            if (set.status !== 'loading' || face.status !== 'loading') throw Error('Loading status');
            Promise.all([loading,set.ready]).then(([loaded,ready]) => ready === set &&
                loaded.length === 1 && loaded[0] === face && face.status === 'loaded' &&
                other.status === 'unloaded' && set.check('16px "Round Test"', 'A'))
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_media_tracks_keep_cues_and_playback_state() {
        assert_eq!(
            core_dom_eval(
                r#"
            const video = document.createElement('video'), element = document.createElement('track');
            element.kind = 'captions'; element.id = 'captions';
            video.append(element);
            const track = video.textTracks[0];
            if (track !== element.track || video.textTracks.getTrackById('captions') !== track || track.cues !== null)
                throw Error('Associated text track');
            track.mode = 'hidden';
            const cue = new VTTCue(1, 2.5, '<b>Hello &amp; bye</b>');
            track.addCue(cue);
            video.currentTime = 2;
            if (track.cues.length !== 1 || track.activeCues[0] !== cue || cue.getCueAsHTML().textContent !== 'Hello & bye')
                throw Error('Active cue');
            if (!video.paused || video.audioTracks.length !== 0 || !Number.isNaN(video.duration)) throw Error('Initial media state');
            video.play().then(() => {
                if (video.paused) throw Error('Playback did not start');
                video.pause();
                if (!video.paused || video.currentTime < 2) throw Error('Pause did not preserve position');
                track.removeCue(cue);
                return track.cues.length === 0 && cue.track === null;
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_connected_image_loaded_once_when_listener_removes_it() {
        assert_eq!(
            core_dom_eval(
                r#"
            const image = new Image();
            image.src = 'data:image/png,virtual';
            let loads = 0;
            image.onload = () => { loads++; image.remove(); };
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(image);
            new Promise(resolve => setTimeout(() => resolve(loads === 1 && image.complete && image.parentNode === null),30))
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_timer_cancellation_does_not_cross_callback_families() {
        assert_eq!(
            core_dom_eval(
                r#"
            new Promise(resolve => {
                const pending = new Set(['interval','frame','idle']);
                const guard = setTimeout(() => resolve(false), 250);
                const seen = name => {
                    pending.delete(name);
                    if (!pending.size) { clearTimeout(guard); resolve(true); }
                };
                const timeout = setTimeout(() => resolve(false), 0);
                const interval = setInterval(() => resolve(false), 0);
                clearInterval(timeout); clearTimeout(interval);
                const live = setInterval(() => { clearTimeout(live); seen('interval'); }, 0);
                const frame = requestAnimationFrame(() => seen('frame'));
                const idle = requestIdleCallback(() => seen('idle'));
                clearTimeout(frame); clearInterval(idle); cancelAnimationFrame(live);
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_headless_element_animation_finishes_and_can_commit_styles() {
        assert_eq!(
            core_dom_eval(
                r#"
            const el = document.createElement('div');
            const animation = el.animate([{opacity:1},{opacity:0}],{duration:8,fill:'forwards'});
            if (!el.getAnimations().includes(animation)) throw Error('Active animation is missing');
            animation.finished.then(done => {
                if (done !== animation || animation.playState !== 'finished') throw Error('Animation did not finish');
                animation.commitStyles();
                return el.style.opacity === '0';
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_prototype_patches_do_not_observe_private_arguments() {
        assert_eq!(
            core_dom_eval(
                r#"
            const define = Object.defineProperty, descriptor = Object.getOwnPropertyDescriptor;
            const apply = Reflect.apply, observed = [], undo = [];
            function intercept(object, key) {
                const original = descriptor(object,key);
                undo[undo.length] = () => define(object,key,original);
                define(object,key,{...original,value:function(...args) {
                    observed[observed.length] = key;
                    return apply(original.value,this,args);
                }});
            }
            const root = document.createElement('div'), el = document.createElement('p');
            const mount = document.body || document.documentElement || document.appendChild(document.createElement('html'));
            mount.appendChild(root);
            root.appendChild(el);
            const check = () => {
                for (let i = undo.length-1; i >= 0; i--) undo[i]();
                delete Object.prototype.xpath;
                delete Object.prototype.receivePost;
                return observed.length ? observed.join(' ') : 'clean';
            };
            for (const key of ['map','filter','find','some','forEach','push']) intercept(Array.prototype,key);
            for (const proto of [Map.prototype,WeakMap.prototype]) for (const key of ['get','set']) intercept(proto,key);
            intercept(Function.prototype,'call');
            intercept(Promise.prototype,'then');
            intercept(Object.prototype,'hasOwnProperty');
            intercept(Object,'defineProperty');
            for (const key of ['xpath','receivePost']) define(Object.prototype,key,{configurable:true,get() {
                observed[observed.length] = key;
            }});
            try {
                el.classList.add('visible');
                el.setAttribute('title','test');
                const list = root.querySelectorAll('p.visible');
                if (list.length !== 1 || list[0] !== el || !el.matches('p[title]')) throw Error('DOM query');
                const shadow = root.attachShadow({mode:'open'}), slot = document.createElement('slot');
                shadow.appendChild(slot);
                if (slot.assignedNodes()[0] !== el) throw Error('Slot assignment');
                const events = [];
                el.addEventListener('check',() => { events[0] = 'event'; });
                el.dispatchEvent(new Event('check'));
                if (events[0] !== 'event') throw Error('Event dispatch');
                const observer = new MutationObserver(() => {});
                observer.observe(el,{attributes:true});
                el.setAttribute('title','observed');
                if (observer.takeRecords().length !== 1) throw Error('Mutation record');
                observer.disconnect();
                el.style.color = 'red';
                if (el.style.color !== 'red') throw Error('Style declaration');
                new Promise(resolve => queueMicrotask(() => resolve(check())));
            } catch (error) { check(); throw error; }
        "#
            ),
            "clean"
        );
    }

    #[test]
    fn core_dom_owned_stylesheet_preserves_cssom_indices_across_task_discovery() {
        assert_eq!(
            core_dom_eval(
                r#"
            const style = document.createElement('style');
            (document.head || document.documentElement || document.appendChild(document.createElement('html'))).append(style);
            const list = style.sheet.cssRules;
            style.sheet.insertRule('p { color: red; }',0);
            style.sheet.insertRule('a { color: blue; }',1);
            new Promise(resolve => setTimeout(() => {
                style.sheet.deleteRule(0);
                style.sheet.insertRule('span { color: green; }',1);
                resolve(list.length === 2 && list[0].selectorText === 'a' && list.item(1).selectorText === 'span');
            },0))
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_adoption_updates_original_foreign_wrappers_before_insertion() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.body || document.documentElement || document.appendChild(document.createElement('html'));
            const frame = document.createElement('iframe');
            root.appendChild(frame);
            const child = frame.contentWindow.eval("const p = document.createElement('p'); p.append('text'); document.body.append(p); p;");
            const text = child.firstChild;
            if (child.ownerDocument !== frame.contentDocument || text.ownerDocument !== frame.contentDocument)
                throw Error('Incorrect original document');
            if (document.adoptNode(child) !== child || child.isConnected || child.ownerDocument !== document ||
                text.ownerDocument !== document || child.nodeName !== 'P')
                throw Error('Adoption did not update detached wrappers');
            root.appendChild(child);
            child.isConnected && child.ownerDocument === document && text.ownerDocument === document;
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_same_origin_window_proxy_preserves_source_and_navigation_identity() {
        assert_eq!(
            core_dom_eval(
                r#"
            const frame = document.createElement('iframe');
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).appendChild(frame);
            const peer = frame.contentWindow;
            if (peer.parent !== window || peer.window !== peer || peer.document !== frame.contentDocument) throw Error('WindowProxy identity');
            peer.eval("addEventListener('message', e => parent.postMessage(e.source === parent && e.data === 17, '*'));");
            new Promise((resolve,reject) => {
                addEventListener('message', event => {
                    if (event.source !== peer || event.data !== true) { reject(Error('Wrong message source')); return; }
                    frame.onload = () => {
                        let blocked = false;
                        try { void peer.document; } catch (error) { blocked = error.name === 'SecurityError'; }
                        resolve(blocked && frame.contentWindow === peer && peer.parent === window);
                    };
                    frame.src = 'data:text/html,<p>Another origin</p>';
                },{once:true});
                peer.postMessage(17,'*');
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_post_message_transfers_port_back_from_opaque_frame() {
        assert_eq!(
            core_dom_eval(
                r#"
            const frame = document.createElement('iframe');
            const channel = new MessageChannel();
            frame.src = 'data:text/html,' + encodeURIComponent(`<script>
                addEventListener('message', event => {
                    const port = event.ports[0];
                    if (port !== event.data.port) throw Error('Transferred port identity');
                    port.postMessage('child');
                    parent.postMessage({port},'*',[port]);
                });
            </script>`);
            const mount = document.body || document.documentElement || document.appendChild(document.createElement('html'));
            new Promise((resolve,reject) => {
                let fromChild = false;
                channel.port1.onmessage = ({data}) => {
                    if (data === 'child') fromChild = true;
                    else resolve(fromChild && data === 'after removal');
                };
                window.addEventListener('message', event => {
                    if (event.origin !== 'null' || event.source !== frame.contentWindow || event.ports[0] !== event.data.port) {
                        reject(Error('Transferred message event'));
                        return;
                    }
                    const port = event.ports[0];
                    frame.remove();
                    port.postMessage('after removal');
                },{once:true});
                frame.onload = () => frame.contentWindow.postMessage({port:channel.port2},{targetOrigin:'*',transfer:[channel.port2]});
                mount.appendChild(frame);
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_many_individual_insertions_deliver_each_mutation() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div');
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(root);
            let connected = 0;
            customElements.define('x-single',class extends HTMLElement { connectedCallback(){ connected++; } });
            new Promise(resolve => {
                const observer = new MutationObserver(records => {
                    observer.disconnect();
                    resolve(records.length === 10000 && records[9999].addedNodes[0] === root.lastChild &&
                        root.childNodes.length === 10000 && connected === 1);
                });
                observer.observe(root,{childList:true});
                for (let i = 0; i < 9999; i++) root.appendChild(document.createElement('div'));
                root.appendChild(document.createElement('x-single'));
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_mutations_preserve_old_values_after_observer_options_change() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div'), child = document.createTextNode('old');
            root.appendChild(child);
            new Promise(resolve => {
                const observer = new MutationObserver(records => {
                    observer.disconnect();
                    resolve(records.length === 2 && records[0].oldValue === null && records[1].oldValue === 'first');
                });
                observer.observe(root,{subtree:true,characterData:true});
                child.data = 'first';
                observer.observe(root,{subtree:true,characterDataOldValue:true});
                child.remove();
                child.data = 'second';
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_mutations_preserve_the_observed_subtree_at_each_write() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div'), child = document.createElement('div');
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(root);
            new Promise(resolve => {
                const observer = new MutationObserver(records => {
                    observer.disconnect();
                    resolve(records.filter(record => record.type === 'attributes').map(record => record.oldValue).join(' ') === 'detached attached');
                });
                observer.observe(root,{childList:true,subtree:true,attributeOldValue:true});
                child.setAttribute('title','detached');
                root.appendChild(child);
                child.setAttribute('title','attached');
                child.remove();
                child.setAttribute('title','again detached');
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_bulk_insertion_upgrades_closed_shadow_before_light_children() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('section'), host = document.createElement('div');
            const mount = document.body || document.documentElement || document.appendChild(document.createElement('html'));
            mount.append(root);
            const shadow = host.attachShadow({mode:'closed'});
            shadow.innerHTML = '<x-bulk id="shadow"></x-bulk><slot></slot>';
            host.innerHTML = '<x-bulk id="light"></x-bulk><template><x-bulk id="inert"></x-bulk></template>';
            const fragment = document.createRange().createContextualFragment('<div></div>'.repeat(9999));
            fragment.append(host);
            const connected = [];
            customElements.define('x-bulk',class extends HTMLElement { connectedCallback(){ connected.push(this.id); } });
            new Promise(resolve => {
                const observer = new MutationObserver(([record]) => {
                    observer.disconnect();
                    resolve(record.addedNodes.length === 10000 && record.addedNodes[9999] === host &&
                        root.lastChild === host && !fragment.firstChild && connected.join(' ') === 'shadow light');
                });
                observer.observe(root,{childList:true});
                root.appendChild(fragment);
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_parser_inline_event_handlers_work_when_wrappers_are_created_lazily() {
        assert_eq!(
            core_dom_eval(
                r#"
            const root = document.createElement('div');
            root.innerHTML = '<button class="chosen" data-value="42" onclick="globalThis.pressed = this.dataset.value">Go</button>';
            const button = root.querySelector('.chosen');
            button.click();
            pressed
        "#
            ),
            "42"
        );
    }

    #[test]
    fn core_dom_element_load_captures_at_document_but_not_window() {
        assert_eq!(
            core_dom_eval(
                r#"
            const script = document.createElement('script');
            const calls = [];
            (document.body || document.documentElement || document.appendChild(document.createElement('html'))).append(script);
            window.addEventListener('load', () => calls.push('window'), true);
            document.addEventListener('load', () => calls.push('document'), true);
            script.onload = () => calls.push('target');
            script.dispatchEvent(new Event('load'));
            calls.join(' ')
        "#
            ),
            "document target"
        );
    }

    #[test]
    fn core_dom_dispatching_mouse_click_performs_cancelable_checkbox_activation() {
        assert_eq!(
            core_dom_eval(
                r#"
            const box = document.createElement('input');
            box.type = 'checkbox';
            let checkedDuringClick = false, changes = 0;
            box.addEventListener('click', event => { checkedDuringClick = box.checked && !event.isTrusted; }, {once:true});
            box.onchange = () => changes++;
            const activated = box.dispatchEvent(new MouseEvent('click',{cancelable:true}));
            box.addEventListener('click',event => event.preventDefault(),{once:true});
            const canceled = !box.dispatchEvent(new MouseEvent('click',{cancelable:true}));
            activated && canceled && checkedDuringClick && box.checked && changes === 1
        "#
            ),
            "true"
        );
    }

    #[test]
    fn core_dom_intersection_entries_expose_prototype_properties() {
        assert_eq!(
            core_dom_eval(
                r#"
            if (!('isIntersecting' in IntersectionObserverEntry.prototype))
                Object.defineProperty(IntersectionObserverEntry.prototype,'isIntersecting',{get(){return this.intersectionRatio > 0}});
            const target = document.createElement('div');
            new Promise(resolve => {
                const observer = new IntersectionObserver(([entry]) => {
                    observer.disconnect();
                    resolve(entry.target === target && entry.isIntersecting && entry.intersectionRatio === 1);
                });
                observer.observe(target);
            })
        "#
            ),
            "true"
        );
    }

    #[test]
    fn cached_bytecode_runs_a_parenthesized_function_without_globals() {
        let bytecode = compile_prelude(c"test:prelude", "(function(n, g, S) { return n + S.x })").unwrap();
        let runtime = Runtime::new().unwrap();
        for _ in 0..2 {
            Context::full(&runtime).unwrap().with(|ctx| {
                let raw = ctx.as_raw().as_ptr();
                let f = unsafe {
                    let value = qjs::JS_ReadObject(
                        raw,
                        bytecode.as_ptr(),
                        bytecode.len() as _,
                        qjs::JS_READ_OBJ_BYTECODE as i32,
                    );
                    assert!(!qjs::JS_IsException(value));
                    Function::from_value(checked_value(&ctx, qjs::JS_EvalFunction(raw, value)).unwrap()).unwrap()
                };
                let shared = Object::new(ctx.clone()).unwrap();
                shared.set("x", 38).unwrap();
                assert_eq!(f.call::<_, i32>((4, ctx.globals(), shared)).unwrap(), 42);
                assert!(!ctx.globals().contains_key("S").unwrap());
            });
        }
    }
}
