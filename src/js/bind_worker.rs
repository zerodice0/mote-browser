use super::{Bytecode, Host, bind_host::serialize_message, compile_prelude, eval_script_in};
use crate::page::{FrameHost, worker};
use rquickjs::{Array, Ctx, Exception, Function, Object, Value, function::Opt, object::Property};
use std::{rc::Rc, sync::LazyLock};

fn frame_host(ctx: &Ctx<'_>, host: Rc<dyn Host>) -> rquickjs::Result<Rc<FrameHost>> {
    host.any().downcast().map_err(|_| Exception::throw_internal(ctx, "Expected worker frame host"))
}

fn fault(ctx: &Ctx<'_>, error: worker::Fault) -> rquickjs::Error {
    match error.name {
        "TypeError" => Exception::throw_type(ctx, &error.text),
        "SyntaxError" => Exception::throw_syntax(ctx, &error.text),
        name => Exception::throw_dom(ctx, name, &error.text),
    }
}

pub(super) fn install_window<'js>(ctx: &Ctx<'js>, n: &Object<'js>, host: Rc<dyn Host>) -> rquickjs::Result<()> {
    let host = frame_host(ctx, host)?;
    let creator = host.clone();
    n.prop(
        "workerNew",
        Property::from(Function::new(ctx.clone(), move |ctx: Ctx<'js>, url: String, options: Object<'js>| {
            let name = options.get::<_, Option<String>>("name")?.unwrap_or_default();
            let kind = options.get::<_, Option<String>>("type")?;
            let credentials = options.get::<_, Option<String>>("credentials")?;
            worker::spawn(
                &creator,
                &url,
                name,
                kind.as_deref().unwrap_or("classic"),
                credentials.as_deref().unwrap_or("same-origin"),
            )
            .map(f64::from)
            .map_err(|error| fault(&ctx, error))
        })?),
    )?;
    let sender = host.clone();
    n.prop(
        "workerPost",
        Property::from(Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, id: u32, value: Value<'js>, Opt(ports): Opt<Vec<u32>>| {
                worker::post(&sender, id, serialize_message(&ctx, &value)?, ports.unwrap_or_default())
                    .map_err(|error| fault(&ctx, error))
            },
        )?),
    )?;
    n.prop("workerEnd", Property::from(Function::new(ctx.clone(), move |id: u32| worker::end(&host, id))?))?;
    Ok(())
}

pub(super) fn install_scope<'js>(
    ctx: &Ctx<'js>,
    n: &Object<'js>,
    host: Rc<dyn Host>,
    kind: &str,
) -> rquickjs::Result<()> {
    let host = frame_host(ctx, host)?;
    let sender = host.clone();
    n.prop(
        "workerSend",
        Property::from(Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, value: Value<'js>, Opt(ports): Opt<Vec<u32>>| {
                worker::send(&sender, serialize_message(&ctx, &value)?, ports.unwrap_or_default())
                    .map_err(|error| fault(&ctx, error))
            },
        )?),
    )?;
    let closing = host.clone();
    n.prop("workerClose", Property::from(Function::new(ctx.clone(), move || worker::close(&closing))?))?;
    let reporting = host.clone();
    n.prop(
        "workerReport",
        Property::from(Function::new(ctx.clone(), move |message: String, filename: String, line: u32| {
            worker::report(&reporting, message, filename, line);
        })?),
    )?;
    let classic = kind == "classic";
    n.prop(
        "workerImport",
        Property::from(Function::new(ctx.clone(), move |ctx: Ctx<'js>, urls: Array<'js>| {
            if !classic {
                return Err(Exception::throw_type(&ctx, "importScripts is unavailable in module workers"));
            }
            for url in urls.iter::<String>() {
                let (url, source) = worker::import(&host, &url?).map_err(|error| fault(&ctx, error))?;
                eval_script_in(&ctx, &source, url.as_str())?;
            }
            Ok(())
        })?),
    )?;
    Ok(())
}

pub(super) static BOOTSTRAP: Bytecode = LazyLock::new(|| {
    compile_prelude(
        c"mote:worker",
        r#"
(function (n, g, S) {
  'use strict';
  const H = S.H;
  const uncurry = Function.prototype.bind.bind(Function.prototype.call);
  function safeCollection(Base) {
    const Safe = class extends Base {};
    const descriptors = Object.getOwnPropertyDescriptors(Base.prototype);
    delete descriptors.constructor;
    Object.defineProperties(Safe.prototype, descriptors);
    return Safe;
  }
  const {
    SafeMap, SafeWeakMap, arraySome, arrayFindIndex, arrayPush, reflectApply, objectDefineProperty,
    objectGetOwnPropertyDescriptor
  } = S.primordials = {
    __proto__: null,
    arrayMap:uncurry(Array.prototype.map), arrayFilter:uncurry(Array.prototype.filter),
    arraySome:uncurry(Array.prototype.some), arrayEvery:uncurry(Array.prototype.every),
    arrayFind:uncurry(Array.prototype.find), arrayFindIndex:uncurry(Array.prototype.findIndex),
    arrayForEach:uncurry(Array.prototype.forEach), arraySort:uncurry(Array.prototype.sort),
    arrayReduce:uncurry(Array.prototype.reduce), arrayPush:uncurry(Array.prototype.push),
    arrayFrom:Array.from.bind(Array), arrayIsArray:Array.isArray,
    objectCreate:Object.create, objectDefineProperty:Object.defineProperty, objectDefineProperties:Object.defineProperties,
    objectKeys:Object.keys, objectEntries:Object.entries, objectValues:Object.values, objectAssign:Object.assign,
    objectFreeze:Object.freeze, objectFromEntries:Object.fromEntries, objectGetOwnPropertyNames:Object.getOwnPropertyNames,
    objectGetOwnPropertyDescriptor:Object.getOwnPropertyDescriptor, objectGetPrototypeOf:Object.getPrototypeOf,
    objectSetPrototypeOf:Object.setPrototypeOf, objectHasOwn:Object.hasOwn,
    reflectApply:Reflect.apply, reflectGet:Reflect.get, reflectSet:Reflect.set, reflectHas:Reflect.has,
    reflectOwnKeys:Reflect.ownKeys, reflectDeleteProperty:Reflect.deleteProperty, functionCall:uncurry(Function.prototype.call),
    promiseThen:uncurry(Promise.prototype.then), promiseCatch:(p,fn) => S.primordials.promiseThen(p,undefined,fn),
    promiseResolve:Promise.resolve.bind(Promise), promiseReject:Promise.reject.bind(Promise), promiseAll:Promise.all.bind(Promise),
    NativeProxy:Proxy, NativePromise:Promise, NativeWeakRef:g.WeakRef, NativeFinalizationRegistry:g.FinalizationRegistry,
    SafeMap:safeCollection(Map), SafeWeakMap:safeCollection(WeakMap), SafeSet:safeCollection(Set), SafeWeakSet:safeCollection(WeakSet)
  };
  const events = new SafeWeakMap(), targets = new SafeWeakMap();
  const arraySlice = uncurry(Array.prototype.slice), arraySplice = uncurry(Array.prototype.splice);
  const arrayIncludes = uncurry(Array.prototype.includes), arrayIndexOf = uncurry(Array.prototype.indexOf);
  const props = (obj, values) => {
    for (const [key, value] of Object.entries(values)) {
      Object.defineProperty(obj, key, {value, writable:true, configurable:true});
    }
  };
  class DOMException extends Error {
    constructor(message = '', name = 'Error') {
      super(String(message));
      Object.defineProperty(this, 'name', {value:String(name), configurable:true});
    }
    get code() { return codes[this.name] || 0; }
  }
  const codes = Object.assign(Object.create(null), {IndexSizeError:1, InvalidCharacterError:5, NotFoundError:8,
    NotSupportedError:9, InvalidStateError:11, SyntaxError:12, SecurityError:18, NetworkError:19, AbortError:20,
    QuotaExceededError:22, TimeoutError:23, DataCloneError:25});
  Object.defineProperty(DOMException.prototype, Symbol.toStringTag, {value:'DOMException'});
  class Event {
    constructor(type, init = {}) {
      events.set(this, {type:String(type), bubbles:!!init.bubbles, cancelable:!!init.cancelable,
        composed:!!init.composed, stopped:false, immediate:false, dispatching:false, passive:false,
        canceled:false, target:null, current:null, trusted:false, when:n.now()});
    }
    get type() { return events.get(this).type; }
    get bubbles() { return events.get(this).bubbles; }
    get cancelable() { return events.get(this).cancelable; }
    get composed() { return events.get(this).composed; }
    get target() { return events.get(this).target; }
    get srcElement() { return this.target; }
    get currentTarget() { return events.get(this).current; }
    get eventPhase() { return this.currentTarget === null ? 0 : 2; }
    get defaultPrevented() { return events.get(this).canceled; }
    get isTrusted() { return events.get(this).trusted; }
    get timeStamp() { return events.get(this).when; }
    get cancelBubble() { return events.get(this).stopped; }
    set cancelBubble(value) { if (value) this.stopPropagation(); }
    get returnValue() { return !this.defaultPrevented; }
    set returnValue(value) { if (!value) this.preventDefault(); }
    stopPropagation() { events.get(this).stopped = true; }
    stopImmediatePropagation() { const e = events.get(this); e.immediate = e.stopped = true; }
    preventDefault() { const e = events.get(this); if (e.cancelable && !e.passive) e.canceled = true; }
    composedPath() { return this.currentTarget === null ? [] : [this.currentTarget]; }
  }
  Object.defineProperties(Event, {NONE:{value:0}, CAPTURING_PHASE:{value:1}, AT_TARGET:{value:2}, BUBBLING_PHASE:{value:3}});
  Object.defineProperties(Event.prototype, {NONE:{value:0}, CAPTURING_PHASE:{value:1}, AT_TARGET:{value:2}, BUBBLING_PHASE:{value:3}});
  class MessageEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      props(this, {data:init.data ?? null, origin:String(init.origin ?? ''), lastEventId:String(init.lastEventId ?? ''),
        source:init.source ?? null, ports:Object.freeze(Array.from(init.ports ?? []))});
    }
  }
  class ErrorEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      props(this, {message:String(init.message ?? ''), filename:String(init.filename ?? ''),
        lineno:Number(init.lineno) >>> 0, colno:Number(init.colno) >>> 0, error:init.error});
    }
  }
  function listeners(target, type, create) {
    let byType = targets.get(target);
    if (!byType && create) targets.set(target, byType = new SafeMap());
    let list = byType?.get(type);
    if (!list && create) byType.set(type, list = []);
    return list;
  }
  const capture = options => typeof options === 'boolean' ? options : !!options?.capture;
  class EventTarget {
    addEventListener(type, fn, options) {
      if (fn == null || typeof fn !== 'function' && typeof fn !== 'object') return;
      const signal = options?.signal;
      if (signal != null) {
        const aborted = S.abortState?.(signal);
        if (aborted === undefined) throw new TypeError('Expected AbortSignal');
        if (aborted) return;
      }
      type = String(type);
      const list = listeners(this, type, true), useCapture = capture(options);
      if (arraySome(list, item => item.fn === fn && item.capture === useCapture)) return;
      const item = {fn, capture:useCapture, once:!!options?.once, passive:!!options?.passive, detach:null};
      arrayPush(list, item);
      if (signal != null) item.detach = S.onAbort(signal, () => removeListener(list, arrayIndexOf(list, item)));
    }
    removeEventListener(type, fn, options) {
      const list = listeners(this, String(type), false);
      const useCapture = capture(options);
      if (!list) return;
      const i = arrayFindIndex(list, item => item.fn === fn && item.capture === useCapture);
      removeListener(list, i);
    }
    dispatchEvent(event) { return dispatch(this, event); }
  }
  function removeListener(list, index) {
    if (index < 0) return;
    list[index].detach?.();
    arraySplice(list, index, 1);
  }
  function makeEvent(type, init = {}, ctor = Event) {
    const event = new ctor(type, init);
    events.get(event).trusted = true;
    return event;
  }
  function dispatch(target, event) {
    const e = events.get(event);
    if (!e) throw new TypeError('Expected an Event');
    if (e.dispatching || !e.type) throw new DOMException('Event cannot be dispatched', 'InvalidStateError');
    e.dispatching = true; e.current = e.target = target;
    const list = listeners(target, e.type, false);
    try {
      if (list) {
        const snapshot = arraySlice(list);
        for (const mode of [true, false]) for (let i = 0; i < snapshot.length; i++) {
          const item = snapshot[i];
          if (e.immediate) break;
          if (item.capture !== mode || !arrayIncludes(list, item)) continue;
          if (item.once) removeListener(list, arrayIndexOf(list, item));
          e.passive = item.passive;
          try {
            if (typeof item.fn === 'function') reflectApply(item.fn, target, [event]);
            else if (typeof item.fn.handleEvent === 'function') reflectApply(item.fn.handleEvent, item.fn, [event]);
          } catch (error) { reportError(error); }
        }
      }
      return !e.canceled;
    } finally {
      e.dispatching = e.passive = e.stopped = e.immediate = false;
      e.current = null;
    }
  }
  function defHandler(proto, types) {
    for (const type of types) {
      const map = new SafeWeakMap();
      objectDefineProperty(proto, 'on' + type, {__proto__:null, configurable:true, enumerable:true,
        get() { return map.get(this)?.fn ?? null; },
        set(value) {
          let item = map.get(this);
          if (typeof value !== 'function') {
            if (item) this.removeEventListener(type, item.call);
            map.delete(this); return;
          }
          if (item) { item.fn = value; return; }
          item = {fn:value, call:event => {
            if (this === g && type === 'error') {
              if (reflectApply(item.fn, this, [event.message, event.filename, event.lineno, event.colno, event.error]) === true) event.preventDefault();
            } else if (reflectApply(item.fn, this, [event]) === false) event.preventDefault();
          }};
          map.set(this, item);
          this.addEventListener(type, item.call);
        }});
    }
  }
  let reporting = false;
  function raise(message, filename, line) {
    if (reporting) { n.log('error', message); return; }
    reporting = true;
    try {
      if (H.workerError?.(message, filename, line) !== false) n.workerReport(message, filename, line);
    } finally { reporting = false; }
  }
  const reportError = error => raise(String(error?.message ?? error), n.loc(), 0);
  H.error = raise;
  const timers = new SafeMap();
  let next = 0;
  function schedule(ms, fn, task) {
    const id = ++next;
    timers.set(id, fn);
    if (task) n.task(id); else n.timer(id, ms);
    return id;
  }
  const after = (ms, fn) => schedule(ms, fn, false);
  const macro = fn => schedule(0, fn, true);
  const cancel = id => { if (timers.delete(+id)) n.untimer(+id); };
  H.timer = id => {
    const fn = timers.get(id);
    if (!fn) return;
    timers.delete(id);
    try { fn(); } catch (error) { reportError(error); }
  };
  const files = new SafeMap();
  function loadLazy(file) {
    const getters = files.get(file);
    if (!getters) return;
    files.set(file, null);
    for (let i = 0; i < getters.length; i += 2) {
      if (objectGetOwnPropertyDescriptor(g, getters[i])?.get === getters[i + 1]) delete g[getters[i]];
    }
    n.lazy(file)(n, g, S);
  }
  function lazy(keys, file) {
    if (files.has(file) && files.get(file) === null) return;
    const getters = files.get(file) || [];
    files.set(file, getters);
    for (const key of typeof keys === 'string' ? keys.split(/\s+/) : keys) {
      const get = () => { loadLazy(file); return g[key]; };
      arrayPush(getters, key, get);
      objectDefineProperty(g, key, {__proto__:null, configurable:true, get,
        set(value) { objectDefineProperty(g, key, {__proto__:null, value, configurable:true, writable:true}); }});
    }
  }
  class WorkerGlobalScope extends EventTarget {}
  class DedicatedWorkerGlobalScope extends WorkerGlobalScope {}
  Object.setPrototypeOf(g, DedicatedWorkerGlobalScope.prototype);
  props(g, {EventTarget, Event, MessageEvent, ErrorEvent, DOMException, WorkerGlobalScope, DedicatedWorkerGlobalScope,
    addEventListener:EventTarget.prototype.addEventListener.bind(g), removeEventListener:EventTarget.prototype.removeEventListener.bind(g),
    dispatchEvent:EventTarget.prototype.dispatchEvent.bind(g)});
  Object.assign(S, {EventTarget, Event, MessageEvent, ErrorEvent, DOMException, makeEvent, dispatch, defHandler,
    reportError, lazy, loadLazy, after, cancel, macro});
})
"#,
    )
});
