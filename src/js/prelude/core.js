(function (n, g, S) {
  'use strict';
  const H = S.H;
  const uncurry = Function.prototype.bind.bind(Function.prototype.call);
  const nativeIsArray = Array.isArray;
  function safeCollection(Base) {
    const keyed = Base === Map || Base === WeakMap;
    const Safe = class extends Base {
      constructor(entries) {
        if (!nativeIsArray(entries)) { super(entries); return; }
        super();
        for (let i = 0; i < entries.length; i++) {
          const entry = entries[i];
          if (keyed) this.set(entry[0],entry[1]); else this.add(entry);
        }
      }
    };
    const descriptors = Object.getOwnPropertyDescriptors(Base.prototype);
    delete descriptors.constructor;
    Object.defineProperties(Safe.prototype, descriptors);
    return Safe;
  }
  const {
    arrayMap,arrayFilter,arraySome,arrayEvery,arrayFind,arrayFindIndex,arrayForEach,arraySort,arrayReduce,arrayPush,arrayFrom,arrayIsArray,
    objectCreate,objectDefineProperty,objectDefineProperties,objectKeys,objectEntries,objectValues,objectAssign,objectFreeze,objectFromEntries,
    objectGetOwnPropertyDescriptor,objectGetOwnPropertyNames,objectGetPrototypeOf,objectSetPrototypeOf,objectHasOwn,
    reflectApply,reflectGet,reflectSet,reflectHas,reflectOwnKeys,reflectDeleteProperty,functionCall,
    promiseThen,promiseCatch,promiseResolve,promiseReject,promiseAll,NativeProxy,NativePromise,NativeWeakRef,NativeFinalizationRegistry,
    weakDeref,registryRegister,registryUnregister,SafeMap,SafeWeakMap,SafeSet,SafeWeakSet
  } = S.primordials = {
    __proto__:null,
    arrayMap(array,fn,receiver) {
      const result = [];
      result.length = array.length;
      for (let i = 0, end = result.length; i < end; i++) if (i in array) result[i] = functionCall(fn,receiver,array[i],i,array);
      return result;
    },
    arrayFilter(array,fn,receiver) {
      const result = [];
      for (let i = 0, end = array.length; i < end; i++) if (i in array) {
        const value = array[i];
        if (functionCall(fn,receiver,value,i,array)) result[result.length] = value;
      }
      return result;
    },
    arraySome:uncurry(Array.prototype.some), arrayEvery:uncurry(Array.prototype.every),
    arrayFind:uncurry(Array.prototype.find), arrayFindIndex:uncurry(Array.prototype.findIndex),
    arrayForEach:uncurry(Array.prototype.forEach), arraySort:uncurry(Array.prototype.sort),
    arrayReduce:uncurry(Array.prototype.reduce), arrayPush:uncurry(Array.prototype.push), arrayFrom:Array.from.bind(Array), arrayIsArray:Array.isArray,
    objectCreate:Object.create, objectDefineProperty:Object.defineProperty, objectDefineProperties:Object.defineProperties,
    objectKeys:Object.keys, objectEntries:Object.entries, objectValues:Object.values, objectAssign:Object.assign,
    objectFreeze:Object.freeze, objectFromEntries:Object.fromEntries, objectGetOwnPropertyNames:Object.getOwnPropertyNames,
    objectGetOwnPropertyDescriptor:Object.getOwnPropertyDescriptor, objectGetPrototypeOf:Object.getPrototypeOf,
    objectSetPrototypeOf:Object.setPrototypeOf, objectHasOwn:Object.hasOwn,
    reflectApply:Reflect.apply, reflectGet:Reflect.get, reflectSet:Reflect.set, reflectHas:Reflect.has,
    reflectOwnKeys:Reflect.ownKeys, reflectDeleteProperty:Reflect.deleteProperty, functionCall:uncurry(Function.prototype.call),
    promiseThen:uncurry(Promise.prototype.then), promiseCatch:(p,fn) => promiseThen(p,undefined,fn),
    promiseResolve:Promise.resolve.bind(Promise), promiseReject:Promise.reject.bind(Promise), promiseAll:Promise.all.bind(Promise),
    NativeProxy:Proxy, NativePromise:Promise, NativeWeakRef:g.WeakRef, NativeFinalizationRegistry:g.FinalizationRegistry,
    weakDeref:g.WeakRef && uncurry(g.WeakRef.prototype.deref),
    registryRegister:g.FinalizationRegistry && uncurry(g.FinalizationRegistry.prototype.register),
    registryUnregister:g.FinalizationRegistry && uncurry(g.FinalizationRegistry.prototype.unregister),
    SafeMap:safeCollection(Map), SafeWeakMap:safeCollection(WeakMap), SafeSet:safeCollection(Set), SafeWeakSet:safeCollection(WeakSet)
  };
  const HTML = 'http://www.w3.org/1999/xhtml', SVG = 'http://www.w3.org/2000/svg';
  const charCode = uncurry(String.prototype.charCodeAt), stringSlice = uncurry(String.prototype.slice);
  const arraySplice = uncurry(Array.prototype.splice), arrayIndexOf = uncurry(Array.prototype.indexOf), arrayPop = uncurry(Array.prototype.pop);
  const fromCharCode = String.fromCharCode;
  function ascii(s) {
    let result = '', start = 0;
    for (let i = 0; i < s.length; i++) {
      const c = charCode(s,i);
      if (c >= 65 && c <= 90) { result += stringSlice(s,start,i) + fromCharCode(c + 32); start = i + 1; }
    }
    return start ? result + stringSlice(s,start) : s;
  }
  const words = s => String(s).match(/[^\t\n\f\r ]+/g) || [];
  const arrayFindOptional = (array,fn) => array == null ? undefined : arrayFind(array,fn);
  const own = objectHasOwn;
  const names = s => s.split(' ');
  const expose = (obj, entries) => {
    for (const key of objectKeys(entries)) objectDefineProperty(obj, key, {value: entries[key], configurable: true, writable: true});
  };
  const accessor = (p, key, get, set) => objectDefineProperty(p,key,{__proto__:null,get,set,configurable:true,enumerable:true});
  const token = {};
  const illegal = k => { if (k !== token) throw new TypeError('Illegal constructor'); };
  const tag = (p, s) => objectDefineProperty(p, Symbol.toStringTag, {value: s, configurable: true});
  const indexOfKey = key => typeof key === 'string' && /^(0|[1-9]\d*)$/.test(key) && +key < 4294967295 ? +key : -1;
  function namedClass(name, base, ctor) {
    const cls = ctor || class extends base {};
    objectDefineProperty(cls, 'name', {value: name, configurable: true});
    tag(cls.prototype, name);
    return cls;
  }
  const microPromise = promiseResolve();
  objectDefineProperty(microPromise,'constructor',{value:undefined});
  const enqueue = fn => promiseThen(microPromise,fn);
  function queueMicrotask(fn) {
    if (typeof fn !== 'function') throw new TypeError('Callback must be a function');
    enqueue(() => { try { fn(); } catch (e) { reportError(e); } });
  }
  const timers = new SafeMap();
  let nextTimer = 0, runningTimer;
  function registerTimer(ms, fn, kind = 0, callback = fn) {
    const id = ++nextTimer;
    const identity = runningTimer?.kind === kind && runningTimer.callback === callback ? runningTimer.identity : id;
    timers.set(id, {__proto__:null, fn, ms, kind, callback, identity});
    if (kind === 3) n.task(id); else n.timer(id,ms,kind,identity);
    return id;
  }
  const after = registerTimer;
  const macro = fn => registerTimer(0,fn,3);
  function cancel(id, kind) {
    id = +id;
    if (kind !== undefined) {
      const current = timers.get(id)?.kind;
      if (current !== kind && !(kind === 0 && current === 1)) return;
    }
    if (timers.delete(id)) n.untimer(id);
  }
  H.timer = id => {
    const t = timers.get(id);
    if (!t) return;
    const repeat = t.kind === 1;
    if (!repeat) timers.delete(id);
    const previous = runningTimer;
    runningTimer = t;
    try { t.fn(); } catch (e) { reportError(e); }
    finally { runningTimer = previous; }
    if (repeat && timers.has(id)) n.timer(id,t.ms,1,t.identity);
  };
  function browserTimer(repeat, fn, delay, args) {
    if (typeof fn !== 'function') { const code = String(fn); fn = () => (0, eval)(code); }
    const ms = Math.max(0, Number(delay) | 0);
    return registerTimer(ms,() => reflectApply(fn,g,args),repeat ? 1 : 0,fn);
  }
  const lazyFiles = new SafeMap();
  function loadLazy(file) {
    const readers = lazyFiles.get(file);
    if (!readers) return;
    lazyFiles.set(file, null);
    for (const entry of readers) {
      const name = entry[0];
      if (objectGetOwnPropertyDescriptor(g,name)?.get === entry[1]) delete g[name];
    }
    n.lazy(file)(n, g, S);
  }
  function lazy(keys, file) {
    keys = typeof keys === 'string' ? words(keys) : keys;
    if (lazyFiles.has(file) && !lazyFiles.get(file)) return;
    const readers = lazyFiles.get(file) || new SafeMap();
    lazyFiles.set(file, readers);
    for (const key of keys) {
      const read = function () { loadLazy(file); return objectGetOwnPropertyDescriptor(g, key)?.get === read ? undefined : g[key]; };
      readers.set(key, read);
      objectDefineProperty(g,key,{__proto__:null,get:read,configurable:true,set(value) {
        objectDefineProperty(g,key,{__proto__:null,value,writable:true,configurable:true});
      }});
    }
  }

  const exceptionCodes = objectFreeze({IndexSizeError:1, DOMStringSizeError:2, HierarchyRequestError:3, WrongDocumentError:4,
    InvalidCharacterError:5, NoDataAllowedError:6, NoModificationAllowedError:7, NotFoundError:8, NotSupportedError:9,
    InUseAttributeError:10, InvalidStateError:11, SyntaxError:12, InvalidModificationError:13, NamespaceError:14,
    InvalidAccessError:15, ValidationError:16, TypeMismatchError:17, SecurityError:18, NetworkError:19, AbortError:20,
    URLMismatchError:21, QuotaExceededError:22, TimeoutError:23, InvalidNodeTypeError:24, DataCloneError:25});
  class DOMException extends Error {
    constructor(message = '', name = 'Error') { super(String(message)); objectDefineProperty(this, 'name', {value: String(name), configurable: true}); }
    get code() { return own(exceptionCodes, this.name) ? exceptionCodes[this.name] : 0; }
  }
  tag(DOMException.prototype, 'DOMException');
  for (const [name, value] of objectEntries(exceptionCodes)) {
    const key = name.replace(/([A-Z]+)([A-Z][a-z])/g, '$1_$2').replace(/([a-z])([A-Z])/g, '$1_$2').replace(/Error$/, 'ERR').toUpperCase();
    for (const p of [DOMException, DOMException.prototype]) objectDefineProperty(p, key, {value});
  }
  const fail = (name, text) => { throw new DOMException(text, name); };
  const events = new SafeWeakMap(), targets = new SafeWeakMap();
  const getEvent = Function.call.bind(WeakMap.prototype.get, events);
  const storeEvent = Function.call.bind(WeakMap.prototype.set, events);
  const assignEvent = Object.assign;
  const isTrusted = function () { return getEvent(this)?.trusted === true; };
  class Event {
    constructor(type, init = {}) {
      if (!arguments.length) throw new TypeError('Event type is required');
      init ??= {};
      storeEvent(this, {__proto__:null,type:String(type),bubbles:!!init.bubbles,cancelable:!!init.cancelable,composed:!!init.composed,
        timeStamp: n.now(), trusted: false, target: null, current: null, phase: 0, path: null,
        stopped: false, immediate: false, canceled: false, passive: false, dispatching: false});
      objectDefineProperty(this,'isTrusted',{__proto__:null,get:isTrusted,enumerable:true});
    }
    get type() { return getEvent(this).type; }
    get bubbles() { return getEvent(this).bubbles; }
    get cancelable() { return getEvent(this).cancelable; }
    get composed() { return getEvent(this).composed; }
    get timeStamp() { return getEvent(this).timeStamp; }
    get target() { return getEvent(this).target; }
    get srcElement() { return getEvent(this).target; }
    get currentTarget() { return getEvent(this).current; }
    get eventPhase() { return getEvent(this).phase; }
    get defaultPrevented() { return getEvent(this).canceled; }
    get cancelBubble() { return getEvent(this).stopped; }
    set cancelBubble(value) { if (value) getEvent(this).stopped = true; }
    get returnValue() { return !getEvent(this).canceled; }
    set returnValue(value) { if (!value) this.preventDefault(); }
    stopPropagation() { getEvent(this).stopped = true; }
    stopImmediatePropagation() { const e = getEvent(this); e.stopped = e.immediate = true; }
    preventDefault() { const e = getEvent(this); if (e.cancelable && !e.passive) e.canceled = true; }
    composedPath() {
      const e = getEvent(this);
      if (!e.path) return [];
      return arrayMap(arrayFilter(e.path, entry => arrayEvery(entry.closed, root => insideShadow(e.current, root))), entry => entry.node);
    }
    initEvent(type, bubbles = false, cancelable = false) {
      const e = getEvent(this);
      if (e.dispatching) return;
      assignEvent(e, {type: String(type), bubbles: !!bubbles, cancelable: !!cancelable, composed: false,
        target: null, canceled: false, stopped: false, immediate: false, trusted: false});
    }
  }
  tag(Event.prototype, 'Event');
  for (const [i, key] of names('NONE CAPTURING_PHASE AT_TARGET BUBBLING_PHASE').entries()) {
    for (const p of [Event, Event.prototype]) objectDefineProperty(p, key, {value: i, enumerable: true});
  }
  const eventClasses = {Event};
  function eventClass(name, base, defaults, legacyMethod, legacyKeys) {
    const C = namedClass(name, base, class extends base {
      constructor(type, init = {}) {
        super(type, init);
        init ??= {};
        for (const key of objectKeys(defaults)) ownField(this, key, init[key] === undefined ? defaults[key] : init[key]);
      }
    });
    if (legacyMethod) objectDefineProperty(C.prototype, legacyMethod, {configurable: true, writable: true,
      value(type, bubbles, cancelable, ...args) {
        if (getEvent(this).dispatching) return;
        this.initEvent(type, bubbles, cancelable);
        for (let i = 0; i < legacyKeys.length; i++) if (i < args.length) ownField(this, legacyKeys[i], args[i]);
      }});
    return eventClasses[name] = C;
  }
  function ownField(obj, key, value) { objectDefineProperty(obj, key, {value, writable: true, enumerable: true, configurable: true}); }
  const UIEvent = eventClass('UIEvent', Event, {view:null, detail:0, which:0}, 'initUIEvent', names('view detail'));
  const mouseValues = {screenX:0, screenY:0, clientX:0, clientY:0, ctrlKey:false, shiftKey:false, altKey:false, metaKey:false,
    button:0, buttons:0, relatedTarget:null, movementX:0, movementY:0};
  const MouseEvent = eventClass('MouseEvent', UIEvent, mouseValues, 'initMouseEvent', names('view detail screenX screenY clientX clientY ctrlKey altKey shiftKey metaKey button relatedTarget'));
  const PointerEvent = eventClass('PointerEvent', MouseEvent, {pointerId:0, width:1, height:1, pressure:0, tangentialPressure:0,
    tiltX:0, tiltY:0, twist:0, pointerType:'', isPrimary:false});
  PointerEvent.prototype.getCoalescedEvents = PointerEvent.prototype.getPredictedEvents = function () { return []; };
  const modifiers = {ctrlKey:false, shiftKey:false, altKey:false, metaKey:false};
  const KeyboardEvent = eventClass('KeyboardEvent', UIEvent, {key:'', code:'', location:0, repeat:false, isComposing:false, charCode:0, keyCode:0, ...modifiers},
    'initKeyboardEvent', names('view key location ctrlKey altKey shiftKey metaKey'));
  for (const [i, name] of names('STANDARD LEFT RIGHT NUMPAD').entries()) {
    for (const p of [KeyboardEvent, KeyboardEvent.prototype]) objectDefineProperty(p, 'DOM_KEY_LOCATION_' + name, {value:i});
  }
  const modifierNames = {Alt:'altKey', Control:'ctrlKey', Shift:'shiftKey', Meta:'metaKey'};
  for (const p of [MouseEvent.prototype, KeyboardEvent.prototype]) p.getModifierState = function (key) { return own(modifierNames, key) && !!this[modifierNames[key]]; };
  for (const [key, prop] of [['x','clientX'], ['y','clientY'], ['pageX','clientX'], ['pageY','clientY'], ['offsetX','clientX'], ['offsetY','clientY']]) {
    accessor(MouseEvent.prototype, key, function () { return this[prop]; });
  }
  eventClass('CustomEvent', Event, {detail:null}, 'initCustomEvent', ['detail']);
  const InputEvent = eventClass('InputEvent', UIEvent, {data:null, isComposing:false, inputType:'', dataTransfer:null});
  InputEvent.prototype.getTargetRanges = function () { return []; };
  const FocusEvent = eventClass('FocusEvent', UIEvent, {relatedTarget:null});
  const SubmitEvent = eventClass('SubmitEvent', Event, {submitter:null});
  const MessageEvent = eventClass('MessageEvent', Event, {data:null, origin:'', lastEventId:'', source:null, ports:null},
    'initMessageEvent', names('data origin lastEventId source ports'));
  eventClass('PopStateEvent', Event, {state:null});
  eventClass('HashChangeEvent', Event, {oldURL:'', newURL:''});
  const ErrorEvent = eventClass('ErrorEvent', Event, {message:'', filename:'', lineno:0, colno:0, error:null});
  eventClass('PromiseRejectionEvent', Event, {promise:null, reason:undefined});
  eventClass('ProgressEvent', Event, {lengthComputable:false, loaded:0, total:0});
  eventClass('StorageEvent', Event, {key:null, oldValue:null, newValue:null, url:'', storageArea:null}, 'initStorageEvent', names('key oldValue newValue url storageArea'));
  eventClass('TransitionEvent', Event, {propertyName:'', elapsedTime:0, pseudoElement:''});
  eventClass('AnimationEvent', Event, {animationName:'', elapsedTime:0, pseudoElement:''});
  const WheelEvent = eventClass('WheelEvent', MouseEvent, {deltaX:0, deltaY:0, deltaZ:0, deltaMode:0});
  for (const [i, name] of names('PIXEL LINE PAGE').entries()) {
    for (const p of [WheelEvent, WheelEvent.prototype]) objectDefineProperty(p, 'DOM_DELTA_' + name, {value:i});
  }
  eventClass('TouchEvent', UIEvent, {touches:null, targetTouches:null, changedTouches:null, ...modifiers});
  eventClass('DragEvent', MouseEvent, {dataTransfer:null});
  eventClass('ClipboardEvent', Event, {clipboardData:null});
  function makeEvent(type, init, Ctor = Event) {
    if (typeof Ctor === 'string') Ctor = own(eventClasses, Ctor) ? eventClasses[Ctor] : Event;
    const event = new Ctor(type, init);
    if (init) for (const key of objectKeys(init)) {
      if (key !== 'ctor' && !(key in event)) ownField(event, key, init[key]);
    }
    return event;
  }
  const clickEvents = new SafeSet(names('click mousedown pointerdown mouseup'));
  function markClickable(target, type) {
    if (!clickEvents.has(type) || !(target instanceof Element)) return;
    if (target.localName === 'html' || target.localName === 'body') return;
    if (arraySome(objectGetOwnPropertyNames(target), k => k.startsWith('__reactContainer$') || k.startsWith('_reactListening') || k === '_reactRootContainer')) return;
    markNode(target);
  }
  function markNode(target) {
    const info = nodeInfo.get(target);
    if (!info.marked) { n.mark(info.id); info.marked = true; }
  }
  function listenerState(target, create) {
    let state = targets.get(target);
    if (!state && create) { state = new SafeMap(); targets.set(target, state); }
    return state;
  }
  function listeners(target, type, create) {
    const state = listenerState(target, create);
    let list = state?.get(type);
    if (!list && create) { list = []; state.set(type, list); }
    return list;
  }
  function removeListener(target, type, list, rec) {
    if (rec.removed) return;
    rec.removed = true;
    arraySplice(list,arrayIndexOf(list,rec),1);
    rec.removeAbort?.();
    if (!list.length) listenerState(target, false).delete(type);
  }
  const captureOf = options => options && typeof options === 'object' ? !!options.capture : !!options;
  class EventTarget {
    constructor() {}
    addEventListener(type, callback, options = false) {
      type = String(type);
      if (!callback || typeof callback !== 'function' && typeof callback !== 'object') return;
      const capture = captureOf(options), opts = typeof options === 'object' && options;
      const signal = opts?.signal;
      if (signal != null) {
        const aborted = S.abortState?.(signal);
        if (aborted === undefined) throw new TypeError('Expected an AbortSignal');
        if (aborted) return;
      }
      const list = listeners(this, type, true);
      if (arraySome(list, r => !r.handler && r.callback === callback && r.capture === capture)) return;
      const rec = {__proto__:null,callback,capture,once:!!opts?.once,passive:!!opts?.passive};
      if (signal != null) rec.removeAbort = S.onAbort(signal,() => removeListener(this,type,list,rec));
      arrayPush(list, rec);
      markClickable(this, type);
    }
    removeEventListener(type, callback, options = false) {
      type = String(type);
      const list = listeners(this, type, false), capture = captureOf(options);
      const rec = arrayFindOptional(list, r => !r.handler && r.callback === callback && r.capture === capture);
      if (rec) removeListener(this, type, list, rec);
    }
    dispatchEvent(event) {
      const e = getEvent(event);
      if (e?.type === 'click' && !e.dispatching && event instanceof MouseEvent && this instanceof Element) {
        return dispatchClick(this,event,false);
      }
      return dispatch(this,event,false);
    }
  }
  tag(EventTarget.prototype, 'EventTarget');
  function insideShadow(target, root) {
    for (let id = unwrap(target); id;) {
      const r = n.root(id);
      if (r === root) return true;
      id = n.hostOf(r);
    }
    return false;
  }
  function retarget(target, against) {
    for (let id = unwrap(target); id;) {
      const root = n.root(id), host = n.hostOf(root);
      if (!host || insideShadow(against, root)) break;
      target = wrap(host);
      id = host;
    }
    return target;
  }
  function eventParent(node, originalRoot, composed, type) {
    const id = unwrap(node);
    if (!id) return null;
    const parent = n.slotOf(id) || n.par(id);
    if (parent) return wrap(parent);
    const host = n.hostOf(id);
    if (host && (composed || id !== originalRoot)) return wrap(host);
    return node === document && type !== 'load' ? g : null;
  }
  function invoke(entry, e, event, capture, phase) {
    const target = entry.node;
    if (e.stopped || entry.related && entry.related === entry.target) return;
    e.target = entry.target;
    e.current = target;
    e.phase = phase;
    if (entry.hasRelated) ownField(event, 'relatedTarget', entry.related);
    const list = listeners(target, e.type, false);
    if (!list) return;
    const count = list.length, first = list[0];
    let snapshot;
    if (count > 1) {
      snapshot = [];
      for (let i = 1; i < count; i++) snapshot[i - 1] = list[i];
    }
    for (let i = 0; i < count; i++) {
      if (e.immediate) break;
      const rec = i ? snapshot[i - 1] : first;
      if (rec.removed || rec.capture !== capture) continue;
      if (rec.once) removeListener(target, e.type, list, rec);
      e.passive = rec.passive;
      try {
        if (rec.handler) {
          const callback = handlerCallback(target, e.type, rec);
          if (!callback) continue;
          const result = target === g && e.type === 'error'
            ? functionCall(callback, target, event.message, event.filename, event.lineno, event.colno, event.error)
            : functionCall(callback, target, event);
          if (target === g && e.type === 'error' ? result === true : result === false) event.preventDefault();
          if (e.type === 'beforeunload' && result != null) event.preventDefault();
        } else if (typeof rec.callback === 'function') functionCall(rec.callback, target, event);
        else if (typeof rec.callback.handleEvent === 'function') rec.callback.handleEvent(event);
      } catch (error) { reportError(error); }
      finally { e.passive = false; }
    }
  }
  let currentEvent, reporting = false;
  function dispatch(target, event, markTrusted) {
    const e = getEvent(event);
    if (!e) throw new TypeError('Expected an Event');
    if (!e.type || e.dispatching) fail('InvalidStateError', 'The event cannot be dispatched');
    if (markTrusted !== undefined) e.trusted = markTrusted;
    const id = unwrap(target), root = id ? n.root(id) : 0;
    const path = [], visited = new SafeSet();
    const hasRelated = own(event, 'relatedTarget'), related = hasRelated ? event.relatedTarget : null;
    for (let node = target; node && !visited.has(node); node = eventParent(node,root,e.composed,e.type)) {
      visited.add(node);
      const closed = [];
      for (let i = unwrap(node); i;) {
        const r = n.root(i);
        i = n.hostOf(r);
        if (i && n.shadowMode(r) === 'closed') arrayPush(closed, r);
      }
      const adjusted = retarget(target, node), relative = retarget(related, node);
      if (relative && adjusted === relative) break;
      arrayPush(path, {node, target:adjusted, related:relative, hasRelated, closed, atTarget:node === adjusted});
    }
    e.dispatching = true;
    e.path = path;
    e.target = target;
    const previous = currentEvent;
    currentEvent = event;
    try {
      for (let i = path.length - 1; i >= 0; i--) invoke(path[i], e, event, true, path[i].atTarget ? 2 : 1);
      // A stop at the target does not skip its other listeners in the same phase.
      if (path.length && e.current === target && e.stopped && !e.immediate) {
        e.stopped = false;
        invoke(path[0], e, event, false, 2);
        e.stopped = true;
      } else {
        for (let i = 0; i < path.length; i++) {
          const entry = path[i];
          if (entry.atTarget || e.bubbles) invoke(entry,e,event,false,entry.atTarget ? 2 : 3);
        }
      }
      return !e.canceled;
    } finally {
      currentEvent = previous;
      const last = path[path.length - 1];
      e.target = last && last.closed.length === 0 && !insideAnyShadow(last.target) ? last.target : null;
      if (hasRelated) ownField(event, 'relatedTarget', last?.related ?? null);
      e.path = e.current = null;
      e.phase = 0;
      e.dispatching = e.stopped = e.immediate = e.passive = false;
    }
  }
  function insideAnyShadow(target) { const id = unwrap(target); return !!id && !!n.hostOf(n.root(id)); }
  function fireWin(type, init, Ctor) { return dispatch(g, makeEvent(type, init, Ctor)); }
  function reportError(error,url,line,opaque = false) {
    let message;
    try { message = error?.message == null ? String(error) : String(error.message); } catch (_) { message = 'Uncaught exception'; }
    if (reporting) { n.log('error', message); return; }
    reporting = true;
    try {
      if (fireWin('error',{message,filename:url ?? n.loc(),lineno:line ?? 0,error:opaque ? null : error,cancelable:true},ErrorEvent)) {
        let detail = message;
        try { if (error?.stack) detail += '\n' + error.stack; } catch (_) {}
        n.log('error', detail);
      }
    } finally { reporting = false; }
  }
  function handlerCallback(target, type, rec) {
    if (!rec.content || rec.callback !== undefined) return rec.callback;
    const arg = target === g && type === 'error' ? 'event,source,lineno,colno,error' : 'event';
    try { rec.callback = Function(arg, rec.content); }
    catch (e) { rec.callback = null; reportError(e); }
    return rec.callback;
  }
  function setHandler(target, type, value, content) {
    const list = listeners(target, type, value != null || content != null);
    const old = arrayFindOptional(list, r => r.handler);
    if (typeof value !== 'function' && content == null) {
      if (old) removeListener(target, type, list, old);
      return;
    }
    if (old) objectAssign(old, {callback:value, content});
    else arrayPush(list,{__proto__:null,handler:true,capture:false,callback:value,content});
    markClickable(target, type);
  }
  function defHandler(proto, keys) {
    if (typeof keys === 'string') keys = words(keys);
    for (let i = 0; i < keys.length; i++) {
      let key = keys[i];
      if (key.startsWith('on') && key !== 'online') key = key.slice(2);
      const type = key;
      accessor(proto, 'on' + type, function () {
        const rec = arrayFindOptional(listeners(this, type, false), r => r.handler);
        return rec ? handlerCallback(this, type, rec) ?? null : null;
      }, function (cb) { setHandler(this, type, cb); });
    }
  }
  const globalHandlers = 'abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel change click close compositionend compositionstart compositionupdate contextmenu copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop error focus focusin focusout gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress reset resize scroll scrollend select selectionchange slotchange submit toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart wheel';

  const nodeInfo = new SafeWeakMap(), nodeId = uncurry(WeakMap.prototype.get);
  const wrappers = new SafeMap(), weakened = new SafeSet();
  const weakSupport = typeof NativeWeakRef === 'function' && typeof NativeFinalizationRegistry === 'function';
  const registry = weakSupport ? new NativeFinalizationRegistry(slot => {
    weakened.delete(slot);
    if (wrappers.get(slot.id) === slot && slot.ref && !weakDeref(slot.ref)) {
      wrappers.delete(slot.id);
      n.unpin([slot.id]);
    }
  }) : null;
  function strengthen(slot, node) {
    registryUnregister(registry,slot); weakened.delete(slot);
    slot.ref = null; slot.strong = node;
  }
  function strengthenConnected() {
    for (const slot of weakened) {
      const node = weakDeref(slot.ref);
      if (node && n.conn(slot.id)) strengthen(slot, node);
    }
  }
  const elementClasses = new SafeMap();
  function unwrap(node) { return nodeId(nodeInfo,node)?.id || (node && typeof node === 'object' ? n.claimNode(node) : 0); }
  function requireNode(node) {
    const id = nodeId(nodeInfo,node)?.id || (node && typeof node === 'object' ? n.claimNode(node) : 0);
    if (!id) throw new TypeError('Expected a Node');
    return id;
  }
  function cached(id) {
    const slot = wrappers.get(id);
    return slot?.strong || (slot?.ref ? weakDeref(slot.ref) : undefined);
  }
  function wrap(id) {
    if (!id) return null;
    const slot = wrappers.get(id);
    let node = slot?.strong || (slot?.ref ? weakDeref(slot.ref) : undefined);
    if (node) {
      if (slot.ref && n.conn(id)) strengthen(slot, node);
      return node;
    }
    if (slot?.ref) { registryUnregister(registry,slot); weakened.delete(slot); }
    let proto, ns, local;
    const kind = n.type(id);
    switch (kind) {
      case 1: {
        ns = n.ns(id);
        local = n.name(id);
        proto = ns === HTML ? (elementClasses.get(local) || (local.includes('-') ? HTMLElement : HTMLUnknownElement)).prototype
          : ns === SVG ? (svgClasses.get(local) || SVGElement).prototype : Element.prototype;
        break;
      }
      case 3: proto = Text.prototype; break;
      case 4: proto = CDATASection.prototype; break;
      case 7: proto = ProcessingInstruction.prototype; break;
      case 8: proto = Comment.prototype; break;
      case 9: proto = (documentKinds.get(id) || HTMLDocument).prototype; break;
      case 10: proto = DocumentType.prototype; break;
      case 11: proto = n.hostOf(id) ? ShadowRoot.prototype : DocumentFragment.prototype; break;
      default: return null;
    }
    node = objectCreate(proto);
    nodeInfo.set(node,kind === 1 ? {__proto__:null,id,prototype:proto,kind,ns,local} : {__proto__:null,id,prototype:proto,kind});
    wrappers.set(id,{__proto__:null,id,strong:node});
    n.brandNode(node,id);
    if (ns === HTML) {
      const handlers = n.handlers(id);
      if (handlers) for (let i = 0; i < handlers.length; i += 2) setContentHandler(node,handlers[i],handlers[i + 1]);
    }
    return node;
  }
  H.sweep = () => {
    if (!registry) return;
    strengthenConnected();
    const releasable = [];
    for (const id of n.detached()) {
      const slot = wrappers.get(id), node = slot?.strong;
      if (!slot) { arrayPush(releasable, id); continue; }
      if (!node || nodeInfo.get(node).custom || objectGetPrototypeOf(node) !== nodeInfo.get(node).prototype) continue;
      if (reflectOwnKeys(node).length || targets.get(node)?.size || documentKinds.has(id)) continue;
      slot.ref = new NativeWeakRef(node);
      slot.strong = null;
      registryRegister(registry,node,slot,slot);
      weakened.add(slot);
    }
    if (releasable.length) n.unpin(releasable);
  };
  const documentKinds = new SafeMap();
  const docId = n.doc();
  function associate(id, owner) {
    const node = wrap(id);
    if (node && owner && owner !== docId) {
      n.setOwnerDoc(id,owner);
      nodeInfo.get(node).owner = owner;
    }
    return node;
  }
  function ownerId(id) {
    const doc = n.docOf(id);
    if (doc) return doc;
    const root = n.root(id);
    if (n.type(root) === 9) return root;
    return nodeInfo.get(cached(root))?.owner || nodeInfo.get(cached(id))?.owner || docId;
  }
  const collectionData = new SafeWeakMap(), indexedData = new SafeWeakMap();
  const indexedHandler = {
    __proto__:null,
    get(t,k,r) {
      if (reflectHas(t,k)) return reflectGet(t,k,r);
      const d = indexedData.get(t), i = indexOfKey(k);
      return i >= 0 && !d.numericNamed ? d.item(i,t) ?? undefined : typeof k === 'string' && d.named ? d.named(k,t) ?? undefined : undefined;
    },
    has(t,k) {
      if (reflectHas(t,k)) return true;
      const d = indexedData.get(t), i = indexOfKey(k);
      return i >= 0 && !d.numericNamed ? i < d.count(t) : typeof k === 'string' && !!d.named && d.named(k,t) != null;
    },
    ownKeys(t) {
      const d = indexedData.get(t), result = reflectOwnKeys(t);
      for (let i = 0, end = d.count(t); i < end; i++) arrayPush(result,String(i));
      if (d.keys) for (const key of d.keys(t)) if (!reflectHas(t,key) && !result.includes(key)) arrayPush(result,key);
      return result;
    },
    getOwnPropertyDescriptor(t,k) {
      const descriptor = objectGetOwnPropertyDescriptor(t,k);
      if (descriptor || reflectHas(t,k)) return descriptor;
      const d = indexedData.get(t), i = indexOfKey(k);
      const value = i >= 0 && !d.numericNamed ? d.item(i,t) : typeof k === 'string' && d.named ? d.named(k,t) : undefined;
      return value == null ? undefined : {value,enumerable:i >= 0 || !!d.setNamed,configurable:true,writable:!!d.setNamed};
    },
    set(t,k,v,r) {
      const d = indexedData.get(t);
      if (typeof k === 'string' && d.setNamed && !reflectHas(t,k)) return d.setNamed(k,v);
      if (indexOfKey(k) >= 0 || d.named && typeof k === 'string' && !reflectHas(t,k) && d.named(k,t) != null) return false;
      return reflectSet(t,k,v,r);
    },
    deleteProperty(t,k) {
      const d = indexedData.get(t);
      return typeof k === 'string' && d.deleteNamed && !reflectHas(t,k) ? d.deleteNamed(k) : reflectDeleteProperty(t,k);
    },
    preventExtensions() { return false; }
  };
  function indexed(object,count,item,named,keys,setNamed,deleteNamed,numericNamed = false) {
    indexedData.set(object,{__proto__:null,count,item,named,keys,setNamed,deleteNamed,numericNamed});
    return new NativeProxy(object,indexedHandler);
  }
  function readCollection(d) {
    if (!d.byVersion) return d.read();
    const current = n.domVersion();
    if (d.version !== current) { d.result = d.read(); d.version = current; }
    return d.result;
  }
  class NodeList {
    constructor(key) { illegal(key); }
    get length() { const d = collectionData.get(this); return d.nodes ? d.nodes.length : readCollection(d).length; }
    item(i) { const d = collectionData.get(this); i = Number(i) >>> 0; return d.nodes ? d.nodes[i] ?? null : wrap(readCollection(d)[i]); }
    *values() { for (let i = 0; i < this.length; i++) yield this.item(i); }
    *keys() { for (let i = 0; i < this.length; i++) yield i; }
    *entries() { for (let i = 0; i < this.length; i++) yield [i, this.item(i)]; }
    forEach(fn, ctx) { for (let i = 0; i < this.length; i++) functionCall(fn, ctx, this.item(i), i, this); }
    [Symbol.iterator]() { return this.values(); }
  }
  class HTMLCollection {
    constructor(key) { illegal(key); }
    get length() { return readCollection(collectionData.get(this)).length; }
    item(i) { return wrap(readCollection(collectionData.get(this))[Number(i) >>> 0]); }
    namedItem(key) {
      key = String(key);
      if (!key) return null;
      const ids = readCollection(collectionData.get(this));
      for (let i = 0; i < ids.length; i++) {
        const id = ids[i];
        if (n.attr(id,'id') === key || n.ns(id) === HTML && n.attr(id,'name') === key) return wrap(id);
      }
      return null;
    }
    [Symbol.iterator]() { return functionCall(NodeList.prototype.values, this); }
  }
  function collectionCount(target) {
    const d = collectionData.get(target);
    return d.nodes?.length ?? readCollection(d).length;
  }
  function collectionItem(i,target) {
    const d = collectionData.get(target);
    return d.nodes ? d.nodes[i] : wrap(readCollection(d)[i]);
  }
  function collectionNamed(key,target) {
    return reflectApply(HTMLCollection.prototype.namedItem,target,[key]);
  }
  function* collectionKeys(target) {
    const ids = readCollection(collectionData.get(target));
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i], idName = n.attr(id,'id'), name = n.ns(id) === HTML ? n.attr(id,'name') : null;
      if (idName) yield idName;
      if (name) yield name;
    }
  }
  const staticCollectionIndex = {__proto__:null,count:collectionCount,item:collectionItem};
  function domCollection(source,html = true) { return collection(source,html,undefined,true); }
  function collection(source,html = false,namedItem,byVersion = false) {
    const target = html ? new HTMLCollection(token) : new NodeList(token);
    const nodes = typeof source === 'function' ? null : arrayMap(source,wrap);
    const data = {__proto__:null,read:nodes ? null : source,nodes,byVersion};
    collectionData.set(target,data);
    let proxy;
    if (html || namedItem) proxy = indexed(target,collectionCount,collectionItem,namedItem || collectionNamed,html ? collectionKeys : null);
    else {
      indexedData.set(target,staticCollectionIndex);
      proxy = new NativeProxy(target,indexedHandler);
    }
    collectionData.set(proxy,data);
    return proxy;
  }
  const selectors = (fn, id, sel) => {
    try { return fn(id, String(sel)); }
    catch (e) { throw new DOMException(String(e.message ?? e).replace(/^SyntaxError:\s*/, ''), 'SyntaxError'); }
  };
  const sibling = (id, direction) => {
    for (let next = direction(id); next; next = direction(next)) if (n.type(next) === 1) return wrap(next);
    return null;
  };
  class Node extends EventTarget {
    constructor(key) { super(); illegal(key); }
    get nodeType() { return nodeInfo.get(this)?.kind ?? n.type(requireNode(this)); }
    get nodeName() {
      const d = nodeInfo.get(this), id = d?.id ?? requireNode(this);
      switch (d?.kind ?? n.type(id)) {
        case 1: {
          const name = d?.local ?? n.name(id), prefix = n.prefix(id), qualified = prefix ? prefix + ':' + name : name;
          return (d ? d.ns : n.ns(id)) === HTML && this.ownerDocument?.contentType === 'text/html' ? qualified.toUpperCase() : qualified;
        }
        case 3: return '#text'; case 4: return '#cdata-section'; case 8: return '#comment';
        case 9: return '#document'; case 11: return '#document-fragment';
        default: return n.name(id);
      }
    }
    get baseURI() {
      const doc = this.nodeType === 9 ? this : this.ownerDocument;
      if (doc === document) return n.base();
      const base = doc?.querySelector('base[href]');
      return base ? resolveURL(base.getAttribute('href'), doc.URL) : doc?.URL || n.base();
    }
    get isConnected() { return n.conn(requireNode(this)); }
    get ownerDocument() {
      const d = nodeInfo.get(this), id = d?.id ?? requireNode(this);
      return (d?.kind ?? n.type(id)) === 9 ? null : n.ownerObject(id) ?? wrap(ownerId(id));
    }
    get parentNode() { return wrap(n.par(requireNode(this))); }
    get parentElement() { const id = n.par(requireNode(this)); return n.type(id) === 1 ? wrap(id) : null; }
    get firstChild() { return wrap(n.fc(requireNode(this))); }
    get lastChild() { return wrap(n.lc(requireNode(this))); }
    get previousSibling() { return wrap(n.ps(requireNode(this))); }
    get nextSibling() { return wrap(n.nx(requireNode(this))); }
    get childNodes() { const d = nodeInfo.get(this); return d.childNodes ??= domCollection(() => n.kids(d.id),false); }
    get nodeValue() { return isCharacter(this) ? n.data(requireNode(this)) : null; }
    set nodeValue(v) { if (isCharacter(this)) setCharacter(this, v == null ? '' : String(v)); }
    get textContent() {
      const kind = this.nodeType;
      return kind === 9 || kind === 10 ? null : isCharacter(this) ? this.nodeValue : n.tc(requireNode(this));
    }
    set textContent(v) {
      const id = requireNode(this), kind = n.type(id), text = v == null ? '' : String(v);
      if (kind === 9 || kind === 10) return;
      if (isCharacter(this)) { setCharacter(this, text); return; }
      const affected = collectRemoval(id, true);
      if (liveRanges.size && n.fc(id)) adjustRangeBoundaries((node, offset) =>
        node === this || n.contains(id, requireNode(node)) ? [this,0] : null);
      if (mutationPending) drainMutations();
      n.setTc(id,text);
      removed(affected);
      changed(id);
    }
    appendChild(node) { return insertNode(this, node, null); }
    insertBefore(node, ref) { return insertNode(this, node, ref ?? null); }
    removeChild(child) {
      const id = requireNode(child);
      if (n.par(id) !== requireNode(this)) fail('NotFoundError', 'The node is not a child of this node');
      removeNode(child);
      return child;
    }
    replaceChild(node, old) {
      const parent = requireNode(this), oldId = requireNode(old), id = requireNode(node);
      if (n.par(oldId) !== parent) fail('NotFoundError', 'The node is not a child of this node');
      if (oldId === id) return old;
      let ref = n.nx(oldId);
      if (ref === id) ref = n.nx(ref);
      validateInsertion(parent, id, ref, oldId);
      removeNode(old);
      insertNode(this, node, wrap(ref));
      return old;
    }
    hasChildNodes() { return !!n.fc(requireNode(this)); }
    contains(node) { const id = unwrap(node); return !!id && n.contains(requireNode(this), id); }
    getRootNode(options) {
      let id = n.root(requireNode(this));
      if (options?.composed) for (let host; (host = n.hostOf(id));) id = n.root(host);
      return wrap(id);
    }
    isSameNode(node) { return this === node; }
    isEqualNode(other) {
      if (other === this) return true;
      if (!unwrap(other)) return false;
      const pending = [[this, other]];
      while (pending.length) {
        const [a, b] = pending.pop();
        if (a.nodeType !== b.nodeType || a.nodeName !== b.nodeName || a.nodeValue !== b.nodeValue) return false;
        if (a.nodeType === 1) {
          if (a.namespaceURI !== b.namespaceURI || a.attributes.length !== b.attributes.length) return false;
          for (const attr of a.attributes) if (b.getAttributeNS(attr.namespaceURI, attr.localName) !== attr.value) return false;
          if (a instanceof HTMLTemplateElement) arrayPush(pending, [a.content, b.content]);
        }
        let x = a.firstChild, y = b.firstChild;
        for (; x && y; x = x.nextSibling, y = y.nextSibling) arrayPush(pending, [x, y]);
        if (x || y) return false;
      }
      return true;
    }
    compareDocumentPosition(other) {
      const a = requireNode(this), b = requireNode(other);
      if (a === b) return 0;
      if (n.root(a) !== n.root(b)) return 33 | (a < b ? 4 : 2);
      if (n.contains(a, b)) return 20;
      if (n.contains(b, a)) return 10;
      return n.cmp(a, b) < 0 ? 4 : 2;
    }
    cloneNode(deep = false) {
      const id = requireNode(this), owner = ownerId(id);
      const copy = n.clone(id, !!deep);
      if (this.nodeType === 9) documentKinds.set(copy, this instanceof HTMLDocument ? HTMLDocument : XMLDocument);
      const result = associate(copy, owner);
      inheritScriptState(id, copy, deep);
      upgradeTree(copy);
      return result;
    }
    normalize() {
      const pending = [this];
      while (pending.length) {
        const parent = pending.pop();
        for (let child = parent.firstChild; child;) {
          let next = child.nextSibling;
          if (child.nodeType === 3) {
            let text = child.data;
            while (next?.nodeType === 3) { const after = next.nextSibling; text += next.data; next.remove(); next = after; }
            if (!text) child.remove(); else if (child.data !== text) child.data = text;
          } else if (child.hasChildNodes()) arrayPush(pending, child);
          child = next;
        }
      }
    }
    lookupNamespaceURI(prefix) { return lookupNamespace(this, prefix == null || prefix === '' ? null : String(prefix), false); }
    lookupPrefix(ns) { return ns == null || ns === '' ? null : lookupNamespace(this, String(ns), true); }
    isDefaultNamespace(ns) { return this.lookupNamespaceURI(null) === (ns || null); }
  }
  function lookupNamespace(node, value, prefixLookup) {
    if (node instanceof Document) node = node.documentElement;
    if (node instanceof Attr) node = node.ownerElement;
    for (; node; node = node.parentElement) {
      if (!(node instanceof Element)) continue;
      if (prefixLookup ? node.namespaceURI === value && node.prefix : node.prefix === value && node.namespaceURI) return prefixLookup ? node.prefix : node.namespaceURI;
      for (const a of node.attributes) if (a.namespaceURI === 'http://www.w3.org/2000/xmlns/') {
        const prefix = a.prefix ? a.localName : null;
        if (prefixLookup ? a.value === value && prefix : prefix === value) return prefixLookup ? prefix : a.value || null;
      }
    }
    return null;
  }
  const nodeConstants = {ELEMENT_NODE:1, ATTRIBUTE_NODE:2, TEXT_NODE:3, CDATA_SECTION_NODE:4, ENTITY_REFERENCE_NODE:5, ENTITY_NODE:6,
    PROCESSING_INSTRUCTION_NODE:7, COMMENT_NODE:8, DOCUMENT_NODE:9, DOCUMENT_TYPE_NODE:10, DOCUMENT_FRAGMENT_NODE:11, NOTATION_NODE:12,
    DOCUMENT_POSITION_DISCONNECTED:1, DOCUMENT_POSITION_PRECEDING:2, DOCUMENT_POSITION_FOLLOWING:4,
    DOCUMENT_POSITION_CONTAINS:8, DOCUMENT_POSITION_CONTAINED_BY:16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC:32};
  for (const [key, value] of objectEntries(nodeConstants)) for (const p of [Node, Node.prototype]) objectDefineProperty(p, key, {value, enumerable:true});
  function isCharacter(node) { const kind = node.nodeType; return kind === 3 || kind === 4 || kind === 7 || kind === 8; }
  class CharacterData extends Node {
    get data() { return n.data(requireNode(this)); }
    set data(value) { setCharacter(this, String(value)); }
    get length() { return this.data.length; }
    substringData(offset, count) {
      const s = this.data; offset = Number(offset) >>> 0;
      if (offset > s.length) fail('IndexSizeError', 'Offset exceeds data length');
      return s.slice(offset, offset + (Number(count) >>> 0));
    }
    appendData(data) { this.data += String(data); }
    insertData(offset, data) { this.replaceData(offset, 0, data); }
    deleteData(offset, count) { this.replaceData(offset, count, ''); }
    replaceData(offset, count, data) {
      const s = this.data; offset = Number(offset) >>> 0;
      if (offset > s.length) fail('IndexSizeError', 'Offset exceeds data length');
      const replaced = Math.min(Number(count) >>> 0, s.length - offset);
      data = String(data);
      setCharacter(this, s.slice(0, offset) + data + s.slice(offset + replaced), offset, replaced, data.length);
    }
  }
  class Text extends CharacterData {
    constructor(data = '') { super(token); return wrap(n.mkText(String(data))); }
    splitText(offset) {
      const s = this.data; offset = Number(offset) >>> 0;
      if (offset > s.length) fail('IndexSizeError', 'Offset exceeds data length');
      const tail = this.ownerDocument.createTextNode(s.slice(offset)), parent = this.parentNode;
      if (parent) {
        const index = liveRanges.size ? childIndex(this) + 1 : 0;
        parent.insertBefore(tail, this.nextSibling);
        if (liveRanges.size) adjustRangeBoundaries((node, position) => {
          if (node === this && position > offset) return [tail, position - offset];
          if (node === parent && position === index) return [parent, position + 1];
          return null;
        });
      }
      setCharacter(this, s.slice(0, offset), offset, s.length - offset, 0);
      return tail;
    }
    get wholeText() {
      let node = this;
      while (node.previousSibling instanceof Text) node = node.previousSibling;
      let text = '';
      for (; node instanceof Text; node = node.nextSibling) text += node.data;
      return text;
    }
    get assignedSlot() { return assignedSlot(this); }
  }
  class Comment extends CharacterData { constructor(data = '') { super(token); return wrap(n.mkComment(String(data))); } }
  class CDATASection extends Text { constructor() { throw new TypeError('Illegal constructor'); } }
  class ProcessingInstruction extends CharacterData { get target() { return this.nodeName; } }
  class DocumentType extends Node {
    get name() { return this.nodeName; }
    get publicId() { return doctypeIds(this)[0]; }
    get systemId() { return doctypeIds(this)[1]; }
  }
  function doctypeIds(node) {
    const ids = nodeInfo.get(node).doctype;
    if (ids) return ids;
    const source = n.outer(requireNode(node));
    const match = /\b(PUBLIC|SYSTEM)\s+(?:"([^"]*)"|'([^']*)')(?:\s+(?:"([^"]*)"|'([^']*)'))?/i.exec(source);
    return match ? match[1].toUpperCase() === 'PUBLIC' ? [match[2] ?? match[3] ?? '', match[4] ?? match[5] ?? ''] : ['', match[2] ?? match[3] ?? ''] : ['', ''];
  }
  const ParentNode = {
    querySelector(sel) { return wrap(selectors(n.qs, requireNode(this), sel)); },
    querySelectorAll(sel) { return collection(selectors(n.qsa, requireNode(this), sel)); },
    append(...values) { if (values.length) insertNode(this, fromNodes(this, values), null); },
    prepend(...values) { if (values.length) { const node = fromNodes(this, values); insertNode(this, node, this.firstChild); } },
    replaceChildren(...values) {
      const parent = requireNode(this), converted = fromNodes(this, values);
      const id = requireNode(converted);
      validateInsertion(parent, id, 0, 0, true);
      while (this.firstChild) removeNode(this.firstChild);
      insertNode(this, converted, null);
    },
    moveBefore(node, ref) { insertNode(this, node, ref ?? null); }
  };
  const ChildNode = {
    before(...values) {
      const parent = this.parentNode;
      if (!parent) return;
      let previous = this.previousSibling;
      const set = new SafeSet(values);
      while (previous && set.has(previous)) previous = previous.previousSibling;
      const node = fromNodes(parent, values);
      insertNode(parent, node, previous ? previous.nextSibling : parent.firstChild);
    },
    after(...values) {
      const parent = this.parentNode;
      if (!parent) return;
      const set = new SafeSet(values);
      let next = this.nextSibling;
      while (next && set.has(next)) next = next.nextSibling;
      insertNode(parent, fromNodes(parent, values), next);
    },
    replaceWith(...values) {
      const parent = this.parentNode;
      if (!parent) return;
      const set = new SafeSet(values);
      let next = this.nextSibling;
      while (next && set.has(next)) next = next.nextSibling;
      const node = fromNodes(parent, values);
      if (this.parentNode === parent) parent.replaceChild(node, this); else insertNode(parent, node, next);
    },
    remove() { removeNode(this); }
  };
  function parentNodeMixin(proto) {
    expose(proto, ParentNode);
    accessor(proto, 'children', function () {
      const d = nodeInfo.get(this); return d.children ??= domCollection(() => n.els(d.id));
    });
    accessor(proto, 'childElementCount', function () { return n.els(requireNode(this)).length; });
    accessor(proto, 'firstElementChild', function () { return wrap(n.els(requireNode(this))[0]); });
    accessor(proto, 'lastElementChild', function () { const ids = n.els(requireNode(this)); return wrap(ids[ids.length - 1]); });
  }
  function childNodeMixin(proto) {
    expose(proto, ChildNode);
    accessor(proto, 'previousElementSibling', function () { return sibling(requireNode(this), n.ps); });
    accessor(proto, 'nextElementSibling', function () { return sibling(requireNode(this), n.nx); });
  }
  childNodeMixin(CharacterData.prototype);
  expose(DocumentType.prototype, ChildNode);
  function fromNodes(parent, values) {
    const doc = parent.nodeType === 9 ? parent : parent.ownerDocument;
    const nodes = arrayMap(values, v => unwrap(v) ? v : doc.createTextNode(String(v)));
    if (nodes.length === 1) return nodes[0];
    const frag = doc.createDocumentFragment();
    for (const node of nodes) insertNode(frag, node, null);
    return frag;
  }
  function validateInsertion(parent, child, ref, replaced = 0, replaceAll = false) {
    const pt = n.type(parent), ct = n.type(child);
    if (pt !== 1 && pt !== 9 && pt !== 11 || ![1,3,4,7,8,10,11].includes(ct) || n.hostOf(child) || (ct === 10 && pt !== 9)) {
      fail('HierarchyRequestError', 'This child cannot be inserted here');
    }
    for (let ancestor = parent; ancestor; ancestor = n.hostOf(n.root(ancestor))) {
      if (n.contains(child, ancestor)) fail('HierarchyRequestError', 'The new child contains its parent');
    }
    if (ref && n.par(ref) !== parent) fail('NotFoundError', 'The reference node is not a child of this node');
    if (pt !== 9) return;
    const incoming = ct === 11 ? n.kids(child) : [child];
    const existing = replaceAll ? [] : arrayFilter(n.kids(parent), id => id !== child && id !== replaced);
    const at = ref && existing.includes(ref) ? existing.indexOf(ref) : existing.length;
    let element = false, doctype = false;
    for (const list of [existing.slice(0, at), incoming, existing.slice(at)]) for (const id of list) {
      const k = n.type(id);
      if (k === 3 || k === 4 || k === 1 && element || k === 10 && (doctype || element)) fail('HierarchyRequestError', 'Invalid document children');
      if (k === 1) element = true;
      if (k === 10) doctype = true;
    }
  }
  function setCharacter(node, text, start = 0, count, added = text.length) {
    const id = requireNode(node);
    if (liveRanges.size) {
      count ??= n.data(id).length;
      adjustRangeBoundaries((boundary, pos) => boundary === node && pos > start ?
        [node, pos <= start + count ? start : pos + added - count] : null);
    }
    n.setData(id, text);
    changed(n.par(id));
  }
  function insertNode(parent, node, ref, inert = false) {
    const p = requireNode(parent), id = requireNode(node), r = ref == null ? 0 : requireNode(ref);
    if (id === r) {
      if (n.par(id) !== p) fail('NotFoundError', 'The reference node is not a child of this node');
      return node;
    }
    validateInsertion(p, id, r);
    const fragment = n.type(id) === 11;
    const oldParent = n.par(id);
    const leaving = oldParent ? collectRemoval(id, false) : null;
    const oldDoc = ownerId(id), newDoc = ownerId(p), connected = n.conn(p);
    const incoming = fragment && (oldDoc !== newDoc || liveRanges.size) ? n.kids(id) : null;
    const entries = fragment && connected ? scanInsertion(id) : null;
    if (inert) markInertScripts(id, fragment && connected ? entries : undefined);
    if (liveRanges.size && (!fragment || incoming.length)) {
      if (oldParent) adjustBeforeRemoval(node, wrap(oldParent), childIndex(node));
      else if (fragment) adjustRangeBoundaries((boundary) => {
        const bid = requireNode(boundary);
        return bid === id || n.contains(id, bid) ? [node,0] : null;
      });
      let index = r ? childIndex(ref) : nodeLength(parent);
      if (oldParent === p && childIndex(node) < index) index--;
      adjustRangeBoundaries((boundary, pos) => boundary === parent && pos > index ? [parent, pos + (fragment ? incoming.length : 1)] : null);
    }
    if (mutationPending) drainMutations();
    n.ins(p,id,r);
    if (oldDoc !== newDoc) {
      if (fragment) for (const child of incoming) adoptState(child, oldDoc, newDoc);
      else adoptState(id, oldDoc, newDoc);
    }
    removed(leaving);
    if (oldParent && oldParent !== p) changed(oldParent);
    changed(p);
    if (connected) inserted(fragment ? entries : scanInsertion(id));
    return node;
  }
  function removeNode(node) {
    const id = requireNode(node), parent = n.par(id);
    if (!parent) return;
    const affected = collectRemoval(id, false);
    const d = nodeInfo.get(node) ?? nodeInfo.get(wrap(id)), owner = ownerId(parent);
    if (owner !== docId) d.owner = owner;
    if (liveRanges.size) adjustBeforeRemoval(node, wrap(parent), childIndex(node));
    if (mutationPending) drainMutations();
    n.rm(id);
    removed(affected);
    changed(parent);
  }

  const attrInfo = new SafeWeakMap(), namedMaps = new SafeWeakMap();
  const XML = 'http://www.w3.org/XML/1998/namespace', XMLNS = 'http://www.w3.org/2000/xmlns/';
  const validName = /^[\p{L}_:\p{Nl}][\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\u00B7.:\-]*$/u;
  function checkedName(name) {
    name = String(name);
    if (!validName.test(name)) fail('InvalidCharacterError', 'Invalid name: ' + name);
    return name;
  }
  function qualified(ns, qname) {
    ns = ns == null ? '' : String(ns);
    qname = checkedName(qname);
    const pieces = qname.split(':');
    if (pieces.length > 2 || arraySome(pieces, p => !p || !validName.test(p))) fail('NamespaceError', 'Invalid qualified name: ' + qname);
    const local = pieces.pop(), prefix = pieces[0] || '';
    if ((prefix && !ns) || prefix === 'xml' && ns !== XML ||
      (prefix === 'xmlns' || qname === 'xmlns') !== (ns === XMLNS)) fail('NamespaceError', 'Invalid namespace for ' + qname);
    return {ns, prefix, local};
  }
  class Attr extends Node {
    constructor(key, info) { super(key); attrInfo.set(this, info); }
    get nodeType() { return 2; }
    get nodeName() { return this.name; }
    get nodeValue() { return this.value; }
    set nodeValue(v) { this.value = v == null ? '' : v; }
    get textContent() { return this.value; }
    set textContent(v) { this.nodeValue = v; }
    get ownerDocument() { return this.ownerElement?.ownerDocument || attrInfo.get(this).doc; }
    get ownerElement() { return attrInfo.get(this).owner; }
    get namespaceURI() { return attrInfo.get(this).ns || null; }
    get prefix() { return attrInfo.get(this).prefix || null; }
    get localName() { return attrInfo.get(this).local; }
    get name() { return this.prefix ? this.prefix + ':' + this.localName : this.localName; }
    get specified() { return true; }
    get value() {
      const {owner, ns, local, value} = attrInfo.get(this);
      return owner ? getQualified(owner, ns, local) ?? value : value;
    }
    set value(v) {
      const d = attrInfo.get(this); v = String(v);
      if (d.owner) {
        if (d.ns) d.owner.setAttributeNS(d.ns, this.name, v); else d.owner.setAttribute(this.name, v);
      } else d.value = v;
    }
    get parentNode() { return null; }
    get parentElement() { return null; }
    get firstChild() { return null; }
    get lastChild() { return null; }
    get previousSibling() { return null; }
    get nextSibling() { return null; }
    get childNodes() { return this.emptyNodes ??= collection([]); }
    get isConnected() { return false; }
    getRootNode() { return this; }
    hasChildNodes() { return false; }
    contains(node) { return node === this; }
    isEqualNode(node) { return node instanceof Attr && node.namespaceURI === this.namespaceURI && node.name === this.name && node.value === this.value; }
    cloneNode() { return makeAttr(this.ownerDocument, null, this.namespaceURI, this.prefix, this.localName, this.value); }
  }
  function makeAttr(doc, owner, ns, prefix, local, value) { return new Attr(token, {doc, owner, ns:ns || '', prefix:prefix || '', local, value}); }
  function getQualified(el, ns, local) { return ns ? n.attrNs(requireNode(el), ns, local) : n.attr(requireNode(el), local); }
  function attributeKey(ns, local) { return (ns || '') + '\0' + local; }
  function attrNode(el, ns, prefix, local, value) {
    const d = nodeInfo.get(el), map = d.attrNodes ??= new SafeMap(), key = attributeKey(ns, local);
    let attr = map.get(key);
    if (!attr) { attr = makeAttr(el.ownerDocument, el, ns, prefix, local, value); map.set(key, attr); }
    else attrInfo.get(attr).prefix = prefix || '';
    return attr;
  }
  function findAttr(el, name, ns, byNS) {
    const list = n.attrs(requireNode(el));
    if (!byNS) name = attrCase(el, name);
    for (let i = 0; i < list.length; i += 4) {
      const [uri, prefix, local, value] = list.slice(i, i + 4);
      if (byNS ? (uri || '') === ns && local === name : (prefix ? prefix + ':' + local : local) === name) return attrNode(el, uri, prefix, local, value);
    }
    return null;
  }
  function forgetAttr(el, ns, local, value) {
    const map = nodeInfo.get(el).attrNodes, key = attributeKey(ns, local), attr = map?.get(key);
    if (attr) {
      const d = attrInfo.get(attr);
      d.value = value ?? '';
      d.doc = el.ownerDocument;
      d.owner = null;
      map.delete(key);
    }
  }
  class NamedNodeMap {
    constructor(key) { illegal(key); }
    get length() { return n.attrs(requireNode(namedMaps.get(this))).length / 4; }
    item(index) {
      const el = namedMaps.get(this), list = n.attrs(requireNode(el)), i = (Number(index) >>> 0) * 4;
      return i < list.length ? attrNode(el, list[i], list[i+1], list[i+2], list[i+3]) : null;
    }
    getNamedItem(name) { return namedMaps.get(this).getAttributeNode(name); }
    getNamedItemNS(ns, local) { return namedMaps.get(this).getAttributeNodeNS(ns, local); }
    setNamedItem(attr) { return namedMaps.get(this).setAttributeNode(attr); }
    setNamedItemNS(attr) { return namedMaps.get(this).setAttributeNodeNS(attr); }
    removeNamedItem(name) {
      const el = namedMaps.get(this), attr = el.getAttributeNode(name);
      if (!attr) fail('NotFoundError', 'No such attribute');
      return el.removeAttributeNode(attr);
    }
    removeNamedItemNS(ns, local) {
      const el = namedMaps.get(this), attr = el.getAttributeNodeNS(ns, local);
      if (!attr) fail('NotFoundError', 'No such attribute');
      return el.removeAttributeNode(attr);
    }
    [Symbol.iterator]() { return functionCall(NodeList.prototype.values, this); }
  }
  function namedMap(el) {
    const raw = new NamedNodeMap(token);
    namedMaps.set(raw, el);
    const proxy = indexed(raw, () => raw.length, i => raw.item(i), k => raw.getNamedItem(k), () => el.getAttributeNames());
    namedMaps.set(proxy, el);
    return proxy;
  }
  const tokenLists = new SafeWeakMap();
  function tokenize(el, attr) { return [...new SafeSet(words(el.getAttribute(attr) || ''))]; }
  function validateToken(t) {
    t = String(t);
    if (!t) fail('SyntaxError', 'The token is empty');
    if (/[\t\n\f\r ]/.test(t)) fail('InvalidCharacterError', 'The token contains whitespace');
    return t;
  }
  class DOMTokenList {
    constructor(key) { illegal(key); }
    get length() { const {el, attr} = tokenLists.get(this); return tokenize(el, attr).length; }
    get value() { const {el, attr} = tokenLists.get(this); return el.getAttribute(attr) ?? ''; }
    set value(v) { const {el, attr} = tokenLists.get(this); el.setAttribute(attr, String(v)); }
    item(i) { const {el, attr} = tokenLists.get(this); return tokenize(el, attr)[Number(i) >>> 0] ?? null; }
    contains(key) { const {el, attr} = tokenLists.get(this); return tokenize(el, attr).includes(String(key)); }
    add(...keys) {
      const {el, attr} = tokenLists.get(this), list = new SafeSet(tokenize(el, attr));
      const valid = arrayMap(keys,validateToken);
      for (let i = 0; i < valid.length; i++) list.add(valid[i]);
      if (list.size || el.hasAttribute(attr)) this.value = [...list].join(' ');
    }
    remove(...keys) {
      const {el, attr} = tokenLists.get(this), list = new SafeSet(tokenize(el, attr));
      const valid = arrayMap(keys,validateToken);
      for (let i = 0; i < valid.length; i++) list.delete(valid[i]);
      if (el.hasAttribute(attr)) this.value = [...list].join(' ');
    }
    toggle(key, force) {
      key = validateToken(key);
      const has = this.contains(key);
      const on = arguments.length < 2 ? !has : !!force;
      if (on !== has) { if (on) this.add(key); else this.remove(key); }
      return on;
    }
    replace(oldValue, newValue) {
      oldValue = validateToken(oldValue); newValue = validateToken(newValue);
      const {el, attr} = tokenLists.get(this), list = tokenize(el, attr), i = list.indexOf(oldValue);
      if (i < 0) return false;
      list[i] = newValue; this.value = [...new SafeSet(list)].join(' ');
      return true;
    }
    supports(key) {
      const {el, attr} = tokenLists.get(this);
      if (attr === 'rel') return /^(alternate|author|bookmark|canonical|dns-prefetch|external|help|icon|license|manifest|modulepreload|next|nofollow|noopener|noreferrer|opener|pingback|preconnect|prefetch|preload|prev|search|stylesheet|tag)$/i.test(key);
      if (attr === 'sandbox' && el instanceof HTMLIFrameElement) return /^allow-(downloads|forms|modals|orientation-lock|pointer-lock|popups|popups-to-escape-sandbox|presentation|same-origin|scripts|storage-access-by-user-activation|top-navigation|top-navigation-by-user-activation|top-navigation-to-custom-protocols)$/.test(key);
      throw new TypeError('This token list has no supported tokens');
    }
    toString() { return this.value; }
    forEach(fn, thisArg) { functionCall(NodeList.prototype.forEach, this, fn, thisArg); }
    values() { return functionCall(NodeList.prototype.values, this); }
    keys() { return functionCall(NodeList.prototype.keys, this); }
    entries() { return functionCall(NodeList.prototype.entries, this); }
    [Symbol.iterator]() { return this.values(); }
  }
  function tokens(el, attr) {
    const ownLists = nodeInfo.get(el).tokenLists ??= new SafeMap();
    let list = ownLists.get(attr);
    if (!list) {
      const raw = new DOMTokenList(token), info = {el, attr};
      tokenLists.set(raw, info);
      list = indexed(raw, () => raw.length, i => raw.item(i));
      tokenLists.set(list, info);
      ownLists.set(attr, list);
    }
    return list;
  }
  class DOMStringMap { constructor(key) { illegal(key); } }
  const datasetProp = name => name.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
  const datasetAttr = key => 'data-' + key.replace(/[A-Z]/g, c => '-' + c.toLowerCase());
  function dataset(el) {
    const raw = new DOMStringMap(token);
    return indexed(raw, () => 0, () => null, k => el.getAttribute(datasetAttr(k)),
      () => arrayMap(arrayFilter(el.getAttributeNames(), k => k.startsWith('data-') && !/[A-Z]/.test(k)), datasetProp),
      (key, value) => {
        if (/-[a-z]/.test(key)) fail('SyntaxError', 'Invalid dataset property');
        el.setAttribute(datasetAttr(key), String(value)); return true;
      },
      key => { el.removeAttribute(datasetAttr(key)); return true; }, true);
  }
  function attrCase(el, key) {
    key = String(key);
    const lower = ascii(key);
    return lower !== key && el.namespaceURI === HTML && el.ownerDocument instanceof HTMLDocument ? lower : key;
  }
  const altBodyEvents = new SafeSet(names('afterprint beforeprint beforeunload blur error focus hashchange languagechange load message messageerror offline online pagehide pageshow popstate rejectionhandled resize scroll storage unhandledrejection unload'));
  function handlerTarget(el, type) { return el.localName === 'body' && altBodyEvents.has(type) && el.ownerDocument === document ? g : el; }
  function setContentHandler(el, name, content) {
    if (/^on[a-z]/.test(name)) setHandler(handlerTarget(el, name.slice(2)), name.slice(2), undefined, content);
  }
  function attributeChanged(el, ns, local, old, value) {
    const d = nodeInfo.get(el), id = d?.id ?? requireNode(el);
    S.xpath?.changed(id);
    if (!ns) {
      const tag = d?.local ?? n.name(id);
      if (local.startsWith('on')) setContentHandler(el,local,value);
      if (local === 'slot' || local === 'name' && tag === 'slot') changed(id);
      if (tag === 'style' && local === 'media' && el.isConnected) sheetChanged(id);
      else if (tag === 'link' && /^(href|rel|media|disabled|type)$/.test(local) && el.isConnected) n.link(id);
      else if (tag === 'iframe' && /^(src|srcdoc)$/.test(local) && el.isConnected) n.frame(id);
      else if (tag === 'script' && /^(src|type)$/.test(local) && el.isConnected) activateResource(id);
      else if (tag === 'img' && /^(src|srcset)$/.test(local)) {
        d.imageComplete = false;
        if (d.imageTimer !== undefined) { cancel(d.imageTimer); d.imageTimer = undefined; }
        if (!el.isConnected && value) d.imageTimer = macro(() => {
          d.imageTimer = undefined;
          if (!el.isConnected) {
            d.imageComplete = true;
            dispatch(el, new Event('load'));
          }
        });
      }
      if (local === 'open' && (old === null) !== (value === null)) {
        if (tag === 'details') queueToggle(el,old !== null,value !== null);
        if (tag === 'dialog' && value === null && modalDialogs.delete(el)) n.setModal?.(id,false);
      }
      if (local === 'popover' && value === null && popovers.delete(el)) {
        nodeInfo.get(el).popover = false;
        n.setPopoverOpen?.(id, false);
      }
      if (local === 'src' && tag === 'track') S.media?.sourceChanged(el);
      if (local === 'src' && el instanceof HTMLMediaElement && old !== value) el.load();
    }
    const custom = d?.custom;
    if (custom?.observed.has(local)) react(el, 'attributeChangedCallback', [local, old, value, ns || null]);
    scheduleMutations();
  }
  function assignedSlot(node) {
    const slot = n.slotOf(requireNode(node));
    return slot && n.shadowMode(n.root(slot)) !== 'closed' ? wrap(slot) : null;
  }
  function resolveURL(value, base = n.base()) { return n.url(String(value), base)?.[0] ?? String(value); }
  class Element extends Node {
    get localName() { return nodeInfo.get(this)?.local ?? n.name(requireNode(this)); }
    get namespaceURI() { const d = nodeInfo.get(this); return d ? d.ns || null : n.ns(requireNode(this)) || null; }
    get prefix() { return n.prefix(requireNode(this)) || null; }
    get tagName() { return this.nodeName; }
    get attributes() { const d = nodeInfo.get(this); return d.attributes ??= namedMap(this); }
    getAttributeNames() {
      const list = n.attrs(requireNode(this)), result = [];
      for (let i = 0; i < list.length; i += 4) arrayPush(result, list[i+1] ? list[i+1] + ':' + list[i+2] : list[i+2]);
      return result;
    }
    getAttribute(name) {
      name = attrCase(this, name);
      const value = n.attr(requireNode(this), name);
      return value ?? (this.namespaceURI !== HTML || name.includes(':') ? findAttr(this, name, '', false)?.value : null) ?? null;
    }
    getAttributeNS(ns, local) { return getQualified(this, ns == null ? '' : String(ns), String(local)) ?? null; }
    getAttributeNode(name) { return findAttr(this, String(name), '', false); }
    getAttributeNodeNS(ns, local) { return findAttr(this, String(local), ns == null ? '' : String(ns), true); }
    hasAttribute(name) { return this.getAttribute(name) !== null; }
    hasAttributeNS(ns, name) { return this.getAttributeNS(ns, name) !== null; }
    hasAttributes() { return n.attrs(requireNode(this)).length !== 0; }
    setAttribute(name, value) {
      name = checkedName(attrCase(this, name)); value = String(value);
      const id = requireNode(this), old = n.attr(id, name) ?? null;
      n.setAttr(id, name, value);
      attributeChanged(this, '', name, old, value);
    }
    setAttributeNS(ns, qname, value) {
      qname = String(qname); value = String(value);
      const {ns:uri, local, prefix} = qualified(ns, qname);
      const id = requireNode(this), old = getQualified(this, uri, local) ?? null;
      n.setAttrNs(id, uri, qname, value);
      const attr = nodeInfo.get(this).attrNodes?.get(attributeKey(uri, local));
      if (attr) attrInfo.get(attr).prefix = prefix;
      attributeChanged(this, uri, local, old, value);
    }
    removeAttribute(name) {
      name = attrCase(this, name);
      const id = requireNode(this), old = n.attr(id, name);
      if (old == null) {
        const attr = findAttr(this, name, '', false);
        if (attr?.namespaceURI) this.removeAttributeNS(attr.namespaceURI, attr.localName);
        return;
      }
      forgetAttr(this, '', name, old);
      n.rmAttr(id, name);
      attributeChanged(this, '', name, old, null);
    }
    removeAttributeNS(ns, local) {
      ns = ns == null ? '' : String(ns); local = String(local);
      const old = getQualified(this, ns, local);
      if (old == null) return;
      forgetAttr(this, ns, local, old);
      n.rmAttrNs(requireNode(this), ns, local);
      attributeChanged(this, ns, local, old, null);
    }
    toggleAttribute(name, force) {
      name = checkedName(attrCase(this, name));
      const has = this.hasAttribute(name), on = arguments.length === 1 ? !has : !!force;
      if (has !== on) { if (on) this.setAttribute(name, ''); else this.removeAttribute(name); }
      return on;
    }
    setAttributeNode(attr) { return this.setAttributeNodeNS(attr); }
    setAttributeNodeNS(attr) {
      const d = attrInfo.get(attr);
      if (!d) throw new TypeError('Expected an Attr');
      if (d.owner === this) return attr;
      if (d.owner) fail('InUseAttributeError', 'The attribute is already in use');
      const old = this.getAttributeNodeNS(d.ns, d.local), value = attr.value;
      if (old) forgetAttr(this, d.ns, d.local, old.value);
      d.owner = this;
      (nodeInfo.get(this).attrNodes ??= new SafeMap()).set(attributeKey(d.ns, d.local), attr);
      this.setAttributeNS(d.ns, attr.name, value);
      return old;
    }
    removeAttributeNode(attr) {
      if (attr?.ownerElement !== this) fail('NotFoundError', 'The attribute does not belong to this element');
      this.removeAttributeNS(attr.namespaceURI, attr.localName);
      return attr;
    }
    get classList() { return tokens(this, 'class'); }
    get slot() { return this.getAttribute('slot') ?? ''; }
    set slot(s) { this.setAttribute('slot', s); }
    get assignedSlot() { return assignedSlot(this); }
    get shadowRoot() {
      const id = n.shadowOf(requireNode(this));
      return id && n.shadowMode(id) === 'open' ? wrap(id) : null;
    }
    attachShadow(init) {
      if (!init || !/^(open|closed)$/.test(init.mode)) throw new TypeError('Invalid shadow root mode');
      const host = requireNode(this);
      if (this.namespaceURI !== HTML || (!this.localName.includes('-') && !/^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/.test(this.localName))) {
        fail('NotSupportedError', 'This element cannot host a shadow root');
      }
      const old = n.shadowOf(host);
      if (old) {
        if (n.shadowMode(old) === init.mode && !nodeInfo.get(wrap(old)).attached) {
          const root = wrap(old);
          root.replaceChildren();
          nodeInfo.get(root).attached = true;
          return root;
        }
        fail('NotSupportedError', 'This element already has a shadow root');
      }
      const id = n.shadow(host, String(init.mode));
      if (!id) fail('NotSupportedError', 'Unable to attach a shadow root');
      const root = associate(id, ownerId(host));
      const d = nodeInfo.get(root);
      d.attached = true; d.delegatesFocus = !!init.delegatesFocus; d.slotAssignment = init.slotAssignment === 'manual' ? 'manual' : 'named';
      d.clonable = !!init.clonable; d.serializable = !!init.serializable;
      return root;
    }
    matches(sel) {
      sel = String(sel);
      if (sel === ':popover-open') return !!nodeInfo.get(this).popover;
      if (sel === ':modal') return modalDialogs.has(this) && this.isConnected && this.open;
      return selectors(n.matches, requireNode(this), sel);
    }
    closest(sel) { return wrap(selectors(n.closest, requireNode(this), sel)); }
    getElementsByTagName(tag) { const id = requireNode(this); tag = String(tag); return domCollection(() => n.byTag(id,tag)); }
    getElementsByTagNameNS(ns, tag) {
      const id = requireNode(this); ns = ns == null ? '' : String(ns); tag = String(tag);
      return domCollection(() => arrayFilter(n.byTag(id,'*'),child => (ns === '*' || (n.ns(child) || '') === ns) && (tag === '*' || n.name(child) === tag)));
    }
    getElementsByClassName(value) { const id = requireNode(this); value = String(value); return domCollection(() => n.byClass(id,value)); }
    get innerHTML() { return n.html(requireNode(this)); }
    set innerHTML(markup) { setInner(this, markup); }
    get outerHTML() { return n.outer(requireNode(this)); }
    set outerHTML(markup) {
      const parent = this.parentNode;
      if (!parent) return;
      if (parent.nodeType === 9) fail('NoModificationAllowedError', 'Document children cannot be replaced with outerHTML');
      const fragment = makeFragment(this.parentElement || this, markup);
      const ref = this.nextSibling;
      removeNode(this);
      insertNode(parent, fragment, ref, true);
    }
    insertAdjacentElement(position, element) {
      if (!(element instanceof Element)) throw new TypeError('Expected an Element');
      return adjacent(this, position, element, false);
    }
    insertAdjacentText(position, text) { adjacent(this, position, this.ownerDocument.createTextNode(String(text)), false); }
    insertAdjacentHTML(position, markup) {
      position = ascii(String(position));
      const context = /^(beforebegin|afterend)$/.test(position) ? this.parentElement : this;
      if (!context) fail('NoModificationAllowedError', 'The insertion position has no element context');
      adjacent(this, position, makeFragment(context, markup), true);
    }
    getBoundingClientRect() { return rectFor(this); }
    getClientRects() { return rectList(this); }
    animate(keyframes, options) { loadLazy('misc'); return S.domUtilities.animate(this,keyframes,options); }
    getAnimations(options) { loadLazy('misc'); return S.domUtilities.animations(this,!!options?.subtree); }
    get clientWidth() { return Math.round(this.getBoundingClientRect().width); }
    get clientHeight() { return Math.round(this.getBoundingClientRect().height); }
    get clientTop() { return 0; }
    get clientLeft() { return 0; }
    get scrollHeight() { return this.clientHeight; }
    get scrollWidth() { return this.clientWidth; }
    get scrollTop() { return nodeInfo.get(this).scrollTop || 0; }
    set scrollTop(value) { scrollElement(this, this.scrollLeft, Number(value) || 0); }
    get scrollLeft() { return nodeInfo.get(this).scrollLeft || 0; }
    set scrollLeft(value) { scrollElement(this, Number(value) || 0, this.scrollTop); }
    scrollTo(x, y) { const [left, top] = scrollArgs(x, y, this.scrollLeft, this.scrollTop); scrollElement(this, left, top); }
    scroll(x, y) { this.scrollTo(x, y); }
    scrollBy(x, y) { const [left, top] = scrollArgs(x, y); scrollElement(this, this.scrollLeft + left, this.scrollTop + top); }
    scrollIntoView() { const rect = this.getBoundingClientRect(); g.scrollTo(g.scrollX, rect.top + g.scrollY); }
    setPointerCapture(pointerId) { setPointerCapture(this, pointerId); }
    releasePointerCapture(pointerId) { releasePointerCapture(this, pointerId); }
    hasPointerCapture(pointerId) { return captures.get(Number(pointerId)) === this; }
  }
  parentNodeMixin(Element.prototype);
  childNodeMixin(Element.prototype);
  Element.prototype.webkitMatchesSelector = Element.prototype.matches;
  function makeFragment(context, markup) {
    const id = requireNode(context);
    return associate(n.frag(markup == null ? '' : String(markup), id), ownerId(id));
  }
  function setInner(el, markup, context = el) {
    const fragment = makeFragment(context, markup);
    while (el.firstChild) removeNode(el.firstChild);
    insertNode(el, fragment, null, true);
  }
  function adjacent(el, position, node, inert) {
    switch (ascii(String(position))) {
      case 'beforebegin': return el.parentElement ? insertNode(el.parentElement, node, el, inert) : null;
      case 'afterbegin': return insertNode(el, node, el.firstChild, inert);
      case 'beforeend': return insertNode(el, node, null, inert);
      case 'afterend': return el.parentElement ? insertNode(el.parentElement, node, el.nextSibling, inert) : null;
      default: fail('SyntaxError', 'Invalid insertion position');
    }
  }
  const construction = [];
  class HTMLElement extends Element {
    constructor() {
      super(token);
      const frame = construction[construction.length - 1];
      if (frame && frame.ctor === new.target && !frame.used) {
        frame.used = true;
        objectSetPrototypeOf(frame.el, new.target.prototype);
        return frame.el;
      }
      const definition = customByClass.get(new.target);
      if (!definition) throw new TypeError('Illegal constructor');
      const el = wrap(n.mkEl(HTML, definition.base));
      objectSetPrototypeOf(el, new.target.prototype);
      nodeInfo.get(el).custom = definition;
      n.defineMark?.(requireNode(el));
      if (definition.name !== definition.base) n.setAttr(requireNode(el), 'is', definition.name);
      return el;
    }
    get style() { const d = nodeInfo.get(this); return d.style ??= inlineStyle(this); }
    set style(value) { this.style.cssText = value; }
    get dataset() { const d = nodeInfo.get(this); return d.dataset ??= dataset(this); }
    get innerText() { return visibleText(this); }
    set innerText(value) { setVisibleText(this, value); }
    get outerText() { return this.innerText; }
    set outerText(value) {
      if (!this.parentNode) fail('NoModificationAllowedError', 'The element has no parent');
      const frag = this.ownerDocument.createDocumentFragment();
      setVisibleText(frag, value);
      this.replaceWith(frag);
    }
    get isContentEditable() { return !!editingHost(this); }
    get contentEditable() {
      const value = this.getAttribute('contenteditable');
      if (value == null) return 'inherit';
      const key = ascii(value);
      return key === '' ? 'true' : /^(true|false|plaintext-only)$/.test(key) ? key : 'inherit';
    }
    set contentEditable(value) {
      value = ascii(String(value));
      if (value === 'inherit') this.removeAttribute('contenteditable');
      else if (/^(true|false|plaintext-only)$/.test(value)) this.setAttribute('contenteditable', value);
      else fail('SyntaxError', 'Invalid contentEditable state');
    }
    get offsetWidth() { return Math.round(this.getBoundingClientRect().width); }
    get offsetHeight() { return Math.round(this.getBoundingClientRect().height); }
    get offsetTop() { return Math.round(this.getBoundingClientRect().top - (this.offsetParent?.getBoundingClientRect().top || 0)); }
    get offsetLeft() { return Math.round(this.getBoundingClientRect().left - (this.offsetParent?.getBoundingClientRect().left || 0)); }
    get offsetParent() { return n.hidden(requireNode(this)) || this === this.ownerDocument.body ? null : this.parentElement; }
    focus(options) { focusNode(this, false, options); }
    blur() { if (deepActive(this.ownerDocument) === this) focusNode(null, false); }
    click() {
      if (n.disabled(requireNode(this))) return;
      const d = nodeInfo.get(this);
      if (d.clicking) return;
      d.clicking = true;
      try { activateClick(this, {button:0, detail:0}, false); } finally { d.clicking = false; }
    }
    get popover() { const value = this.getAttribute('popover'); return value == null ? null : value === '' || ascii(value) === 'auto' ? 'auto' : ascii(value) === 'hint' ? 'hint' : 'manual'; }
    set popover(value) { if (value == null) this.removeAttribute('popover'); else this.setAttribute('popover', value); }
    showPopover(options) { togglePopover(this, true, options?.source); }
    hidePopover() { togglePopover(this, false); }
    togglePopover(options) {
      const open = !!nodeInfo.get(this).popover;
      return togglePopover(this, typeof options === 'boolean' ? options : options?.force ?? !open, options?.source);
    }
    attachInternals() { return attachInternals(this); }
  }
  class SVGElement extends Element {
    get ownerSVGElement() { return this.parentElement?.closest('svg') || null; }
    get viewportElement() { return this.ownerSVGElement; }
    get style() { const d = nodeInfo.get(this); return d.style ??= inlineStyle(this); }
    set style(value) { this.style.cssText = value; }
    get dataset() { const d = nodeInfo.get(this); return d.dataset ??= dataset(this); }
    get className() { const d = nodeInfo.get(this); return d.animatedClass ??= new SVGAnimatedString(this, 'class'); }
    getBBox() { return rectFor(this); }
    focus(options) { focusNode(this, false, options); }
    blur() { if (deepActive(this.ownerDocument) === this) focusNode(null, false); }
  }
  class SVGAnimatedString {
    constructor(el, attr) { this.el = el; this.attr = attr; }
    get baseVal() { return this.el.getAttribute(this.attr) || ''; }
    set baseVal(value) { this.el.setAttribute(this.attr, value); }
    get animVal() { return this.baseVal; }
  }
  const SVGSVGElement = namedClass('SVGSVGElement', SVGElement);
  const svgClasses = new SafeMap([['svg', SVGSVGElement]]);
  for (const [tagName, iface] of objectEntries({a:'SVGAElement',g:'SVGGElement',path:'SVGPathElement',rect:'SVGRectElement',circle:'SVGCircleElement',
    text:'SVGTextElement',image:'SVGImageElement',use:'SVGUseElement',line:'SVGLineElement',polyline:'SVGPolylineElement',
    polygon:'SVGPolygonElement',ellipse:'SVGEllipseElement',defs:'SVGDefsElement',foreignObject:'SVGForeignObjectElement'})) {
    svgClasses.set(tagName, namedClass(iface, SVGElement));
  }
  function reflect(proto, table) {
    for (const [key, spec] of objectEntries(table)) {
      const [attribute, mode = 'string', defaults] = arrayIsArray(spec) ? spec : [spec];
      accessor(proto, key, function () {
        const v = this.getAttribute(attribute);
        switch (mode) {
          case 'boolean': return v !== null;
          case 'url': return v == null ? '' : resolveURL(v, this.baseURI);
          case 'number': return v != null && /^[-+]?\d+/.test(v.trim()) ? parseInt(v, 10) : typeof defaults === 'function' ? defaults(this) : defaults;
          case 'enum': { const normalized = ascii(v ?? ''); return defaults[0].includes(normalized) ? normalized : defaults[1]; }
          case 'nullable': return v;
          default: return v ?? defaults ?? '';
        }
      }, function (value) {
        if (mode === 'boolean') this.toggleAttribute(attribute, !!value);
        else if (mode === 'nullable' && value == null) this.removeAttribute(attribute);
        else if (mode === 'number') this.setAttribute(attribute, Number(value) >> 0);
        else this.setAttribute(attribute, value);
      });
    }
  }
  function reflectionWords(proto, str, mode) {
    const table = objectCreate(null);
    for (const key of words(str)) table[key] = [ascii(key), mode];
    reflect(proto, table);
  }
  reflect(Element.prototype, {id:'id', className:'class'});
  accessor(Element.prototype, 'part', function () { return tokens(this, 'part'); }, function (value) { this.setAttribute('part', value); });
  reflectionWords(HTMLElement.prototype, 'title lang dir accessKey nonce', 'string');
  reflectionWords(HTMLElement.prototype, 'inert autofocus spellcheck', 'boolean');
  reflect(HTMLElement.prototype, {tabIndex:['tabindex','number', el => focusableByDefault(el) ? 0 : -1],
    translate:['translate','enum',[['yes','no'],'yes']]});
  accessor(HTMLElement.prototype, 'hidden', function () { const v = this.getAttribute('hidden'); return v === 'until-found' ? v : v != null; }, function (v) {
    if (v === 'until-found') this.setAttribute('hidden', v); else this.toggleAttribute('hidden', !!v);
  });
  reflect(SVGElement.prototype, {tabIndex:['tabindex','number',-1]});
  for (const key of words('role ariaAtomic ariaAutoComplete ariaBrailleLabel ariaBrailleRoleDescription ariaBusy ariaChecked ariaColCount ariaColIndex ariaColIndexText ariaColSpan ariaCurrent ariaDescription ariaDisabled ariaExpanded ariaHasPopup ariaHidden ariaInvalid ariaKeyShortcuts ariaLabel ariaLevel ariaLive ariaModal ariaMultiLine ariaMultiSelectable ariaOrientation ariaPlaceholder ariaPosInSet ariaPressed ariaReadOnly ariaRequired ariaRoleDescription ariaRowCount ariaRowIndex ariaRowIndexText ariaRowSpan ariaSelected ariaSetSize ariaSort ariaValueMax ariaValueMin ariaValueNow ariaValueText')) {
    reflect(Element.prototype, {[key]:[key === 'role' ? 'role' : 'aria-' + ascii(key.slice(4)), 'nullable']});
  }
  defHandler(HTMLElement.prototype, globalHandlers);
  defHandler(SVGElement.prototype, globalHandlers);
  const HTMLUnknownElement = namedClass('HTMLUnknownElement', HTMLElement);
  const htmlInterfaces = {HTMLUnknownElement};
  function htmlType(name, tags, cls, base = HTMLElement) {
    const C = namedClass(name, base, cls);
    htmlInterfaces[name] = C;
    for (const key of words(tags)) elementClasses.set(key, C);
    return C;
  }
  function optionsOf(select) { return n.byTag(requireNode(select), 'option'); }
  function selectedIndex(select) { return arrayFindIndex(optionsOf(select), id => n.optSel(id)); }
  function formOf(el) { return wrap(n.formOwner(requireNode(el))); }
  function formControls(form) {
    const id = requireNode(form);
    const root = n.root(id);
    const ids = n.qsa(root === id ? id : root, 'button,fieldset,input,object,output,select,textarea');
    const result = arrayFilter(ids, child => n.formOwner(child) === id && !(n.name(child) === 'input' && ascii(n.attr(child, 'type') ?? '') === 'image'));
    if (customByName.size) for (const el of customControls) if (formOfCustom(el) === form) arrayPush(result, requireNode(el));
    if (customControls.size && result.length > 1) arraySort(result, n.cmp);
    return result;
  }
  class RadioNodeList extends NodeList {
    get value() {
      for (const radio of this) if (radio instanceof HTMLInputElement && radio.type === 'radio' && radio.checked) return radio.value;
      return '';
    }
    set value(value) {
      for (const radio of this) if (radio instanceof HTMLInputElement && radio.type === 'radio' && radio.value === String(value)) { radio.checked = true; break; }
    }
  }
  function namedControl(form, key) {
    key = String(key);
    if (!key) return null;
    const get = () => arrayFilter(formControls(form), id => n.attr(id, 'id') === key || n.attr(id, 'name') === key);
    const list = get();
    if (list.length < 2) return wrap(list[0]);
    const radio = collection(get);
    objectSetPrototypeOf(radio, RadioNodeList.prototype);
    return radio;
  }
  class HTMLFormControlsCollection extends HTMLCollection {}
  const HTMLFormElement = htmlType('HTMLFormElement', 'form', class extends HTMLElement {
    get elements() {
      const d = nodeInfo.get(this);
      if (!d.elements) {
        d.elements = collection(() => formControls(this), true, key => this.elements.namedItem(key));
        objectSetPrototypeOf(d.elements, HTMLFormControlsCollection.prototype);
        collectionData.get(d.elements).form = this;
      }
      return d.elements;
    }
    get length() { return this.elements.length; }
    get action() { const v = this.getAttribute('action'); return v ? resolveURL(v, this.baseURI) : this.ownerDocument.URL; }
    set action(v) { this.setAttribute('action', v); }
    checkValidity() { return validateForm(this, false); }
    reportValidity() { return validateForm(this, false); }
    requestSubmit(submitter) {
      if (submitter != null) {
        if (!isSubmitter(submitter)) throw new TypeError('Expected a submit button');
        if (formOf(submitter) !== this) fail('NotFoundError', 'The submitter belongs to another form');
      }
      submitForm(this, submitter ?? null, false, false);
    }
    submit() { submitForm(this, null, false, true); }
    reset() { resetForm(this, false); }
  });
  HTMLFormControlsCollection.prototype.namedItem = function (key) { return namedControl(collectionData.get(this).form, key); };
  const inputTypes = names('hidden text search tel url email password date month week time datetime-local number range color checkbox radio file submit image reset button');
  const textTypes = new SafeSet(names('text search tel url password'));
  const fillTypes = new SafeSet(names('text search tel url password email number date month week time datetime-local color range'));
  function getSelectionState(el) {
    const d = nodeInfo.get(el);
    return d.selection ??= {start:0, end:0, direction:'none'};
  }
  function hasTextSelection(el) { return el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement && textTypes.has(el.type); }
  function setSelection(el, start, end, direction) {
    if (!hasTextSelection(el)) fail('InvalidStateError', 'This input type does not have text selection');
    const d = getSelectionState(el), len = el.value.length;
    end = Math.min(Number(end) >>> 0, len);
    start = Math.min(Number(start) >>> 0, end);
    d.start = start; d.end = end; d.direction = /^(forward|backward)$/.test(direction) ? direction : 'none';
  }
  function setControlValue(el, value) {
    const id = requireNode(el);
    const old = n.val(id);
    n.setVal(id, value);
    if (old !== n.val(id) && hasTextSelection(el)) setSelection(el, el.value.length, el.value.length, 'none');
  }
  function setRangeText(el, replacement, start, end, mode) {
    if (!hasTextSelection(el)) fail('InvalidStateError', 'This input type does not have text selection');
    const oldStart = el.selectionStart, oldEnd = el.selectionEnd, old = el.value;
    replacement = String(replacement); start = start === undefined ? oldStart : Number(start) >>> 0; end = end === undefined ? oldEnd : Number(end) >>> 0;
    if (start > end) fail('IndexSizeError', 'The start is after the end');
    start = Math.min(start, old.length); end = Math.min(end, old.length);
    el.value = old.slice(0, start) + replacement + old.slice(end);
    const finish = start + replacement.length, delta = finish - end;
    if (mode === 'select') setSelection(el, start, finish);
    else if (mode === 'start') setSelection(el, start, start);
    else if (mode === 'end') setSelection(el, finish, finish);
    else setSelection(el, oldStart > end ? oldStart + delta : oldStart > start ? start : oldStart,
      oldEnd > end ? oldEnd + delta : oldEnd > start ? finish : oldEnd);
  }
  function textControlMix(proto) {
    accessor(proto, 'selectionStart', function () { return hasTextSelection(this) ? Math.min(this.value.length, getSelectionState(this).start) : null; },
      function (v) { setSelection(this, v, Math.max(Number(v) >>> 0, this.selectionEnd), this.selectionDirection); });
    accessor(proto, 'selectionEnd', function () { return hasTextSelection(this) ? Math.min(this.value.length, getSelectionState(this).end) : null; },
      function (v) { setSelection(this, this.selectionStart, v, this.selectionDirection); });
    accessor(proto, 'selectionDirection', function () { return hasTextSelection(this) ? getSelectionState(this).direction : null; },
      function (v) { setSelection(this, this.selectionStart, this.selectionEnd, v); });
    expose(proto, {
      setSelectionRange(start, end, dir) { setSelection(this, start, end, dir); },
      setRangeText(replacement, start, end, mode) { setRangeText(this, replacement, start, end, mode); },
      select() {
        if (!hasTextSelection(this)) return;
        setSelection(this, 0, this.value.length);
        dispatch(this, new Event('select', {bubbles:true}));
      }
    });
  }
  const HTMLInputElement = htmlType('HTMLInputElement', 'input', class extends HTMLElement {
    get value() { return this.type === 'file' ? (this.files[0] ? 'C:\\fakepath\\' + this.files[0].name : '') : n.val(requireNode(this)); }
    set value(value) {
      value = value == null ? '' : String(value);
      if (this.type === 'file' && value) fail('InvalidStateError', 'A file input value can only be cleared');
      setControlValue(this, this.type === 'file' ? '' : sanitizeInput(this, value));
    }
    get checked() { return n.chk(requireNode(this)); }
    set checked(value) { n.setChk(requireNode(this), !!value); scheduleMutations(); }
    get indeterminate() { return n.indet(requireNode(this)); }
    set indeterminate(value) { n.setIndet(requireNode(this), !!value); }
    get files() { return this.type === 'file' ? fileList(this) : null; }
    set files(value) {
      if (value !== null && !(value instanceof FileList)) throw new TypeError('Expected a FileList');
      if (this.type === 'file' && value !== null) nodeInfo.get(this).assignedFiles = value;
    }
    get valueAsNumber() {
      const v = this.value;
      if (!v) return NaN;
      if (/^(date|datetime-local|month)$/.test(this.type)) return Date.parse(v.length === 7 ? v + '-01' : this.type === 'datetime-local' ? v + 'Z' : v);
      if (this.type === 'time') { const [h, m, s] = arrayMap(v.split(':'), Number); return (h * 3600 + m * 60 + (s || 0)) * 1000; }
      return /^(number|range)$/.test(this.type) ? Number(v) : NaN;
    }
    set valueAsNumber(value) {
      value = Number(value);
      if (!/^(number|range|date|datetime-local|month|time|week)$/.test(this.type)) fail('InvalidStateError', 'This input type has no numeric value');
      if (Number.isNaN(value)) this.value = '';
      else if (!Number.isFinite(value)) throw new TypeError('Invalid number');
      else if (/^(number|range)$/.test(this.type)) this.value = String(value);
      else {
        const iso = new Date(value).toISOString();
        this.value = this.type === 'date' ? iso.slice(0, 10) : this.type === 'month' ? iso.slice(0, 7) : this.type === 'time' ? iso.slice(11, 23) : iso.slice(0, 23);
      }
    }
    get valueAsDate() { return /^(date|month|time|week)$/.test(this.type) && Number.isFinite(this.valueAsNumber) ? new Date(this.valueAsNumber) : null; }
    set valueAsDate(value) { this.valueAsNumber = value == null ? NaN : Number(value); }
    get list() {
      const id = this.getAttribute('list');
      const el = id ? this.ownerDocument.getElementById(id) : null;
      return el?.localName === 'datalist' ? el : null;
    }
    get labels() { return labelsOf(this); }
    stepUp(amount = 1) { stepInput(this, Number(amount)); }
    stepDown(amount = 1) { stepInput(this, -Number(amount)); }
  });
  const HTMLTextAreaElement = htmlType('HTMLTextAreaElement', 'textarea', class extends HTMLElement {
    get value() { return n.val(requireNode(this)); }
    set value(value) { setControlValue(this, String(value ?? '').replace(/\r\n?/g, '\n')); }
    get defaultValue() { return this.textContent; }
    set defaultValue(value) { this.textContent = value; }
    get textLength() { return this.value.length; }
    get type() { return 'textarea'; }
    get labels() { return labelsOf(this); }
  });
  textControlMix(HTMLInputElement.prototype);
  textControlMix(HTMLTextAreaElement.prototype);
  function sanitizeInput(el, value) {
    const type = el.type;
    if (textTypes.has(type) || type === 'email') {
      value = value.replace(/[\r\n]/g, '');
      if (type === 'url' || type === 'email') value = value.trim();
      return value;
    }
    if (type === 'number') return value && Number.isFinite(Number(value)) && !/^\s|\s$|^[+]|0x/i.test(value) ? value : '';
    if (type === 'color') return /^#[0-9a-f]{6}$/i.test(value) ? ascii(value) : '#000000';
    return value;
  }
  function stepInput(el, count) {
    const step = el.step === 'any' ? NaN : el.step === '' ? 1 : Number(el.step);
    if (!Number.isFinite(step) || !/^(number|range|date|time|week|month|datetime-local)$/.test(el.type)) fail('InvalidStateError', 'This input type cannot be stepped');
    const min = el.min === '' ? -Infinity : Number(el.min), max = el.max === '' ? Infinity : Number(el.max);
    el.valueAsNumber = Math.min(max, Math.max(min, (el.valueAsNumber || 0) + step * count));
  }
  const HTMLButtonElement = htmlType('HTMLButtonElement', 'button', class extends HTMLElement {
    get value() { return this.getAttribute('value') ?? ''; }
    set value(v) { this.setAttribute('value', v); }
    get labels() { return labelsOf(this); }
  });
  class HTMLOptionsCollection extends HTMLCollection {
    get selectedIndex() { return collectionData.get(this).select.selectedIndex; }
    set selectedIndex(v) { collectionData.get(this).select.selectedIndex = v; }
    get length() { return super.length; }
    set length(value) { resizeOptions(collectionData.get(this).select, value); }
    add(option, before) { collectionData.get(this).select.add(option, before); }
    remove(i) { collectionData.get(this).select.remove(i); }
  }
  function resizeOptions(select, value) {
    const length = Number(value) >>> 0;
    if (length > 100000) fail('IndexSizeError', 'The requested options collection is too large');
    const ids = optionsOf(select);
    for (let i = ids.length; i > length;) removeNode(wrap(ids[--i]));
    for (let i = ids.length; i < length; i++) select.appendChild(select.ownerDocument.createElement('option'));
  }
  const HTMLSelectElement = htmlType('HTMLSelectElement', 'select', class extends HTMLElement {
    get type() { return this.multiple ? 'select-multiple' : 'select-one'; }
    get value() { return n.val(requireNode(this)); }
    set value(v) { n.setVal(requireNode(this), String(v)); }
    get selectedIndex() { return selectedIndex(this); }
    set selectedIndex(i) {
      const ids = optionsOf(this); i = Number(i) | 0;
      for (let k = 0; k < ids.length; k++) if (k !== i) n.setOptSel(ids[k], false);
      if (i >= 0 && i < ids.length) n.setOptSel(ids[i], true);
    }
    get options() {
      const d = nodeInfo.get(this);
      if (!d.options) {
        d.options = domCollection(() => optionsOf(this));
        objectSetPrototypeOf(d.options, HTMLOptionsCollection.prototype);
        collectionData.get(d.options).select = this;
      }
      return d.options;
    }
    get selectedOptions() { const d = nodeInfo.get(this); return d.selectedOptions ??= collection(() => arrayFilter(optionsOf(this), id => n.optSel(id)), true); }
    get length() { return this.options.length; }
    set length(value) { this.options.length = value; }
    get labels() { return labelsOf(this); }
    add(option, before = null) {
      if (!(option instanceof HTMLOptionElement || option instanceof HTMLOptGroupElement)) throw new TypeError('Expected an option or optgroup');
      if (typeof before === 'number') before = this.item(before);
      if (before && !this.contains(before)) fail('NotFoundError', 'The reference is not in this select');
      insertNode(before?.parentNode || this, option, before);
    }
    remove(i) {
      if (!arguments.length) removeNode(this); else this.item(i)?.remove();
    }
    item(i) { return this.options.item(i); }
    namedItem(name) { return this.options.namedItem(name); }
  });
  const HTMLOptionElement = htmlType('HTMLOptionElement', 'option', class extends HTMLElement {
    get selected() { return n.optSel(requireNode(this)); }
    set selected(value) { n.setOptSel(requireNode(this), !!value); }
    get value() { return this.getAttribute('value') ?? this.text; }
    set value(v) { this.setAttribute('value', v); }
    get label() { return this.getAttribute('label') ?? this.text; }
    set label(v) { this.setAttribute('label', v); }
    get index() { return this.closest('select') ? optionsOf(this.closest('select')).indexOf(requireNode(this)) : 0; }
    get text() { return words(this.textContent).join(' '); }
    set text(value) { this.textContent = value; }
    get form() { return formOf(this) || this.closest('select')?.form || null; }
  });
  const HTMLOptGroupElement = htmlType('HTMLOptGroupElement', 'optgroup');
  const HTMLFieldSetElement = htmlType('HTMLFieldSetElement', 'fieldset', class extends HTMLElement {
    get elements() { const d = nodeInfo.get(this); return d.elements ??= domCollection(() => n.qsa(d.id,'button,fieldset,input,object,output,select,textarea')); }
    get type() { return 'fieldset'; }
  });
  const HTMLLabelElement = htmlType('HTMLLabelElement', 'label', class extends HTMLElement {
    get control() {
      const name = this.getAttribute('for');
      if (name != null) {
        const control = this.getRootNode().getElementById?.(name) ?? null;
        return labelable(control) ? control : null;
      }
      return arrayFind(arrayFrom(this.querySelectorAll('button,input,meter,output,progress,select,textarea')), labelable) ?? null;
    }
    get form() { return this.control?.form ?? null; }
  });
  function labelable(el) { return !!el && (el.namespaceURI === HTML && /^(button|input|meter|output|progress|select|textarea)$/.test(el.localName) && el.type !== 'hidden' || nodeInfo.get(el)?.custom?.formAssociated); }
  function labelsOf(el) {
    const d = nodeInfo.get(el);
    if (!labelable(el)) return null;
    return d.labels ??= collection(() => arrayFilter(n.byTag(n.root(d.id), 'label'), id => wrap(id).control === el));
  }
  const HTMLDataListElement = htmlType('HTMLDataListElement', 'datalist', class extends HTMLElement {
    get options() { return this.getElementsByTagName('option'); }
  });
  const HTMLOutputElement = htmlType('HTMLOutputElement', 'output', class extends HTMLElement {
    get type() { return 'output'; }
    get value() { return this.textContent; }
    set value(v) { const d = nodeInfo.get(this); d.defaultValue ??= this.textContent; this.textContent = v; }
    get defaultValue() { return nodeInfo.get(this).defaultValue ?? this.textContent; }
    set defaultValue(v) { const d = nodeInfo.get(this); if (d.defaultValue === undefined) this.textContent = v; else d.defaultValue = String(v); }
    get htmlFor() { return tokens(this, 'for'); }
    get labels() { return labelsOf(this); }
  });
  const buttonTypes = ['submit','reset','button'];
  const formMethods = ['get','post','dialog'];
  const formEncodings = ['application/x-www-form-urlencoded','multipart/form-data','text/plain'];
  reflect(HTMLFormElement.prototype, {acceptCharset:'accept-charset', name:'name', target:'target', noValidate:['novalidate','boolean'],
    method:['method','enum',[formMethods,'get']], enctype:['enctype','enum',[formEncodings,formEncodings[0]]], encoding:['enctype','enum',[formEncodings,formEncodings[0]]]});
  for (const C of [HTMLInputElement, HTMLTextAreaElement, HTMLButtonElement, HTMLSelectElement, HTMLFieldSetElement, HTMLOutputElement]) {
    accessor(C.prototype, 'form', function () { return formOf(this); });
    reflectionWords(C.prototype, 'name', 'string');
  }
  for (const C of [HTMLInputElement, HTMLTextAreaElement, HTMLButtonElement, HTMLSelectElement, HTMLFieldSetElement, HTMLOptionElement, HTMLOptGroupElement]) reflectionWords(C.prototype, 'disabled', 'boolean');
  for (const C of [HTMLInputElement, HTMLTextAreaElement, HTMLSelectElement]) reflectionWords(C.prototype, 'required', 'boolean');
  for (const C of [HTMLInputElement, HTMLTextAreaElement]) {
    reflectionWords(C.prototype, 'placeholder autocomplete dirName', 'string');
    reflectionWords(C.prototype, 'readOnly', 'boolean');
    reflect(C.prototype, {maxLength:['maxlength','number',-1], minLength:['minlength','number',-1]});
  }
  for (const C of [HTMLInputElement, HTMLButtonElement]) reflect(C.prototype, {formAction:['formaction','url'], formTarget:'formtarget',
    formNoValidate:['formnovalidate','boolean'], formMethod:['formmethod','enum',[formMethods,'get']], formEnctype:['formenctype','enum',[formEncodings,formEncodings[0]]],
    popoverTargetAction:['popovertargetaction','enum',[['hide','show','toggle'],'toggle']], command:'command'});
  reflect(HTMLInputElement.prototype, {type:['type','enum',[inputTypes,'text']], defaultValue:'value', defaultChecked:['checked','boolean'],
    multiple:['multiple','boolean'], size:['size','number',20], pattern:'pattern', accept:'accept', min:'min', max:'max', step:'step',
    src:['src','url'], alt:'alt', capture:'capture', inputMode:'inputmode', enterKeyHint:'enterkeyhint'});
  reflect(HTMLTextAreaElement.prototype, {cols:['cols','number',20], rows:['rows','number',2], wrap:'wrap'});
  reflect(HTMLSelectElement.prototype, {multiple:['multiple','boolean'], size:['size','number',0], autocomplete:'autocomplete'});
  reflect(HTMLButtonElement.prototype, {type:['type','enum',[buttonTypes,'submit']]});
  reflect(HTMLOptionElement.prototype, {defaultSelected:['selected','boolean']});
  reflect(HTMLOptGroupElement.prototype, {label:'label'});
  reflect(HTMLLabelElement.prototype, {htmlFor:'for'});
  for (const C of [HTMLInputElement, HTMLButtonElement]) for (const [key, attr] of [['popoverTargetElement','popovertarget'], ['commandForElement','commandfor']]) {
    accessor(C.prototype, key, function () {
      const explicit = nodeInfo.get(this)[key];
      return explicit === undefined ? this.getRootNode().getElementById?.(this.getAttribute(attr) || '') ?? null : explicit;
    }, function (v) {
      if (v !== null && !(v instanceof Element)) throw new TypeError('Expected an Element');
      nodeInfo.get(this)[key] = v; this.removeAttribute(attr);
    });
  }
  const HTMLAnchorElement = htmlType('HTMLAnchorElement', 'a', class extends HTMLElement {
    get text() { return this.textContent; }
    set text(v) { this.textContent = v; }
    toString() { return this.href; }
    get relList() { return tokens(this, 'rel'); }
  });
  const HTMLAreaElement = htmlType('HTMLAreaElement', 'area', class extends HTMLElement {
    toString() { return this.href; }
    get relList() { return tokens(this, 'rel'); }
  });
  for (const C of [HTMLAnchorElement, HTMLAreaElement]) {
    reflect(C.prototype, {href:['href','url']});
    reflectionWords(C.prototype, 'target download rel hreflang type ping referrerPolicy name', 'string');
    for (const [i, key] of names('href protocol username password host hostname port pathname search hash origin').entries()) if (i) {
      accessor(C.prototype, key, function () { return n.url(this.href, this.baseURI)?.[i] ?? ''; }, key === 'origin' ? undefined : function (v) {
        const url = n.urlSet(this.href, key, String(v));
        if (url) this.href = url[0];
      });
    }
  }
  const HTMLImageElement = htmlType('HTMLImageElement', 'img', class extends HTMLElement {
    get currentSrc() { return this.src; }
    get complete() { return !this.hasAttribute('src') || !this.getAttribute('src') || !!nodeInfo.get(this).imageComplete; }
    get naturalWidth() { return 0; }
    get naturalHeight() { return 0; }
    decode() { return promiseResolve(); }
  });
  reflect(HTMLImageElement.prototype, {src:['src','url'], srcset:'srcset', alt:'alt', sizes:'sizes', loading:'loading', decoding:'decoding',
    crossOrigin:['crossorigin','nullable'], referrerPolicy:'referrerpolicy', useMap:'usemap', isMap:['ismap','boolean'],
    width:['width','number',0], height:['height','number',0], name:'name'});
  const HTMLTemplateElement = htmlType('HTMLTemplateElement', 'template', class extends HTMLElement {
    get content() { return associate(n.tmpl(requireNode(this)), ownerId(requireNode(this))); }
    get innerHTML() { return n.html(requireNode(this.content)); }
    set innerHTML(v) { setInner(this.content, v, this); }
  });
  const HTMLSlotElement = htmlType('HTMLSlotElement', 'slot', class extends HTMLElement {
    assignedNodes(options) {
      const id = requireNode(this), assigned = n.assigned(id);
      if (!options?.flatten) return arrayMap(assigned, wrap);
      if (!n.hostOf(n.root(id))) return [];
      const pending = (assigned.length ? assigned : n.kids(id)).slice().reverse(), result = [], seen = new SafeSet([id]);
      while (pending.length) {
        const child = pending.pop();
        if (n.name(child) === 'slot' && n.hostOf(n.root(child))) {
          if (seen.has(child)) continue;
          seen.add(child);
          const nodes = n.assigned(child);
          const list = nodes.length ? nodes : n.kids(child);
          for (let i = list.length - 1; i >= 0; i--) arrayPush(pending, list[i]);
        } else if (n.type(child) === 1 || n.type(child) === 3) arrayPush(result, wrap(child));
      }
      return result;
    }
    assignedElements(options) { return arrayFilter(this.assignedNodes(options), node => node.nodeType === 1); }
  });
  reflect(HTMLSlotElement.prototype, {name:'name'});
  const HTMLIFrameElement = htmlType('HTMLIFrameElement', 'iframe', class extends HTMLElement {
    get contentWindow() { return getWindow(requireNode(this)); }
    get contentDocument() { const win = n.win(requireNode(this)); return win?.same ? win.global?.document ?? null : null; }
    get sandbox() { return tokens(this, 'sandbox'); }
    set sandbox(v) { this.setAttribute('sandbox', v); }
  });
  reflect(HTMLIFrameElement.prototype, {src:['src','url'], srcdoc:'srcdoc', name:'name', width:'width', height:'height', loading:'loading',
    title:'title', allow:'allow', allowFullscreen:['allowfullscreen','boolean'], referrerPolicy:'referrerpolicy'});
  const HTMLScriptElement = htmlType('HTMLScriptElement', 'script', class extends HTMLElement {
    get text() { return this.textContent; }
    set text(v) { this.textContent = v; }
    get async() { const d = nodeInfo.get(this); return this.hasAttribute('async') || !d.parserScript && d.forceAsync !== false; }
    set async(v) { nodeInfo.get(this).forceAsync = false; this.toggleAttribute('async', !!v); }
    static supports(type) { return type === 'classic' || type === 'module'; }
  });
  reflect(HTMLScriptElement.prototype, {src:['src','url'], type:'type', defer:['defer','boolean'], noModule:['nomodule','boolean'],
    crossOrigin:['crossorigin','nullable'], integrity:'integrity', referrerPolicy:'referrerpolicy', fetchPriority:'fetchpriority'});
  const HTMLStyleElement = htmlType('HTMLStyleElement', 'style', class extends HTMLElement {
    get sheet() { return inlineSheet(this); }
    get disabled() { return this.sheet?.disabled ?? false; }
    set disabled(v) { if (this.sheet) this.sheet.disabled = v; }
  });
  reflect(HTMLStyleElement.prototype, {media:'media', type:'type'});
  const HTMLLinkElement = htmlType('HTMLLinkElement', 'link', class extends HTMLElement {
    get relList() { return tokens(this, 'rel'); }
    get sheet() { return inlineSheet(this); }
  });
  reflect(HTMLLinkElement.prototype, {href:['href','url'], rel:'rel', media:'media', type:'type', as:'as', disabled:['disabled','boolean'],
    crossOrigin:['crossorigin','nullable'], integrity:'integrity', referrerPolicy:'referrerpolicy', hreflang:'hreflang'});
  const HTMLDialogElement = htmlType('HTMLDialogElement', 'dialog', class extends HTMLElement {
    get returnValue() { return nodeInfo.get(this).returnValue ?? ''; }
    set returnValue(v) { nodeInfo.get(this).returnValue = String(v); }
    show() { showDialog(this, false); }
    showModal() { showDialog(this, true); }
    close(value) { closeDialog(this, value, false); }
    requestClose(value) { requestClose(this, value, false); }
  });
  const HTMLDetailsElement = htmlType('HTMLDetailsElement', 'details');
  reflect(HTMLDialogElement.prototype, {open:['open','boolean'], closedBy:'closedby'});
  reflect(HTMLDetailsElement.prototype, {open:['open','boolean'], name:'name'});
  function mediaUtilities() { loadLazy('misc'); return S.media; }
  function mediaEvent(el, type) { macro(() => dispatch(el,new Event(type))); }
  function mediaTime(d) {
    return Math.max(0,(d.currentTime ?? 0) + (d.playSince === undefined ? 0 : (n.now() - d.playSince) / 1000 * (d.playbackRate ?? 1)));
  }
  function mediaPosition(el,value) {
    value = Number(value);
    if (!Number.isFinite(value)) throw new TypeError('Media time must be finite');
    const d = nodeInfo.get(el);
    d.currentTime = Math.max(0,value);
    if (d.playSince !== undefined) d.playSince = n.now();
    S.media?.timeChanged(el);
    mediaEvent(el,'seeking'); mediaEvent(el,'timeupdate'); mediaEvent(el,'seeked');
  }
  const HTMLMediaElement = htmlType('HTMLMediaElement', '', class extends HTMLElement {
    get currentSrc() { return this.src || this.querySelector('source[src]')?.src || ''; }
    get paused() { return nodeInfo.get(this).playSince === undefined; }
    get ended() { return false; }
    get duration() { return NaN; }
    get readyState() { return 0; }
    get networkState() { return this.currentSrc ? this.NETWORK_IDLE : this.NETWORK_EMPTY; }
    get seeking() { return false; }
    get error() { return null; }
    get currentTime() { return mediaTime(nodeInfo.get(this)); }
    set currentTime(value) { mediaPosition(this,value); }
    get volume() { return nodeInfo.get(this).volume ?? 1; }
    set volume(value) {
      value = Number(value);
      if (!(value >= 0 && value <= 1)) fail('IndexSizeError','Volume is outside [0, 1]');
      if (this.volume !== value) { nodeInfo.get(this).volume = value; mediaEvent(this,'volumechange'); }
    }
    get muted() { return nodeInfo.get(this).muted ?? this.defaultMuted; }
    set muted(value) {
      value = !!value;
      if (this.muted !== value) mediaEvent(this,'volumechange');
      nodeInfo.get(this).muted = value;
    }
    get defaultPlaybackRate() { return nodeInfo.get(this).defaultPlaybackRate ?? 1; }
    set defaultPlaybackRate(value) {
      value = Number(value);
      if (!Number.isFinite(value) || value === 0) fail('NotSupportedError','Invalid media playback rate');
      nodeInfo.get(this).defaultPlaybackRate = value;
      mediaEvent(this,'ratechange');
    }
    get playbackRate() { return nodeInfo.get(this).playbackRate ?? 1; }
    set playbackRate(value) {
      value = Number(value);
      if (!Number.isFinite(value)) throw new TypeError('Playback rate must be finite');
      const d = nodeInfo.get(this);
      if (d.playSince !== undefined) { d.currentTime = mediaTime(d); d.playSince = n.now(); }
      d.playbackRate = value; mediaEvent(this,'ratechange');
    }
    get textTracks() { return mediaUtilities().tracks(this,'text'); }
    get audioTracks() { return mediaUtilities().tracks(this,'audio'); }
    get videoTracks() { return mediaUtilities().tracks(this,'video'); }
    get buffered() { return mediaUtilities().timeRanges([]); }
    get seekable() { return mediaUtilities().timeRanges([]); }
    get played() {
      const d = nodeInfo.get(this), current = mediaTime(d);
      const ranges = d.played ?? [];
      return mediaUtilities().timeRanges(d.playSince !== undefined && current > d.currentTime ? ranges.concat([[d.currentTime,current]]) : ranges.slice());
    }
    fastSeek(value) { mediaPosition(this,value); }
    addTextTrack(kind,label = '',language = '') { return mediaUtilities().addTextTrack(this,kind,label,language); }
    canPlayType() { return ''; }
    load() {
      const d = nodeInfo.get(this);
      if (!this.paused) this.pause();
      if (d.currentTime) mediaEvent(this,'timeupdate');
      d.currentTime = 0; d.played = undefined;
      S.media?.timeChanged(this);
      if (this.currentSrc) mediaEvent(this,'loadstart');
    }
    pause() {
      const d = nodeInfo.get(this);
      if (d.playSince === undefined) return;
      const time = mediaTime(d);
      if (time > d.currentTime) arrayPush(d.played ??= [], [d.currentTime,time]);
      d.currentTime = time; d.playSince = undefined;
      S.media?.timeChanged(this);
      mediaEvent(this,'timeupdate'); mediaEvent(this,'pause');
    }
    play() {
      const d = nodeInfo.get(this);
      if (d.playSince === undefined) {
        d.currentTime ??= 0; d.playSince = n.now();
        mediaEvent(this,'play');
        macro(() => { if (!this.paused) dispatch(this,new Event('playing')); });
      }
      return promiseResolve();
    }
  });
  reflect(HTMLMediaElement.prototype, {src:['src','url'], autoplay:['autoplay','boolean'], controls:['controls','boolean'],
    loop:['loop','boolean'], preload:'preload', defaultMuted:['muted','boolean'], crossOrigin:['crossorigin','nullable']});
  for (const modes of ['HAVE_NOTHING HAVE_METADATA HAVE_CURRENT_DATA HAVE_FUTURE_DATA HAVE_ENOUGH_DATA','NETWORK_EMPTY NETWORK_IDLE NETWORK_LOADING NETWORK_NO_SOURCE']) {
    for (const [i,name] of names(modes).entries()) {
      for (const p of [HTMLMediaElement,HTMLMediaElement.prototype]) objectDefineProperty(p,name,{value:i});
    }
  }
  defHandler(HTMLMediaElement.prototype,'canplay canplaythrough durationchange emptied ended ratechange seeked seeking stalled suspend timeupdate volumechange waiting');
  const HTMLTrackElement = htmlType('HTMLTrackElement','track',class extends HTMLElement {
    get track() { return mediaUtilities().track(this); }
    get readyState() { return mediaUtilities().readyState(this); }
  });
  for (const [i,name] of names('NONE LOADING LOADED ERROR').entries()) {
    for (const p of [HTMLTrackElement,HTMLTrackElement.prototype]) objectDefineProperty(p,name,{value:i});
  }
  reflect(HTMLTrackElement.prototype,{src:['src','url'], label:'label', srclang:'srclang', default:['default','boolean']});
  accessor(HTMLTrackElement.prototype,'kind',function () {
    const value = this.getAttribute('kind');
    if (value === null) return 'subtitles';
    const kind = ascii(value);
    return /^(subtitles|captions|descriptions|chapters|metadata)$/.test(kind) ? kind : 'metadata';
  },function (value) { this.setAttribute('kind',value); });
  defHandler(HTMLTrackElement.prototype,'cuechange');
  const HTMLAudioElement = htmlType('HTMLAudioElement', 'audio', null, HTMLMediaElement);
  const HTMLVideoElement = htmlType('HTMLVideoElement', 'video', class extends HTMLMediaElement {
    get videoWidth() { return 0; }
    get videoHeight() { return 0; }
  }, HTMLMediaElement);
  reflect(HTMLVideoElement.prototype, {poster:['poster','url'], width:['width','number',0], height:['height','number',0], playsInline:['playsinline','boolean']});
  const HTMLCanvasElement = htmlType('HTMLCanvasElement', 'canvas');
  reflect(HTMLCanvasElement.prototype, {width:['width','number',300], height:['height','number',150]});
  const genericTags = 'abbr address article aside b bdi bdo cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav noscript rp rt ruby s samp search section small strong sub summary sup u var wbr';
  for (const key of words(genericTags)) elementClasses.set(key, HTMLElement);
  for (const [iface, tags] of objectEntries({
    HTMLHtmlElement:'html', HTMLHeadElement:'head', HTMLBodyElement:'body', HTMLTitleElement:'title', HTMLBaseElement:'base',
    HTMLDivElement:'div', HTMLSpanElement:'span', HTMLParagraphElement:'p', HTMLPreElement:'pre listing xmp', HTMLHeadingElement:'h1 h2 h3 h4 h5 h6',
    HTMLBRElement:'br', HTMLHRElement:'hr', HTMLQuoteElement:'blockquote q', HTMLOListElement:'ol', HTMLUListElement:'ul', HTMLLIElement:'li',
    HTMLDListElement:'dl', HTMLMenuElement:'menu', HTMLDataElement:'data', HTMLTimeElement:'time', HTMLModElement:'del ins',
    HTMLTableElement:'table', HTMLTableCaptionElement:'caption', HTMLTableColElement:'col colgroup', HTMLTableSectionElement:'tbody tfoot thead',
    HTMLTableRowElement:'tr', HTMLTableCellElement:'td th', HTMLMetaElement:'meta', HTMLSourceElement:'source',
    HTMLPictureElement:'picture', HTMLMapElement:'map', HTMLObjectElement:'object', HTMLEmbedElement:'embed', HTMLParamElement:'param',
    HTMLMeterElement:'meter', HTMLProgressElement:'progress', HTMLMarqueeElement:'marquee', HTMLFontElement:'font',
    HTMLFrameElement:'frame', HTMLFrameSetElement:'frameset', HTMLLegendElement:'legend', HTMLDirectoryElement:'dir'
  })) htmlType(iface, tags);
  reflect(htmlInterfaces.HTMLBaseElement.prototype, {href:['href','url'], target:'target'});
  reflectionWords(htmlInterfaces.HTMLMetaElement.prototype, 'name content httpEquiv scheme', 'string');
  reflect(htmlInterfaces.HTMLMetaElement.prototype, {httpEquiv:'http-equiv'});
  reflect(htmlInterfaces.HTMLSourceElement.prototype, {src:['src','url'], srcset:'srcset', type:'type', media:'media', sizes:'sizes'});
  reflect(htmlInterfaces.HTMLTableCellElement.prototype, {colSpan:['colspan','number',1], rowSpan:['rowspan','number',1], headers:'headers', scope:'scope'});
  reflect(htmlInterfaces.HTMLDataElement.prototype, {value:'value'});
  reflect(htmlInterfaces.HTMLTimeElement.prototype, {dateTime:'datetime'});
  accessor(htmlInterfaces.HTMLTitleElement.prototype, 'text', function () { return this.textContent; }, function (v) { this.textContent = v; });
  for (const [key, selector, C] of [
    ['rows','tr',htmlInterfaces.HTMLTableElement], ['rows',':scope > tr',htmlInterfaces.HTMLTableSectionElement],
    ['cells',':scope > td, :scope > th',htmlInterfaces.HTMLTableRowElement], ['tBodies',':scope > tbody',htmlInterfaces.HTMLTableElement]
  ]) accessor(C.prototype, key, function () {
    const d = nodeInfo.get(this); return d[key] ??= domCollection(() => n.qsa(d.id,selector));
  });
  function tableInsert(el, items, index, tagName) {
    index = Number(index) | 0;
    if (index < -1 || index > items.length) fail('IndexSizeError', 'The index is outside the table');
    const before = index < 0 ? null : items.item(index);
    const node = el.ownerDocument.createElement(tagName);
    (before?.parentNode ?? (items.item(items.length - 1)?.parentNode || el)).insertBefore(node, before);
    return node;
  }
  function tableDelete(items, index) {
    index = Number(index) | 0;
    if (index === -1) { items.item(items.length - 1)?.remove(); return; }
    const node = items.item(index);
    if (!node) fail('IndexSizeError', 'The index is outside the table');
    node.remove();
  }
  for (const C of [htmlInterfaces.HTMLTableElement, htmlInterfaces.HTMLTableSectionElement]) expose(C.prototype, {
    insertRow(i = -1) {
      if (this instanceof htmlInterfaces.HTMLTableElement && !this.rows.length) {
        const body = this.tBodies.item(this.tBodies.length - 1) || this.appendChild(this.ownerDocument.createElement('tbody'));
        return tableInsert(body, body.rows, i, 'tr');
      }
      return tableInsert(this, this.rows, i, 'tr');
    },
    deleteRow(i) { tableDelete(this.rows, i); }
  });
  expose(htmlInterfaces.HTMLTableRowElement.prototype, {
    insertCell(i = -1) { return tableInsert(this, this.cells, i, 'td'); },
    deleteCell(i) { tableDelete(this.cells, i); }
  });
  function Image(width, height) {
    const image = document.createElement('img');
    if (width !== undefined) image.width = width;
    if (height !== undefined) image.height = height;
    return image;
  }
  Image.prototype = HTMLImageElement.prototype;
  function Option(text = '', value, defaultSelected = false, selected = false) {
    const option = document.createElement('option');
    option.text = String(text);
    if (value !== undefined) option.value = value;
    if (defaultSelected) option.defaultSelected = true;
    option.selected = !!selected;
    return option;
  }
  Option.prototype = HTMLOptionElement.prototype;
  function Audio(src) {
    const el = document.createElement('audio'); el.preload = 'auto';
    if (src !== undefined) el.src = src;
    return el;
  }
  Audio.prototype = HTMLAudioElement.prototype;

  class DocumentFragment extends Node {
    constructor() { super(token); return wrap(n.mkFrag()); }
    getElementById(id) { return wrap(n.byId(requireNode(this), String(id))); }
  }
  parentNodeMixin(DocumentFragment.prototype);
  class ShadowRoot extends DocumentFragment {
    constructor() { throw new TypeError('Illegal constructor'); }
    get host() { return wrap(n.hostOf(requireNode(this))); }
    get mode() { return n.shadowMode(requireNode(this)); }
    get delegatesFocus() { return !!nodeInfo.get(this).delegatesFocus; }
    get slotAssignment() { return nodeInfo.get(this).slotAssignment || 'named'; }
    get clonable() { return !!nodeInfo.get(this).clonable; }
    get serializable() { return !!nodeInfo.get(this).serializable; }
    get activeElement() {
      const active = deepActive(this.ownerDocument);
      const el = retarget(active, this);
      return el?.getRootNode() === this ? el : null;
    }
    get innerHTML() { return n.html(requireNode(this)); }
    set innerHTML(v) { setInner(this, v, this.host); }
    get styleSheets() { return sheetsFor(this); }
    get adoptedStyleSheets() { return adoptedSheets(this); }
    set adoptedStyleSheets(value) { adoptSheets(this, value); }
    getSelection() { return selectionFor(this); }
    elementFromPoint(x,y) { return pointElements(this, x, y)[0] ?? null; }
    elementsFromPoint(x,y) { return pointElements(this, x, y); }
  }
  defHandler(ShadowRoot.prototype, 'slotchange');
  let readyState = 'loading', currentScript = 0;
  class Document extends Node {
    constructor() { super(token); return makeDocument(n.mkDoc('about:blank', true), 'application/xml', 'about:blank'); }
    get URL() { return this === document ? n.loc() : nodeInfo.get(this).url ?? 'about:blank'; }
    get documentURI() { return this.URL; }
    get title() { return this.querySelector('title')?.textContent.replace(/[\t\n\f\r ]+/g, ' ').trim() ?? ''; }
    set title(v) {
      let title = this.querySelector('title');
      if (!title) {
        const parent = this.head || (this.documentElement?.namespaceURI === SVG ? this.documentElement : null);
        if (!parent) return;
        title = this.createElementNS(parent.namespaceURI, 'title');
        parent.appendChild(title);
      }
      title.textContent = v;
    }
    get compatMode() { return this instanceof HTMLDocument && !this.doctype ? 'BackCompat' : 'CSS1Compat'; }
    get characterSet() { return this === document ? n.charset() : 'UTF-8'; }
    get charset() { return this.characterSet; }
    get inputEncoding() { return this.characterSet; }
    get contentType() { return nodeInfo.get(this).mime ?? 'text/html'; }
    get doctype() { const id = arrayFind(n.kids(requireNode(this)), id => n.type(id) === 10); return wrap(id); }
    get documentElement() { return this.firstElementChild; }
    get head() {
      const root = this.documentElement;
      return root?.namespaceURI === HTML && root.localName === 'html' ? root.querySelector(':scope > head') : null;
    }
    get body() {
      const root = this.documentElement;
      return root?.namespaceURI === HTML && root.localName === 'html' ? root.querySelector(':scope > body, :scope > frameset') : null;
    }
    set body(value) {
      if (!(value instanceof Element) || value.namespaceURI !== HTML || !/^(body|frameset)$/.test(value.localName)) fail('HierarchyRequestError', 'Expected a body or frameset');
      if (this.body) this.body.replaceWith(value); else this.documentElement.appendChild(value);
    }
    get scrollingElement() { return this.compatMode === 'BackCompat' ? this.body : this.documentElement; }
    get defaultView() { return this === document ? g : null; }
    get location() { return this === document ? g.location : null; }
    set location(value) { if (this === document) g.location = value; }
    get domain() { return n.url(this.URL, this.URL)?.[5] ?? ''; }
    get referrer() { return this === document ? n.referrer() : ''; }
    get lastModified() { return this === document ? n.lastModified() : ''; }
    get cookie() { return this === document ? n.cookie() : ''; }
    set cookie(v) { if (this === document) n.setCookie(String(v)); }
    get readyState() { return this === document ? readyState : 'complete'; }
    get currentScript() { return this === document ? wrap(currentScript) : null; }
    get visibilityState() { return 'visible'; }
    get hidden() { return false; }
    get activeElement() { return retarget(deepActive(this), this) || this.body || this.documentElement; }
    hasFocus() { return this === document; }
    get implementation() { const d = nodeInfo.get(this); return d.implementation ??= new DOMImplementation(token, this); }
    get fonts() { loadLazy('misc'); return S.domUtilities.fonts(this); }
    get timeline() { loadLazy('misc'); return S.domUtilities.documentTimeline(this); }
    getAnimations() { loadLazy('misc'); return S.domUtilities.animations(this,true); }
    get styleSheets() { return sheetsFor(this); }
    get adoptedStyleSheets() { return adoptedSheets(this); }
    set adoptedStyleSheets(values) { adoptSheets(this, values); }
    getElementById(id) { return wrap(n.byId(requireNode(this), String(id))); }
    getElementsByTagName(name) { return functionCall(Element.prototype.getElementsByTagName, this, name); }
    getElementsByTagNameNS(ns, name) { return functionCall(Element.prototype.getElementsByTagNameNS, this, ns, name); }
    getElementsByClassName(name) { return functionCall(Element.prototype.getElementsByClassName, this, name); }
    getElementsByName(name) {
      const id = requireNode(this); name = String(name);
      return domCollection(() => arrayFilter(n.qsa(id,'[name]'),child => n.ns(child) === HTML && n.attr(child,'name') === name),false);
    }
    createElement(name, options) {
      name = checkedName(name);
      const ns = this instanceof HTMLDocument || this.contentType === 'application/xhtml+xml' ? HTML : '';
      if (this instanceof HTMLDocument) name = ascii(name);
      return createElement(this, ns, name, options);
    }
    createElementNS(ns, qname, options) {
      qname = String(qname);
      const parts = qualified(ns, qname);
      return createElement(this, parts.ns, qname, options);
    }
    createTextNode(s) { return associate(n.mkText(String(s)), requireNode(this)); }
    createComment(s) { return associate(n.mkComment(String(s)), requireNode(this)); }
    createCDATASection(s) {
      if (this instanceof HTMLDocument) fail('NotSupportedError', 'CDATA is only available in XML documents');
      s = String(s);
      if (s.includes(']]>')) fail('InvalidCharacterError', 'CDATA cannot contain ]]>'); 
      const parsed = n.parseDoc('<root><![CDATA[' + s + ']]></root>', 'application/xml');
      const id = n.fc(n.fc(parsed));
      if (!id || n.type(id) !== 4) fail('NotSupportedError', 'The XML parser does not provide CDATA nodes');
      return this.adoptNode(wrap(id));
    }
    createProcessingInstruction(target, data) {
      target = checkedName(target); data = String(data);
      if (data.includes('?>')) fail('InvalidCharacterError', 'Processing instruction data cannot contain ?>');
      return associate(n.mkPi(target, data), requireNode(this));
    }
    createDocumentFragment() { return associate(n.mkFrag(), requireNode(this)); }
    createAttribute(name) {
      name = checkedName(name);
      return makeAttr(this, null, '', '', this instanceof HTMLDocument ? ascii(name) : name, '');
    }
    createAttributeNS(ns, qname) { const d = qualified(ns, qname); return makeAttr(this, null, d.ns, d.prefix, d.local, ''); }
    createEvent(name) {
      const key = ascii(String(name)), C = legacyEvents[key] || null;
      if (!C) fail('NotSupportedError', 'Unsupported event interface: ' + name);
      return new C('');
    }
    createRange() { return new Range(this); }
    createTreeWalker(root, whatToShow = 0xffffffff, filter = null) {
      if (!S.domUtilities.createTreeWalker) loadLazy('misc');
      return S.domUtilities.createTreeWalker(root, whatToShow, filter);
    }
    createNodeIterator(root, whatToShow = 0xffffffff, filter = null) {
      if (!S.domUtilities.createNodeIterator) loadLazy('misc');
      return S.domUtilities.createNodeIterator(root, whatToShow, filter);
    }
    evaluate(expression, context, resolver, type, result) {
      loadLazy('xpath');
      return S.xpath.evaluate(expression, context, resolver, type, result);
    }
    createExpression(expression, resolver) {
      loadLazy('xpath');
      return S.xpath.createExpression(expression, resolver);
    }
    createNSResolver(node) {
      loadLazy('xpath');
      return S.xpath.createNSResolver(node);
    }
    importNode(node, deep = false) {
      if (node instanceof Attr) { const attr = node.cloneNode(); attrInfo.get(attr).doc = this; return attr; }
      if (node.nodeType === 9 || node instanceof ShadowRoot) fail('NotSupportedError', 'This node cannot be imported');
      const id = requireNode(node), copy = n.clone(id, !!deep), doc = requireNode(this);
      const result = associate(copy, doc);
      inheritScriptState(id, copy, deep);
      upgradeTree(copy);
      return result;
    }
    adoptNode(node) {
      if (node instanceof Attr) { node.ownerElement?.removeAttributeNode(node); attrInfo.get(node).doc = this; return node; }
      const id = requireNode(node);
      if (n.type(id) === 9 || n.hostOf(id)) fail('NotSupportedError', 'This node cannot be adopted');
      const old = ownerId(id), next = requireNode(this);
      removeNode(node);
      if (old !== next) adoptState(id, old, next);
      return node;
    }
    open(...args) {
      if (args.length > 2) return g.open(...args);
      if (this === document) n.docOpen(); else this.replaceChildren();
      return this;
    }
    close() { if (this === document) n.docClose(); }
    write(...values) { if (this === document) n.docWrite(arrayMap(values, String).join('')); }
    writeln(...values) { this.write(...values, '\n'); }
    getSelection() { return this === document ? selectionFor(this) : null; }
    elementFromPoint(x,y) { return pointElements(this, x, y)[0] ?? null; }
    elementsFromPoint(x,y) { return pointElements(this, x, y); }
    execCommand(command, showUI, value) {
      if (this !== document || ascii(String(command)) !== 'inserttext') return false;
      const target = deepActive(this);
      return !!target && editText(target, value == null ? '' : String(value), 'insertText', false, false);
    }
    queryCommandSupported(command) { return ascii(String(command)) === 'inserttext'; }
    queryCommandEnabled(command) { const el = deepActive(this); return this.queryCommandSupported(command) && !!el && editable(el); }
  }
  class HTMLDocument extends Document {}
  class XMLDocument extends Document {}
  parentNodeMixin(Document.prototype);
  const legacyEvents = objectCreate(null);
  for (const [key, C] of objectEntries(eventClasses)) legacyEvents[ascii(key)] = C;
  objectAssign(legacyEvents, {events:Event, htmlevents:Event, uievents:UIEvent, mouseevents:MouseEvent, keyevents:KeyboardEvent, svgEvents:Event, svgevents:Event});
  for (const [key, sel] of objectEntries({forms:'form', images:'img', links:'a[href],area[href]', anchors:'a[name]', scripts:'script',
    embeds:'embed', applets:'applet', plugins:'embed', all:'*'})) accessor(Document.prototype, key, function () {
    const d = nodeInfo.get(this), lists = d.docCollections ??= new SafeMap();
    if (!lists.has(key)) lists.set(key,domCollection(() => n.qsa(d.id,sel)));
    return lists.get(key);
  });
  defHandler(Document.prototype, globalHandlers + ' DOMContentLoaded readystatechange visibilitychange');
  function makeDocument(id, mime, url) {
    documentKinds.set(id, mime === 'text/html' ? HTMLDocument : XMLDocument);
    const doc = wrap(id), d = nodeInfo.get(doc);
    d.mime = mime; d.url = url;
    return doc;
  }
  function createElement(doc, ns, name, options) {
    const el = associate(n.mkEl(ns, name), requireNode(doc));
    if (!el) fail('InvalidCharacterError', 'Unable to create the element');
    if (ns === HTML) {
      if (el instanceof HTMLScriptElement) nodeInfo.get(el).scriptCreated = true;
      const is = typeof options === 'string' ? options : options?.is;
      if (is != null) n.setAttr(requireNode(el), 'is', String(is));
      if (customByName.size) upgradeElement(el);
    }
    return el;
  }
  const implementations = new SafeWeakMap();
  class DOMImplementation {
    constructor(key, doc) { illegal(key); implementations.set(this, doc); }
    createDocumentType(name, publicId = '', systemId = '') {
      name = checkedName(name); publicId = String(publicId); systemId = String(systemId);
      const owner = requireNode(implementations.get(this));
      const el = associate(n.mkDoctype(name, publicId, systemId), owner);
      nodeInfo.get(el).doctype = [publicId, systemId];
      return el;
    }
    createHTMLDocument(title) {
      const doc = makeDocument(n.parseDoc('<!doctype html><html><head></head><body></body></html>', 'text/html'), 'text/html', 'about:blank');
      if (title !== undefined) doc.title = String(title);
      return doc;
    }
    createDocument(ns, qname, doctype = null) {
      const mime = ns === SVG ? 'image/svg+xml' : ns === HTML ? 'application/xhtml+xml' : 'application/xml';
      const doc = makeDocument(n.mkDoc('about:blank', true), mime, 'about:blank');
      if (doctype) doc.appendChild(doctype);
      if (qname != null && String(qname) !== '') doc.appendChild(doc.createElementNS(ns, qname));
      return doc;
    }
    hasFeature() { return true; }
  }
  const observers = new SafeSet(), mutationData = new SafeWeakMap(), mutationTargets = new SafeMap();
  let mutationPending = false, mutationMask = 0, subtreeRegistrations = 0;
  function updateMutationMask() {
    let mask = 0;
    for (const observer of observers) for (const options of mutationData.get(observer).entries.values()) mask |= options.mask;
    if (mask !== mutationMask) {
      n.observe(mask !== 0,mask);
      mutationMask = mask;
    }
  }
  function addMutationTarget(id, options) {
    let registrations = mutationTargets.get(id);
    if (!registrations) mutationTargets.set(id, registrations = new SafeSet());
    registrations.add(options);
    if (options.subtree) subtreeRegistrations++;
  }
  function removeMutationTarget(id, options) {
    const registrations = mutationTargets.get(id);
    registrations.delete(options);
    if (!registrations.size) mutationTargets.delete(id);
    if (options.subtree) subtreeRegistrations--;
  }
  function addTransientMutationTarget(id, options) {
    const data = options.data, source = options.source ?? options;
    const targets = data.transient ??= new SafeMap();
    let registrations = targets.get(id);
    if (!registrations) targets.set(id, registrations = new SafeMap());
    if (registrations.has(source)) return;
    const transient = {__proto__:null, ...options, source, target:wrap(id)};
    registrations.set(source, transient);
    addMutationTarget(id, transient);
  }
  function removeTransientMutationTargets(data, source) {
    const targets = data.transient;
    if (!targets) return;
    for (const entry of targets) {
      const id = entry[0], registrations = entry[1];
      if (source === undefined) {
        for (const options of registrations.values()) removeMutationTarget(id, options);
      } else {
        const options = registrations.get(source);
        if (options === undefined) continue;
        removeMutationTarget(id, options);
        registrations.delete(source);
        if (!registrations.size) targets.delete(id);
      }
    }
    if (source === undefined) targets.clear();
  }
  class MutationRecord {
    constructor(key, data) { illegal(key); objectAssign(this, data); }
  }
  class MutationObserver {
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      mutationData.set(this, {__proto__:null, callback, entries:new SafeMap(), records:[]});
    }
    observe(target, options) {
      const id = requireNode(target), d = mutationData.get(this);
      if (!options || typeof options !== 'object') throw new TypeError('Expected observation options');
      const childList = !!options.childList;
      const attributeOldValue = !!options.attributeOldValue;
      const characterDataOldValue = !!options.characterDataOldValue;
      const filter = options.attributeFilter === undefined ? null : new SafeSet(arrayFrom(options.attributeFilter, String));
      const attributes = options.attributes === undefined ? options.attributeOldValue !== undefined || filter !== null : !!options.attributes;
      const characterData = options.characterData === undefined ? options.characterDataOldValue !== undefined : !!options.characterData;
      if (!childList && !attributes && !characterData || !attributes && (attributeOldValue || filter) || !characterData && characterDataOldValue) {
        throw new TypeError('Invalid observation options');
      }
      const subtree = !!options.subtree;
      // Subtree observers need removals to observe detached descendants until delivery.
      const mask = (childList || subtree ? 1 : 0) | (attributes ? 2 : 0) | (characterData ? 4 : 0) |
        (attributeOldValue ? 8 : 0) | (characterDataOldValue ? 16 : 0);
      drainMutations();
      observers.add(this);
      const previous = d.entries.get(id);
      if (previous !== undefined) {
        removeTransientMutationTargets(d, previous);
        removeMutationTarget(id, previous);
      }
      const registration = {__proto__:null,data:d,target,childList,attributes,characterData,attributeOldValue,characterDataOldValue,filter,subtree,mask};
      d.entries.set(id, registration);
      addMutationTarget(id, registration);
      updateMutationMask();
    }
    disconnect() {
      const d = mutationData.get(this);
      drainMutations();
      observers.delete(this);
      for (const entry of d.entries) removeMutationTarget(entry[0], entry[1]);
      removeTransientMutationTargets(d);
      d.entries.clear(); d.records.length = 0;
      updateMutationMask();
    }
    takeRecords() {
      drainMutations();
      const d = mutationData.get(this), records = d.records;
      d.records = [];
      return records;
    }
  }
  function drainMutations() {
    if (!mutationTargets.size) return;
    const mutations = n.mutations();
    if (!mutations.length) return;
    const interested = new SafeMap();
    for (let i = 0; i < mutations.length; i++) {
      const m = mutations[i], {type, target} = m;
      const isAttr = type === 'attributes', isText = type === 'characterData';
      const removed = type === 'childList' ? m.removed : null;
      for (let id = target; id; id = subtreeRegistrations ? n.par(id) : 0) {
        const registrations = mutationTargets.get(id);
        if (!registrations) continue;
        for (const options of registrations) {
          if (id !== target && !options.subtree) continue;
          if (options.subtree && removed) for (let j = 0; j < removed.length; j++) addTransientMutationTarget(removed[j], options);
          if (!options[type] || isAttr && options.filter && (m.ns || !options.filter.has(m.name))) continue;
          const data = options.data;
          const oldValue = isAttr && options.attributeOldValue || isText && options.characterDataOldValue;
          if (oldValue || !interested.has(data)) interested.set(data, oldValue);
        }
      }
      for (const entry of interested) {
        arrayPush(entry[0].records, new MutationRecord(token, {
          type, target:wrap(target), addedNodes:collection(m.added), removedNodes:collection(m.removed),
          previousSibling:wrap(m.prev), nextSibling:wrap(m.next), attributeName:isAttr ? m.name : null,
          attributeNamespace:isAttr ? m.ns : null, oldValue:entry[1] ? m.old : null
        }));
      }
      interested.clear();
    }
  }
  function scheduleMutations() {
    if (!observers.size || mutationPending) return;
    // Collect now while the ancestor chain of a mutation is still intact.
    drainMutations();
    mutationPending = true;
    queueMicrotask(() => {
      mutationPending = false;
      drainMutations();
      const delivery = [];
      for (const observer of observers) {
        const d = mutationData.get(observer);
        removeTransientMutationTargets(d);
        if (d.records.length) { arrayPush(delivery, [observer, d.callback, d.records]); d.records = []; }
      }
      for (let i = 0; i < delivery.length; i++) {
        const entry = delivery[i], observer = entry[0];
        try { functionCall(entry[1],observer,entry[2],observer); } catch (e) { reportError(e); }
      }
    });
  }

  const customByName = new SafeMap(), customByClass = new SafeMap(), waitingFor = new SafeMap(), customControls = new SafeSet();
  const failedCustom = new SafeWeakSet();
  const SCAN_SCRIPT = 1, SCAN_STYLE = 2, SCAN_LINK = 4, SCAN_FRAME = 8;
  const SCAN_CUSTOM = 16, SCAN_SHADOW = 32, SCAN_PINNED = 64, SCAN_LIGHT_CHILDREN = 128;
  const SCAN_RESOURCES = SCAN_SCRIPT | SCAN_STYLE | SCAN_LINK | SCAN_FRAME;
  const customName = /^[a-z][.0-9_a-z\u00B7\-\p{L}\p{N}\p{M}]*-[.0-9_a-z\u00B7\-\p{L}\p{N}\p{M}]*$/u;
  const reservedCustom = new SafeSet(names('annotation-xml color-profile font-face font-face-src font-face-uri font-face-format font-face-name missing-glyph'));
  function validateCustomName(value) {
    const name = String(value);
    if (!customName.test(name) || ascii(name) !== name || reservedCustom.has(name)) fail('SyntaxError', 'Invalid custom element name: ' + name);
    return name;
  }
  const callbackNames = names('connectedCallback disconnectedCallback adoptedCallback attributeChangedCallback formAssociatedCallback formDisabledCallback formResetCallback formStateRestoreCallback');
  function react(el, name, args = []) {
    const callback = nodeInfo.get(el).custom?.callbacks[name];
    if (callback) try { reflectApply(callback, el, args); } catch (e) { reportError(e); }
  }
  class CustomElementRegistry {
    constructor(key) { illegal(key); }
    define(value, ctor, options) {
      const name = validateCustomName(value);
      if (typeof ctor !== 'function' || !ctor.prototype || typeof ctor.prototype !== 'object') throw new TypeError('Expected a custom element constructor');
      if (customByName.has(name) || customByClass.has(ctor)) fail('NotSupportedError', 'A custom element with this name or constructor already exists');
      const base = options?.extends === undefined ? name : ascii(String(options.extends));
      if (base !== name && (base.includes('-') || !elementClasses.has(base))) fail('NotSupportedError', 'Unknown built-in element: ' + base);
      const callbacks = objectCreate(null);
      for (const key of callbackNames) {
        const cb = ctor.prototype[key];
        if (cb !== undefined && typeof cb !== 'function') throw new TypeError(key + ' is not a function');
        callbacks[key] = cb;
      }
      const observed = callbacks.attributeChangedCallback && ctor.observedAttributes !== undefined ? new SafeSet(arrayFrom(ctor.observedAttributes, String)) : new SafeSet();
      const definition = {name, base, ctor, callbacks, observed, formAssociated:base === name && !!ctor.formAssociated};
      customByName.set(name, definition); customByClass.set(ctor, definition);
      upgradeTree(docId, definition);
      const wait = waitingFor.get(name);
      if (wait) { waitingFor.delete(name); wait.resolve(ctor); }
    }
    get(name) { return customByName.get(String(name))?.ctor; }
    getName(ctor) { return customByClass.get(ctor)?.name ?? null; }
    whenDefined(value) {
      let name;
      try { name = validateCustomName(value); } catch (e) { return promiseReject(e); }
      const defined = customByName.get(name);
      if (defined) return promiseResolve(defined.ctor);
      let wait = waitingFor.get(name);
      if (!wait) {
        wait = {};
        wait.promise = new NativePromise(resolve => { wait.resolve = resolve; });
        waitingFor.set(name, wait);
      }
      return wait.promise;
    }
    upgrade(root) { upgradeTree(requireNode(root)); }
  }
  function definitionFor(id) {
    const local = n.name(id);
    const definition = customByName.get(local) || customByName.get(n.attr(id, 'is'));
    return definition?.base === local ? definition : undefined;
  }
  function upgradeTree(id, only) {
    if (!customByName.size) return;
    const entries = n.scan(id, SCAN_CUSTOM);
    if (!entries) return;
    for (let i = 0; i < entries.length; i += 2) {
      const child = entries[i], definition = definitionFor(child);
      if (definition && (!only || definition === only)) upgradeElement(wrap(child), definition);
    }
  }
  function upgradeElement(el, definition) {
    if (!el || !definition && el.namespaceURI !== HTML) return false;
    const d = nodeInfo.get(el);
    if (d.custom || failedCustom.has(el)) return false;
    definition ??= definitionFor(d.id);
    if (!definition) return false;
    const {ctor, observed, formAssociated} = definition;
    const previous = objectGetPrototypeOf(el), frame = {el, ctor, used:false};
    const attrs = observed.size ? n.attrs(d.id) : null;
    d.custom = definition;
    arrayPush(construction, frame);
    try {
      if (new ctor() !== el || !frame.used) throw new TypeError('The custom element constructor did not initialize this element');
    } catch (e) {
      d.custom = null;
      failedCustom.add(el); objectSetPrototypeOf(el, previous);
      reportError(e);
      return false;
    } finally { construction.pop(); }
    n.defineMark?.(d.id);
    if (attrs) for (let i = 0; i < attrs.length; i += 4) if (observed.has(attrs[i+2])) react(el, 'attributeChangedCallback', [attrs[i+2], null, attrs[i+3], attrs[i] || null]);
    if (formAssociated && el.isConnected) associateControl(el, true);
    if (el.isConnected) react(el, 'connectedCallback');
    return true;
  }
  const startedScripts = new SafeSet();
  function markInertScripts(id, entries = n.scan(id, SCAN_SCRIPT)) {
    if (!entries) return;
    for (let i = 0; i < entries.length; i += 2) if (entries[i + 1] & SCAN_SCRIPT) startedScripts.add(entries[i]);
  }
  function inheritScriptState(source, copy, deep) {
    if (n.name(source) === 'script' && startedScripts.has(source)) startedScripts.add(copy);
    if (!deep) return;
    const pending = [[source, copy]];
    while (pending.length) {
      const pair = arrayPop(pending), a = pair[0], b = pair[1], src = n.byTag(a,'script'), dst = n.byTag(b,'script');
      for (let i = 0; i < src.length; i++) if (startedScripts.has(src[i])) startedScripts.add(dst[i]);
      const fromTemplates = n.byTag(a, 'template'), toTemplates = n.byTag(b, 'template');
      if (n.name(a) === 'template') { fromTemplates.unshift(a); toTemplates.unshift(b); }
      for (let i = 0; i < fromTemplates.length && i < toTemplates.length; i++) arrayPush(pending, [n.tmpl(fromTemplates[i]),n.tmpl(toTemplates[i])]);
    }
  }
  function sheetChanged(id) {
    if (!n.conn(id) || n.name(id) !== 'style') return;
    const type = ascii(n.attr(id, 'type') || '');
    const el = cached(id), sheet = el && nodeInfo.get(el).sheet;
    n.sheet(id, type && type !== 'text/css' || sheet?.disabled ? '' : n.tc(id), n.attr(id, 'media') || '');
  }
  function activateResource(id, kind) {
    if (!n.conn(id)) return;
    if (kind === undefined) {
      if (n.ns(id) !== HTML) return;
      switch (n.name(id)) {
        case 'script': kind = SCAN_SCRIPT; break;
        case 'style': kind = SCAN_STYLE; break;
        case 'link': kind = SCAN_LINK; break;
        case 'iframe': kind = SCAN_FRAME; break;
      }
    }
    switch (kind) {
      case SCAN_SCRIPT: {
        if (startedScripts.has(id)) return;
        const type = ascii((n.attr(id, 'type') || '').trim());
        if (type && type !== 'module' && !/^(?:(?:application|text)\/(?:x-)?(?:javascript|ecmascript)(?:1\.[0-5])?|text\/(?:jscript|livescript))$/.test(type)) return;
        if (!n.attr(id, 'src') && !n.tc(id).trim()) return;
        startedScripts.add(id);
        const el = cached(id);
        if (el) nodeInfo.get(el).scriptActivated = true;
        n.script(id);
        break;
      }
      case SCAN_STYLE: sheetChanged(id); break;
      case SCAN_LINK: if (words(ascii(n.attr(id, 'rel') || '')).includes('stylesheet')) n.link(id); break;
      case SCAN_FRAME: n.frame(id); break;
    }
  }
  function collectRemoval(id, childrenOnly) {
    if (!n.conn(id)) return null;
    const entries = n.scan(id, SCAN_STYLE | SCAN_LINK | SCAN_FRAME |
      (childrenOnly ? SCAN_LIGHT_CHILDREN : 0) | (customByName.size ? SCAN_CUSTOM : 0));
    if (!entries) return null;
    for (let i = 0; i < entries.length; i += 2) {
      const child = entries[i], kind = entries[i + 1];
      if (kind & (SCAN_STYLE | SCAN_LINK)) n.sheet(child, '', '');
      if (kind & SCAN_CUSTOM && !nodeInfo.get(cached(child))?.custom) entries[i + 1] &= ~SCAN_CUSTOM;
    }
    return entries;
  }
  function removed(entries) {
    if (!entries) return;
    for (let i = 0; i < entries.length; i += 2) {
      const child = entries[i], kind = entries[i + 1];
      if (kind & SCAN_CUSTOM) {
        const el = cached(child), definition = nodeInfo.get(el)?.custom;
        if (!definition) continue;
        react(el, 'disconnectedCallback');
        if (definition.formAssociated && !el.isConnected) associateControl(el, false);
      }
      if (kind & SCAN_FRAME && !n.conn(child)) n.frame(child);
    }
  }
  function scanInsertion(id) {
    return n.scan(id, SCAN_RESOURCES | SCAN_SHADOW | (customByName.size ? SCAN_CUSTOM : 0) |
      (weakened.size ? SCAN_PINNED : 0));
  }
  function inserted(entries) {
    if (!entries) return;
    for (let i = 0; i < entries.length; i += 2) {
      const child = entries[i], kind = entries[i + 1];
      if (kind & SCAN_PINNED) {
        const slot = wrappers.get(child), el = slot?.ref ? weakDeref(slot.ref) : undefined;
        if (el && n.conn(child)) strengthen(slot, el);
      }
      if (kind & SCAN_RESOURCES) activateResource(child, kind & SCAN_RESOURCES);
      if (kind & SCAN_SHADOW && n.conn(child)) {
        const shadow = cached(child);
        if (shadow) syncAdopted(shadow);
        checkSlots(child);
      }
    }
    for (let i = 0; i < entries.length; i += 2) if (entries[i + 1] & SCAN_CUSTOM) {
      const child = entries[i], el = cached(child);
      const definition = nodeInfo.get(el)?.custom;
      if (definition) {
        if (!el.isConnected) continue;
        if (definition.formAssociated) associateControl(el, true);
        react(el, 'connectedCallback');
      } else {
        const candidate = definitionFor(child);
        if (candidate && n.conn(child)) upgradeElement(el || wrap(child), candidate);
      }
    }
  }
  function adoptState(id, oldDoc, newDoc) {
    n.setOwnerDoc(id,newDoc);
    nodeInfo.get(wrap(id)).owner = newDoc;
    const entries = customByName.size && n.scan(id, SCAN_CUSTOM);
    if (!entries) return;
    for (let i = 0; i < entries.length; i += 2) {
      const el = cached(entries[i]);
      if (nodeInfo.get(el)?.custom) react(el,'adoptedCallback',[n.ownerObject(oldDoc) ?? wrap(oldDoc),n.ownerObject(newDoc) ?? wrap(newDoc)]);
    }
  }
  function changed(id) {
    scheduleMutations();
    if (!id) return;
    S.xpath?.changed(id);
    const name = n.name(id);
    if (name === 'style') sheetChanged(id);
    else if (name === 'script') activateResource(id);
    else if (name === 'video' || name === 'audio') S.media?.changed(wrap(id));
    const ownShadow = n.shadowOf(id), root = n.root(id);
    if (ownShadow) checkSlots(ownShadow);
    if (n.hostOf(root)) checkSlots(root);
    const parent = n.par(id), parentShadow = parent && n.shadowOf(parent);
    if (parentShadow) checkSlots(parentShadow);
  }
  const slotChanges = new SafeSet();
  function checkSlots(root) {
    const ids = n.byTag(root,'slot');
    for (let i = 0; i < ids.length; i++) {
      const id = ids[i], slot = wrap(id), d = nodeInfo.get(slot), assigned = n.assigned(id);
      const old = d.assigned;
      d.assigned = assigned;
      if ((!old && !assigned.length) || old && old.length === assigned.length && arrayEvery(old, (child, i) => child === assigned[i])) continue;
      if (slotChanges.has(slot)) continue;
      slotChanges.add(slot);
      queueMicrotask(() => { slotChanges.delete(slot); dispatch(slot, new Event('slotchange', {bubbles:true})); });
    }
  }
  H.parsed = () => {
    S.xpath?.changed(docId);
    if (weakened.size) strengthenConnected();
    // Parser-inserted resources belong to the page loader, not the dynamic loader.
    for (const id of n.byTag(docId, 'script')) {
      const el = cached(id), d = el && nodeInfo.get(el);
      if (d?.scriptCreated || d?.scriptActivated) continue;
      startedScripts.add(id);
      if (d) d.parserScript = true;
    }
    if (customByName.size) upgradeTree(docId);
    scheduleMutations();
  };
  H.scriptAsync = id => {
    const el = cached(id), d = el && nodeInfo.get(el);
    return n.attr(id, 'async') != null || !d?.parserScript && d?.forceAsync !== false;
  };

  class DOMRectReadOnly {
    constructor(x = 0, y = 0, width = 0, height = 0) {
      const data = {x:Number(x), y:Number(y), width:Number(width), height:Number(height)};
      rectData.set(this, data);
    }
    get x() { return rectData.get(this).x; }
    get y() { return rectData.get(this).y; }
    get width() { return rectData.get(this).width; }
    get height() { return rectData.get(this).height; }
    get top() { return Math.min(this.y, this.y + this.height); }
    get bottom() { return Math.max(this.y, this.y + this.height); }
    get left() { return Math.min(this.x, this.x + this.width); }
    get right() { return Math.max(this.x, this.x + this.width); }
    toJSON() { return {x:this.x, y:this.y, width:this.width, height:this.height, top:this.top, right:this.right, bottom:this.bottom, left:this.left}; }
    static fromRect(other = {}) { return new this(other.x, other.y, other.width, other.height); }
  }
  const rectData = new SafeWeakMap();
  class DOMRect extends DOMRectReadOnly {}
  for (const key of names('x y width height')) accessor(DOMRect.prototype, key, function () { return rectData.get(this)[key]; }, function (v) { rectData.get(this)[key] = Number(v); });
  function rectFrom(values) { return new DOMRect(values[0],values[1],values[2],values[3]); }
  function rectFor(target) { return rectFrom(n.rect(requireNode(target))); }
  function rectList(target) {
    const rect = rectFor(target);
    const list = rect.width || rect.height ? [rect] : [];
    objectDefineProperty(list, 'item', {value:i => list[i] ?? null});
    return list;
  }
  function pointElements(root, x, y) {
    x = Number(x); y = Number(y);
    if (!(x >= 0 && x < 1280 && y >= 0 && y < 800)) return [];
    const out = [];
    const ids = n.byTag(requireNode(root), '*');
    for (let i = ids.length - 1; i >= 0; i--) {
      const id = ids[i], [left, top, width, height] = n.rect(id);
      if (x >= left && x < left + width && y >= top && y < top + height && n.cs(id, 'pointer-events') !== 'none') arrayPush(out, wrap(id));
    }
    if (root instanceof Document && root.documentElement && !out.includes(root.documentElement)) arrayPush(out, root.documentElement);
    return out;
  }
  function scrollArgs(x, y, prevX = 0, prevY = 0) {
    if (x && typeof x === 'object') return [x.left === undefined ? prevX : Number(x.left) || 0, x.top === undefined ? prevY : Number(x.top) || 0];
    return [Number(x) || 0, Number(y) || 0];
  }
  function scrollElement(el, left, top, trusted = false) {
    const d = nodeInfo.get(el);
    if ((d.scrollLeft || 0) === left && (d.scrollTop || 0) === top) return;
    d.scrollLeft = left; d.scrollTop = top;
    dispatch(el, new Event('scroll'), trusted);
    updateIntersections();
  }
  function splitCSS(text, delim) {
    const result = [];
    let depth = 0, start = 0, quote = '', part = '';
    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (ch === '\\') { i++; continue; }
      if (quote) { if (ch === quote) quote = ''; continue; }
      if (ch === '"' || ch === "'") { quote = ch; continue; }
      if (ch === '/' && text[i + 1] === '*') {
        const end = text.indexOf('*/', i + 2);
        part += text.slice(start, i) + ' ';
        i = end < 0 ? text.length : end + 1;
        start = i + 1;
        continue;
      }
      if (ch === '(' || ch === '[' || ch === '{') depth++;
      else if (ch === ')' || ch === ']' || ch === '}') depth = Math.max(0, depth - 1);
      if (!depth && (ch === delim || delim === '}' && ch === ';')) {
        arrayPush(result, part + text.slice(start, i + (delim === '}' ? 1 : 0)));
        start = i + 1; part = '';
      }
    }
    if (part || start < text.length) arrayPush(result, part + text.slice(start));
    return result;
  }
  const cssInterfaces = names('CSSStyleDeclaration CSSStyleSheet StyleSheet CSSRule CSSStyleRule CSSRuleList');
  let cssApi;
  function styleAPI() {
    if (cssApi) return cssApi;
    cssApi = makeStyleAPI();
    for (let i = 0; i < cssInterfaces.length; i++) {
      const name = cssInterfaces[i];
      tag(cssApi[name].prototype,name);
    }
    return cssApi;
  }
  function inlineStyle(el) { return styleAPI().inlineStyle(el); }
  function getComputedStyle(el,pseudo) { return styleAPI().getComputedStyle(el,pseudo); }
  function inlineSheet(el) { return styleAPI().inlineSheet(el); }
  function sheetsFor(node) { return styleAPI().sheetsFor(node); }
  function adoptedSheets(root) { return styleAPI().adoptedSheets(root); }
  function adoptSheets(root,values) { styleAPI().adoptSheets(root,values); }
  function sheetRules(sheet) { return styleAPI().sheetRules(sheet); }
  function syncAdopted(root) { if (nodeInfo.get(root).adoptedRaw) styleAPI().syncAdopted(root); }
  function makeStyleAPI() {
    function cssKey(name) {
      name = String(name);
      if (name.startsWith('--')) return name;
      if (name === 'cssFloat' || name === 'styleFloat') return 'float';
      return (name.startsWith('ms') && /[A-Z]/.test(name[2] || '') ? '-' : '') + name.replace(/[A-Z]/g, c => '-' + c.toLowerCase());
    }
    const declarations = new SafeWeakMap();
    function declarationValues(d) {
      const text = d.owner ? d.owner.getAttribute('style') || '' : d.read ? d.read() : d.text || '';
      if (text === d.source) return d.values;
      const values = new SafeMap();
      const parts = splitCSS(text,';');
      for (let j = 0; j < parts.length; j++) {
        const part = parts[j], i = part.indexOf(':');
        if (i < 1) continue;
        let key = part.slice(0, i).trim();
        if (!key.startsWith('--')) key = ascii(key);
        const raw = part.slice(i+1).trim(), important = /\s*!\s*important\s*$/i.test(raw);
        const value = important ? raw.replace(/\s*!\s*important\s*$/i, '') : raw;
        if (!key || !value || values.get(key)?.[1] && !important) continue;
        values.set(key, [value, important]);
      }
      d.source = text; d.values = values;
      return values;
    }
    function serializeDeclarations(values) {
      let out = '';
      for (const entry of values) out += (out ? ' ' : '') + entry[0] + ': ' + entry[1][0] + (entry[1][1] ? ' !important;' : ';');
      return out;
    }
    function setDeclarations(d, values) {
      const text = serializeDeclarations(values);
      if (d.owner) d.owner.setAttribute('style', text); else if (d.write) d.write(text); else d.text = text;
      d.source = text; d.values = values;
    }
    class CSSStyleDeclaration {
      constructor(key) { illegal(key); }
      get length() { return declarationValues(declarations.get(this)).size; }
      get cssText() { const d = declarations.get(this); return d.computed ? '' : serializeDeclarations(declarationValues(d)); }
      set cssText(value) {
        const d = declarations.get(this);
        if (d.computed) fail('NoModificationAllowedError', 'Computed style is read-only');
        const temp = {text:String(value)};
        setDeclarations(d, declarationValues(temp));
      }
      get parentRule() { return declarations.get(this).parentRule ?? null; }
      item(i) { const values = declarationValues(declarations.get(this)); return arrayFrom(values.keys())[Number(i) >>> 0] ?? ''; }
      getPropertyValue(name) {
        const d = declarations.get(this); name = String(name);
        if (!name.startsWith('--')) name = ascii(name);
        return d.computed ? n.cs(requireNode(d.computed), name) : declarationValues(d).get(name)?.[0] ?? '';
      }
      getPropertyPriority(name) {
        name = String(name); if (!name.startsWith('--')) name = ascii(name);
        return declarationValues(declarations.get(this)).get(name)?.[1] ? 'important' : '';
      }
      setProperty(name, value, priority = '') {
        const d = declarations.get(this);
        if (d.computed) fail('NoModificationAllowedError', 'Computed style is read-only');
        name = String(name).trim(); if (!name.startsWith('--')) name = ascii(name);
        if (!/^(-{1,2})?[_a-zA-Z][\w-]*$/.test(name)) return;
        value = value == null ? '' : String(value).trim();
        if (!value) { this.removeProperty(name); return; }
        priority = ascii(String(priority));
        if (priority !== '' && priority !== 'important') return;
        const values = declarationValues(d);
        values.set(name, [value, priority === 'important']);
        setDeclarations(d, values);
      }
      removeProperty(name) {
        const d = declarations.get(this);
        if (d.computed) fail('NoModificationAllowedError', 'Computed style is read-only');
        name = String(name); if (!name.startsWith('--')) name = ascii(name);
        const values = declarationValues(d), old = values.get(name);
        if (!old) return '';
        values.delete(name);
        setDeclarations(d, values);
        return old[0];
      }
      [Symbol.iterator]() { return declarationValues(declarations.get(this)).keys(); }
    }
    const propertyNames = new SafeSet(names('display visibility opacity pointerEvents contentVisibility position overflow clip clipPath width height minWidth maxWidth minHeight maxHeight whiteSpace textTransform content zIndex cssFloat boxSizing color background backgroundColor border borderColor borderWidth borderRadius outline font fontFamily fontSize fontWeight lineHeight margin marginTop marginRight marginBottom marginLeft padding paddingTop paddingRight paddingBottom paddingLeft top right bottom left flex flexDirection flexGrow alignItems justifyContent grid gridTemplateColumns transform transformOrigin transition transitionDuration animation animationName animationDuration webkitTransform WebkitTransform WebkitAppearance MozAppearance appearance cursor userSelect verticalAlign textAlign textDecoration touchAction overscrollBehavior filter contain'));
    for (const key of propertyNames) accessor(CSSStyleDeclaration.prototype, key, function () { return this.getPropertyValue(cssKey(key)); },
      function (v) { this.setProperty(cssKey(key), v); });
    function declaration(d) {
      const raw = new CSSStyleDeclaration(token);
      declarations.set(raw, d);
      const proxy = indexed(raw, () => raw.length, i => raw.item(i) || null,
        k => raw.getPropertyValue(cssKey(k)) || (k.indexOf('-') !== -1 ? '' : undefined), null,
        (k, v) => { raw.setProperty(cssKey(k), v); return true; });
      declarations.set(proxy, d);
      return proxy;
    }
    function inlineStyle(el) { return declaration({owner:el}); }
    const computedStyles = new SafeWeakMap();
    function getComputedStyle(el, pseudo) {
      if (!(el instanceof Element)) throw new TypeError('Expected an Element');
      if (pseudo && !/^::?(before|after|first-letter|first-line|marker)$/.test(String(pseudo))) throw new TypeError('Invalid pseudo-element');
      if (pseudo) return declaration({computed:el});
      let style = computedStyles.get(el);
      if (!style) { style = declaration({computed:el}); computedStyles.set(el, style); }
      return style;
    }
    const sheetData = new SafeWeakMap(), ruleData = new SafeWeakMap(), ruleLists = new SafeWeakMap();
    class CSSRule {
      constructor(key, info) { illegal(key); ruleData.set(this, info); }
      get cssText() { return ruleData.get(this).text; }
      set cssText(value) {
        const d = ruleData.get(this), text = String(value);
        if (d.sheet) {
          const rules = sheetRules(d.sheet), index = rules.indexOf(d.text);
          if (index >= 0) { d.sheet.deleteRule(index); d.sheet.insertRule(text, index); }
        }
        d.text = text;
      }
      get parentStyleSheet() { return ruleData.get(this).sheet ?? null; }
      get parentRule() { return null; }
      get type() { return ruleData.get(this).type; }
    }
    const ruleConstants = objectEntries({STYLE_RULE:1, CHARSET_RULE:2, IMPORT_RULE:3, MEDIA_RULE:4, FONT_FACE_RULE:5,
      PAGE_RULE:6, KEYFRAMES_RULE:7, KEYFRAME_RULE:8, NAMESPACE_RULE:10, COUNTER_STYLE_RULE:11, SUPPORTS_RULE:12});
    for (let i = 0; i < ruleConstants.length; i++) {
      const entry = ruleConstants[i], descriptor = {value:entry[1]};
      objectDefineProperty(CSSRule,entry[0],descriptor);
      objectDefineProperty(CSSRule.prototype,entry[0],descriptor);
    }
    class CSSStyleRule extends CSSRule {
      get selectorText() { return this.cssText.slice(0, this.cssText.indexOf('{')).trim(); }
      set selectorText(s) { const css = this.cssText; this.cssText = String(s) + ' ' + css.slice(css.indexOf('{')); }
      get style() {
        const d = ruleData.get(this);
        return d.style ??= declaration({parentRule:this, read:() => this.cssText.slice(this.cssText.indexOf('{') + 1, this.cssText.lastIndexOf('}')),
          write:css => { this.cssText = this.selectorText + ' { ' + css + ' }'; }});
      }
    }
    class CSSRuleList {
      constructor(key) { illegal(key); }
      get length() { return ruleCount(sheetData.get(ruleLists.get(this))); }
      item(i) {
        i = Number(i) >>> 0;
        const d = sheetData.get(ruleLists.get(this));
        const id = ruleOwner(d);
        const text = id ? n.ruleAt(id,i) : d.rules[i];
        if (text == null) return null;
        const type = text.startsWith('@') ? ruleType(text) : 1;
        const sheet = ruleLists.get(this);
        if (d.rulesCache.get(i)?.cssText === text) return d.rulesCache.get(i);
        const C = type === 1 ? CSSStyleRule : CSSRule;
        const rule = new C(token, {text, type, sheet});
        d.rulesCache.set(i, rule);
        return rule;
      }
      [Symbol.iterator]() { return functionCall(NodeList.prototype.values, this); }
    }
    function ruleType(text) {
      const head = /^@([a-z-]+)/i.exec(text)?.[1]?.toLowerCase();
      return ({charset:2, import:3, media:4, 'font-face':5, page:6, keyframes:7, '-webkit-keyframes':7,
        namespace:10, 'counter-style':11, supports:12})[head] ?? 0;
    }
    function ruleOwner(d) {
      if (!d.owner) return 0;
      const id = requireNode(d.owner);
      if (n.sheetOpaque(id)) fail('SecurityError','Stylesheet rules are not origin-clean');
      return id;
    }
    function ruleCount(d) {
      const id = ruleOwner(d);
      return id ? n.ruleCount(id) : d.rules.length;
    }
    function sheetRules(sheet) {
      const d = sheetData.get(sheet), id = ruleOwner(d);
      return id ? n.rules(id) : d.rules;
    }
    class StyleSheet {
      constructor(key) { illegal(key); }
      get ownerNode() { return sheetData.get(this).owner ?? null; }
      get href() { return this.ownerNode instanceof HTMLLinkElement ? this.ownerNode.href : null; }
      get type() { return 'text/css'; }
      get title() { return this.ownerNode?.getAttribute('title') ?? null; }
      get parentStyleSheet() { return null; }
      get disabled() { return !!sheetData.get(this).disabled; }
      set disabled(value) {
        const d = sheetData.get(this); d.disabled = !!value;
        if (this.ownerNode instanceof HTMLStyleElement) sheetChanged(requireNode(this.ownerNode));
        if (this.ownerNode instanceof HTMLLinkElement) {
          if (d.disabled) n.sheet(requireNode(this.ownerNode), '', ''); else n.link(requireNode(this.ownerNode));
        }
        for (const root of d.roots) syncAdopted(root);
      }
    }
    class CSSStyleSheet extends StyleSheet {
      constructor(options = {}) {
        super(token);
        sheetData.set(this, {rules:[], rulesCache:new SafeMap(), roots:new SafeSet(), constructable:true, disabled:!!options?.disabled, media:options?.media || ''});
      }
      get ownerRule() { return null; }
      get cssRules() {
        const d = sheetData.get(this);
        ruleOwner(d);
        if (d.list) return d.list;
        const raw = new CSSRuleList(token);
        ruleLists.set(raw, this);
        const proxy = indexed(raw, () => raw.length, i => raw.item(i));
        ruleLists.set(proxy, this);
        return d.list = proxy;
      }
      get rules() { return this.cssRules; }
      insertRule(rule, index = 0) {
        rule = String(rule).trim(); index = Number(index) >>> 0;
        const d = sheetData.get(this);
        if (index > ruleCount(d)) fail('IndexSizeError', 'The index is outside the rule list');
        if (!rule || arrayFilter(splitCSS(rule,'}'), s => s.trim()).length !== 1 || !rule.endsWith('}') && !/^@[\w-]+[^{}]+;$/.test(rule)) fail('SyntaxError', 'Expected one CSS rule');
        if (d.owner) {
          try { return n.ruleIns(requireNode(d.owner), index, rule); }
          catch (e) { fail('SyntaxError', e.message || String(e)); }
        }
        if (/^@import\b/i.test(rule)) fail('SyntaxError', 'Constructed stylesheets cannot import rules');
        d.rules.splice(index, 0, rule);
        for (const root of d.roots) syncAdopted(root);
        return index;
      }
      deleteRule(index) {
        index = Number(index) >>> 0;
        const d = sheetData.get(this);
        if (index >= ruleCount(d)) fail('IndexSizeError', 'The index is outside the rule list');
        if (d.owner) { n.ruleDel(requireNode(d.owner), index); return; }
        d.rules.splice(index, 1);
        for (const root of d.roots) syncAdopted(root);
      }
      addRule(selector = 'undefined', style = 'undefined', index = this.cssRules.length) { this.insertRule(selector + ' { ' + style + ' }', index); return -1; }
      removeRule(index = 0) { this.deleteRule(index); }
      replaceSync(css) {
        const d = sheetData.get(this);
        if (!d.constructable) fail('NotAllowedError', 'This stylesheet is not constructable');
        d.rules = arrayFilter(arrayMap(splitCSS(String(css), '}'), s => s.trim()), s => s.endsWith('}') || /^@(?!import\b)[\w-]+[^{}]+;$/i.test(s));
        for (const root of d.roots) syncAdopted(root);
      }
      async replace(css) { this.replaceSync(css); return this; }
    }
    function inlineSheet(el) {
      if (!el.isConnected || el instanceof HTMLLinkElement && !words(ascii(el.rel)).includes('stylesheet') ||
        el instanceof HTMLStyleElement && el.type && ascii(el.type) !== 'text/css') return null;
      const d = nodeInfo.get(el);
      if (!d.sheet) {
        const sheet = objectCreate(CSSStyleSheet.prototype);
        sheetData.set(sheet, {owner:el, roots:new SafeSet(), rulesCache:new SafeMap()});
        d.sheet = sheet;
      }
      return d.sheet;
    }
    function sheetsFor(node) {
      const d = nodeInfo.get(node);
      if (!d.styleSheets) {
        const get = () => arrayFilter(arrayMap(n.qsa(d.id, 'style,link[rel~="stylesheet"]'), id => inlineSheet(wrap(id))), sheet => sheet);
        const target = {get length() { return get().length; }, item(i) { return get()[Number(i) >>> 0] ?? null; },
          [Symbol.iterator]() { return get()[Symbol.iterator](); }};
        d.styleSheets = indexed(target, () => target.length, i => target.item(i));
      }
      return d.styleSheets;
    }
    function adoptedSheets(root) {
      const d = nodeInfo.get(root);
      if (!d.adopted) {
        const list = [];
        d.adopted = new NativeProxy(list, {
          set(target, key, value) {
            const prev = target.slice();
            if (indexOfKey(key) >= 0) validateSheet(value);
            if (!reflectSet(target, key, value)) return false;
            adoptedChange(root, prev, target);
            return true;
          },
          deleteProperty(target, key) {
            const prev = target.slice(), ok = reflectDeleteProperty(target, key);
            if (ok) adoptedChange(root, prev, target);
            return ok;
          }
        });
        d.adoptedRaw = list;
      }
      return d.adopted;
    }
    function validateSheet(sheet) { if (!sheetData.get(sheet)?.constructable) fail('NotAllowedError', 'Expected a constructed stylesheet'); }
    function adoptedChange(root, prev, current) {
      for (const sheet of prev) if (sheet && !current.includes(sheet)) sheetData.get(sheet).roots.delete(root);
      for (const sheet of current) if (sheet) sheetData.get(sheet).roots.add(root);
      syncAdopted(root);
    }
    function adoptSheets(root, values) {
      const next = arrayFrom(values);
      for (const sheet of next) validateSheet(sheet);
      adoptedSheets(root);
      const raw = nodeInfo.get(root).adoptedRaw, prev = raw.slice();
      raw.length = 0;
      for (const sheet of next) arrayPush(raw, sheet);
      adoptedChange(root, prev, raw);
    }
    function syncAdopted(root) {
      const list = nodeInfo.get(root).adoptedRaw;
      if (!list || !n.conn(requireNode(root))) return;
      let css = '';
      for (const sheet of list) if (sheet && !sheet.disabled) {
        const d = sheetData.get(sheet), body = d.rules.join('\n');
        css += (d.media ? '@media ' + d.media + ' {' + body + '}' : body) + '\n';
      }
      n.sheet(requireNode(root), css, '');
    }
    return {__proto__:null,CSSStyleDeclaration,CSSStyleSheet,StyleSheet,CSSRule,CSSStyleRule,CSSRuleList,
      inlineStyle,getComputedStyle,inlineSheet,sheetsFor,adoptedSheets,adoptSheets,sheetRules,syncAdopted};
  }
  class MediaQueryList extends EventTarget {
    constructor(key, media) { super(); illegal(key); this.media = media; }
    get matches() { return n.media(this.media); }
    addListener(cb) { this.addEventListener('change', cb); }
    removeListener(cb) { this.removeEventListener('change', cb); }
  }
  defHandler(MediaQueryList.prototype, 'change');
  function matchMedia(query) { return new MediaQueryList(token, String(query)); }

  const intersections = new SafeSet(), intersectionData = new SafeWeakMap(), intersectionEntries = new SafeWeakMap(), resizeData = new SafeWeakMap();
  let pendingIntersections = new SafeSet();
  class IntersectionObserverEntry {
    constructor(key, init) { illegal(key); intersectionEntries.set(this,init); }
  }
  for (const key of names('time target rootBounds boundingClientRect intersectionRect isIntersecting intersectionRatio isVisible')) {
    accessor(IntersectionObserverEntry.prototype,key,function () { return intersectionEntries.get(this)[key]; });
  }
  class IntersectionObserver {
    constructor(callback, options = {}) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      const threshold = options.threshold, values = threshold == null ? [0] : typeof threshold === 'number' ? [threshold] : arrayFrom(threshold, Number);
      if (arraySome(values, v => !(v >= 0 && v <= 1))) throw new RangeError('Invalid threshold');
      this.root = options.root ?? null;
      this.rootMargin = normalizeMargin(options.rootMargin ?? '0px');
      this.scrollMargin = normalizeMargin(options.scrollMargin ?? '0px');
      this.thresholds = objectFreeze([...new SafeSet(values.length ? arraySort(values, (a,b) => a-b) : [0])]);
      intersectionData.set(this, {callback,root:this.root,margin:words(this.rootMargin),targets:new SafeSet(),initial:new SafeSet(),records:[],refresh:false});
    }
    observe(target) {
      if (!(target instanceof Element)) throw new TypeError('Expected an Element');
      const d = intersectionData.get(this);
      if (d.targets.has(target)) return;
      d.targets.add(target); d.initial.add(target); intersections.add(this);
      scheduleIntersection(this);
    }
    unobserve(target) {
      const d = intersectionData.get(this);
      d.targets.delete(target); d.initial.delete(target);
      if (!d.targets.size) intersections.delete(this);
    }
    disconnect() {
      const d = intersectionData.get(this);
      d.targets.clear(); d.initial.clear(); d.records.length = 0; d.refresh = false;
      intersections.delete(this);
    }
    takeRecords() { const d = intersectionData.get(this), records = d.records; d.records = []; return records; }
  }
  function normalizeMargin(text) {
    const parts = words(text);
    if (!parts.length || parts.length > 4 || arraySome(parts, s => !/^[+-]?(?:\d+|\d*\.\d+)(?:px|%)$/.test(s))) fail('SyntaxError', 'Invalid observer margin');
    const [a, b = a, c = a, d = b] = parts;
    return [a,b,c,d].join(' ');
  }
  const viewportRect = [0,0,1280,800];
  function recordIntersections(d,rects,time) {
    const targets = d.refresh ? d.targets : d.initial;
    if (!targets.size) return;
    const rootRect = d.root instanceof Element ? intersectionRect(rects,requireNode(d.root)) : viewportRect;
    const margin = arrayMap(d.margin,v => parseFloat(v) * (v.endsWith('%') ? rootRect[2] / 100 : 1));
    const rootLeft = rootRect[0] - margin[3], rootRight = rootRect[0] + rootRect[2] + margin[1];
    const rootTop = rootRect[1] - margin[0], rootBottom = rootRect[1] + rootRect[3] + margin[2];
    for (const target of targets) {
      const id = requireNode(target), initial = d.initial.has(target), r = intersectionRect(rects,id);
      const top = Math.max(r[1] - scrollY,rootTop), bottom = Math.min(r[1] + r[3] - scrollY,rootBottom);
      const left = Math.max(r[0] - scrollX,rootLeft), right = Math.min(r[0] + r[2] - scrollX,rootRight);
      const visible = initial || n.conn(id) && !n.hidden(id) && right >= left && bottom >= top;
      const rect = rectFrom(r), intersection = visible ? initial ? rect : new DOMRect(left,top,right-left,bottom-top) : new DOMRect();
      const area = r[2] * r[3];
      arrayPush(d.records,new IntersectionObserverEntry(token,{time,target,rootBounds:rectFrom(rootRect),boundingClientRect:rect,
        intersectionRect:intersection,isIntersecting:visible,intersectionRatio:initial ? 1 : area ? intersection.width * intersection.height / area : Number(visible),isVisible:visible}));
    }
    d.initial.clear(); d.refresh = false;
  }
  function intersectionRect(rects,id) {
    let rect = rects.get(id);
    if (!rect) { rect = n.rect(id); rects.set(id,rect); }
    return rect;
  }
  function deliverIntersections() {
    const pending = pendingIntersections, rects = new SafeMap(), time = n.now();
    pendingIntersections = new SafeSet();
    for (const observer of pending) recordIntersections(intersectionData.get(observer),rects,time);
    for (const observer of pending) {
      const d = intersectionData.get(observer);
      if (!d.records.length) continue;
      const entries = d.records; d.records = [];
      try { functionCall(d.callback,observer,entries,observer); } catch (e) { reportError(e); }
    }
  }
  function scheduleIntersection(observer) {
    if (!pendingIntersections.size) macro(deliverIntersections);
    pendingIntersections.add(observer);
  }
  function updateIntersections() {
    for (const observer of intersections) {
      intersectionData.get(observer).refresh = true;
      scheduleIntersection(observer);
    }
  }
  class ResizeObserverEntry {
    constructor(key, target) {
      illegal(key);
      const {width, height} = rectFor(target);
      const size = objectFreeze({inlineSize:width, blockSize:height});
      this.target = target;
      this.contentRect = new DOMRectReadOnly(0, 0, width, height);
      this.borderBoxSize = this.contentBoxSize = this.devicePixelContentBoxSize = objectFreeze([size]);
    }
  }
  class ResizeObserver {
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      resizeData.set(this, {callback, targets:new SafeSet(), pending:new SafeSet(), scheduled:false});
    }
    observe(target) {
      if (!(target instanceof Element)) throw new TypeError('Expected an Element');
      const d = resizeData.get(this);
      if (d.targets.has(target)) return;
      d.targets.add(target); d.pending.add(target);
      if (d.scheduled) return;
      d.scheduled = true;
      macro(() => {
        d.scheduled = false;
        const entries = arrayFrom(d.pending, el => new ResizeObserverEntry(token, el));
        d.pending.clear();
        if (entries.length) functionCall(d.callback, this, entries, this);
      });
    }
    unobserve(target) { const d = resizeData.get(this); d.targets.delete(target); d.pending.delete(target); }
    disconnect() { const d = resizeData.get(this); d.targets.clear(); d.pending.clear(); }
  }
  function boundaryOffset(node, offset) {
    requireNode(node);
    if (node.nodeType === 10) fail('InvalidNodeTypeError', 'A doctype cannot contain a range boundary');
    offset = Number(offset) >>> 0;
    if (offset > nodeLength(node)) fail('IndexSizeError', 'The range offset is outside the node');
    return offset;
  }
  const nodeLength = node => isCharacter(node) ? node.length : n.kids(requireNode(node)).length;
  function childIndex(node) {
    const id = requireNode(node), parent = n.par(id);
    return parent ? n.kids(parent).indexOf(id) : -1;
  }
  function compareBoundary(a, ao, b, bo) {
    if (a === b) return Math.sign(ao - bo);
    if (a.getRootNode() !== b.getRootNode()) return 2;
    if (a.contains(b)) {
      let child = b;
      while (child.parentNode !== a) child = child.parentNode;
      return ao <= childIndex(child) ? -1 : 1;
    }
    if (b.contains(a)) return -compareBoundary(b, bo, a, ao);
    return n.cmp(requireNode(a), requireNode(b));
  }
  const ranges = new SafeWeakMap(), liveRanges = new SafeSet();
  function adjustRangeBoundaries(change) {
    for (const ref of liveRanges) {
      const range = ref.deref();
      if (!range) { liveRanges.delete(ref); continue; }
      const d = ranges.get(range);
      const start = change(d.start, d.so), end = change(d.end, d.eo);
      if (start) [d.start, d.so] = start;
      if (end) [d.end, d.eo] = end;
    }
  }
  function adjustBeforeRemoval(node, parent, index) {
    adjustRangeBoundaries((boundary, pos) => {
      if (boundary === parent) return pos > index ? [parent, pos - 1] : null;
      return node.contains(boundary) ? [parent,index] : null;
    });
  }
  function assignRange(r, start, so, end, eo) {
    const d = ranges.get(r);
    d.start = start; d.so = so; d.end = end; d.eo = eo;
  }
  class AbstractRange {
    constructor(key) { illegal(key); }
    get startContainer() { return ranges.get(this).start; }
    get startOffset() { return ranges.get(this).so; }
    get endContainer() { return ranges.get(this).end; }
    get endOffset() { return ranges.get(this).eo; }
    get collapsed() { const d = ranges.get(this); return d.start === d.end && d.so === d.eo; }
  }
  class StaticRange extends AbstractRange {
    constructor({startContainer, startOffset, endContainer, endOffset}) {
      super(token);
      const so = boundaryOffset(startContainer, startOffset), eo = boundaryOffset(endContainer, endOffset);
      ranges.set(this, {start:startContainer, so, end:endContainer, eo});
    }
  }
  class Range extends AbstractRange {
    constructor(doc = document) {
      super(token);
      if (!(doc instanceof Document)) throw new TypeError('Expected a Document');
      ranges.set(this, {start:doc, end:doc, so:0, eo:0});
      if (weakSupport) liveRanges.add(new NativeWeakRef(this));
    }
    get commonAncestorContainer() {
      const d = ranges.get(this);
      for (let node = d.start; node; node = node.parentNode) if (node.contains(d.end)) return node;
      return d.start.getRootNode();
    }
    setStart(node, offset) {
      offset = boundaryOffset(node, offset);
      const d = ranges.get(this);
      if (compareBoundary(node, offset, d.end, d.eo) > 0) assignRange(this, node, offset, node, offset);
      else { d.start = node; d.so = offset; }
    }
    setEnd(node, offset) {
      offset = boundaryOffset(node, offset);
      const d = ranges.get(this), relative = compareBoundary(d.start, d.so, node, offset);
      if (relative > 0) assignRange(this, node, offset, node, offset);
      else { d.end = node; d.eo = offset; }
    }
    setStartBefore(node) { const parent = node.parentNode; if (!parent) fail('InvalidNodeTypeError', 'Node has no parent'); this.setStart(parent, childIndex(node)); }
    setStartAfter(node) { const parent = node.parentNode; if (!parent) fail('InvalidNodeTypeError', 'Node has no parent'); this.setStart(parent, childIndex(node) + 1); }
    setEndBefore(node) { const parent = node.parentNode; if (!parent) fail('InvalidNodeTypeError', 'Node has no parent'); this.setEnd(parent, childIndex(node)); }
    setEndAfter(node) { const parent = node.parentNode; if (!parent) fail('InvalidNodeTypeError', 'Node has no parent'); this.setEnd(parent, childIndex(node) + 1); }
    selectNode(node) {
      const parent = node.parentNode;
      if (!parent) fail('InvalidNodeTypeError', 'Node has no parent');
      const index = childIndex(node);
      assignRange(this, parent, index, parent, index + 1);
    }
    selectNodeContents(node) { boundaryOffset(node, 0); assignRange(this, node, 0, node, nodeLength(node)); }
    collapse(toStart = false) {
      const {start, so, end, eo} = ranges.get(this);
      if (toStart) assignRange(this, start, so, start, so); else assignRange(this, end, eo, end, eo);
    }
    compareBoundaryPoints(how, other) {
      const a = ranges.get(this), b = ranges.get(other);
      if (!b) throw new TypeError('Expected a Range');
      let result;
      switch (Number(how)) {
        case 0: result = compareBoundary(a.start, a.so, b.start, b.so); break;
        case 1: result = compareBoundary(a.end, a.eo, b.start, b.so); break;
        case 2: result = compareBoundary(a.end, a.eo, b.end, b.eo); break;
        case 3: result = compareBoundary(a.start, a.so, b.end, b.eo); break;
        default: fail('NotSupportedError', 'Invalid boundary comparison');
      }
      if (result === 2) fail('WrongDocumentError', 'The ranges belong to different trees');
      return result;
    }
    comparePoint(node, offset) {
      offset = boundaryOffset(node, offset);
      if (node.getRootNode() !== this.startContainer.getRootNode()) fail('WrongDocumentError', 'The point is in another tree');
      const {start, so, end, eo} = ranges.get(this);
      return compareBoundary(node, offset, start, so) < 0 ? -1 : compareBoundary(node, offset, end, eo) > 0 ? 1 : 0;
    }
    isPointInRange(node, offset) {
      return node.getRootNode() === this.startContainer.getRootNode() && this.comparePoint(node, offset) === 0;
    }
    intersectsNode(node) {
      if (node.getRootNode() !== this.startContainer.getRootNode()) return false;
      const parent = node.parentNode;
      if (!parent) return true;
      const i = childIndex(node), d = ranges.get(this);
      return compareBoundary(parent, i + 1, d.start, d.so) > 0 && compareBoundary(parent, i, d.end, d.eo) < 0;
    }
    cloneRange() {
      const r = new Range();
      objectAssign(ranges.get(r), ranges.get(this));
      return r;
    }
    createContextualFragment(html) {
      const node = this.startContainer;
      return makeFragment(node instanceof Element ? node : node.parentElement || node.ownerDocument?.body || document.body || document.documentElement, String(html));
    }
    cloneContents() { return rangeContents(this, 'clone'); }
    extractContents() { return rangeContents(this, 'extract'); }
    deleteContents() { rangeContents(this, 'delete'); }
    insertNode(node) {
      requireNode(node);
      const {start, so} = ranges.get(this);
      const wasCollapsed = this.collapsed;
      let parent = start, before;
      if (start instanceof Text) {
        parent = start.parentNode;
        if (!parent) fail('HierarchyRequestError', 'Cannot insert relative to detached text');
        validateInsertion(requireNode(parent), requireNode(node), requireNode(start));
        before = start.splitText(so);
      } else {
        if (isCharacter(start)) fail('HierarchyRequestError', 'Cannot insert into character data');
        before = start.childNodes.item(so);
      }
      let i = before ? childIndex(before) : nodeLength(parent);
      const count = node instanceof DocumentFragment ? node.childNodes.length : 1;
      if (node.parentNode === parent && childIndex(node) < i) i--;
      parent.insertBefore(node, before);
      if (wasCollapsed) this.setEnd(parent, i + count);
    }
    surroundContents(node) {
      if (!(node instanceof Element)) fail('InvalidNodeTypeError', 'Expected an Element');
      const {start, end} = ranges.get(this), common = this.commonAncestorContainer;
      for (const boundary of [start, end]) {
        for (let p = boundary; p && p !== common; p = p.parentNode) if (!(p instanceof Text)) {
          fail('InvalidStateError', 'The range partially contains a non-text node');
        }
      }
      const content = this.extractContents();
      node.replaceChildren();
      this.insertNode(node); node.appendChild(content);
      this.selectNode(node);
    }
    getBoundingClientRect() {
      const node = this.commonAncestorContainer;
      const el = node instanceof Element ? node : node.parentElement;
      return el ? rectFor(el) : new DOMRect();
    }
    getClientRects() {
      const node = this.commonAncestorContainer;
      const el = node instanceof Element ? node : node.parentElement;
      return el ? rectList(el) : [];
    }
    toString() {
      const {start, so, end, eo} = ranges.get(this);
      if (start === end && start instanceof Text) return start.data.slice(so, eo);
      if (this.collapsed) return '';
      const root = this.commonAncestorContainer;
      let text = '';
      for (let node = root; node; node = nextTree(node, root)) if (node instanceof Text && this.intersectsNode(node)) {
        text += node.data.slice(node === start ? so : 0, node === end ? eo : node.length);
      }
      return text;
    }
    detach() {}
  }
  for (const [i, key] of names('START_TO_START START_TO_END END_TO_END END_TO_START').entries()) {
    for (const p of [Range, Range.prototype]) objectDefineProperty(p, key, {value:i});
  }
  function rangeContents(range, mode) {
    const {start, so, end, eo} = ranges.get(range);
    const common = range.commonAncestorContainer, doc = common.ownerDocument || common;
    const fragment = mode === 'delete' ? null : doc.createDocumentFragment();
    if (range.collapsed) return fragment;
    if (start === end && isCharacter(start)) {
      if (fragment) { const copy = start.cloneNode(); copy.data = start.data.slice(so, eo); fragment.appendChild(copy); }
      if (mode !== 'clone') { start.deleteData(so, eo - so); range.collapse(true); }
      return fragment;
    }
    let collapseNode = start, collapseOffset = so;
    if (!start.contains(end)) {
      let p = start;
      while (p.parentNode && !p.parentNode.contains(end)) p = p.parentNode;
      collapseNode = p.parentNode; collapseOffset = childIndex(p) + 1;
    }
    const tasks = [], rootChildren = common.childNodes;
    for (let i = rootChildren.length - 1; i >= 0; i--) arrayPush(tasks, [rootChildren[i], fragment, common, i]);
    const mutations = [];
    while (tasks.length) {
      const [node, target, parent, i] = tasks.pop();
      if (compareBoundary(parent, i + 1, start, so) <= 0 || compareBoundary(parent, i, end, eo) >= 0) continue;
      if (compareBoundary(parent, i, start, so) >= 0 && compareBoundary(parent, i + 1, end, eo) <= 0) {
        if (fragment && node.nodeType === 10) fail('HierarchyRequestError', 'A doctype cannot be included in the result');
        if (mode === 'clone') target.appendChild(node.cloneNode(true));
        else if (target) {
          const marker = doc.createComment('');
          target.appendChild(marker);
          arrayPush(mutations, [node, marker]);
        } else arrayPush(mutations, [node, null]);
      } else if (isCharacter(node)) {
        const from = node === start ? so : 0, to = node === end ? eo : node.length;
        if (target) { const copy = node.cloneNode(); copy.data = node.data.slice(from, to); target.appendChild(copy); }
        if (mode !== 'clone') arrayPush(mutations, [node, null, from, to]);
      } else {
        let branch = null;
        if (target) { branch = node.cloneNode(false); target.appendChild(branch); }
        const children = node.childNodes;
        for (let j = children.length - 1; j >= 0; j--) arrayPush(tasks, [children[j], branch, node, j]);
      }
    }
    for (const [node, marker, from, to] of mutations) {
      if (from !== undefined) node.deleteData(from, to - from);
      else if (marker) marker.parentNode.replaceChild(node, marker);
      else removeNode(node);
    }
    if (mode !== 'clone') {
      collapseOffset = Math.min(collapseOffset, nodeLength(collapseNode));
      assignRange(range, collapseNode, collapseOffset, collapseNode, collapseOffset);
    }
    return fragment;
  }
  const selectionData = new SafeWeakMap();
  class Selection {
    constructor(key, root) { illegal(key); selectionData.set(this, {root, range:null, backward:false}); }
    get anchorNode() { const d = selectionData.get(this); return !d.range ? null : d.backward ? d.range.endContainer : d.range.startContainer; }
    get anchorOffset() { const d = selectionData.get(this); return !d.range ? 0 : d.backward ? d.range.endOffset : d.range.startOffset; }
    get focusNode() { const d = selectionData.get(this); return !d.range ? null : d.backward ? d.range.startContainer : d.range.endContainer; }
    get focusOffset() { const d = selectionData.get(this); return !d.range ? 0 : d.backward ? d.range.startOffset : d.range.endOffset; }
    get isCollapsed() { return selectionData.get(this).range?.collapsed ?? true; }
    get rangeCount() { return selectionData.get(this).range ? 1 : 0; }
    get type() { return this.rangeCount ? this.isCollapsed ? 'Caret' : 'Range' : 'None'; }
    get direction() { return !this.rangeCount || this.isCollapsed ? 'none' : selectionData.get(this).backward ? 'backward' : 'forward'; }
    getRangeAt(index) {
      const range = selectionData.get(this).range;
      if (Number(index) !== 0 || !range) fail('IndexSizeError', 'No range at this index');
      return range;
    }
    addRange(range) {
      if (!(range instanceof Range)) throw new TypeError('Expected a Range');
      const d = selectionData.get(this);
      if (d.range || range.startContainer.getRootNode() !== d.root) return;
      d.range = range; d.backward = false; selectionChanged(d.root);
    }
    removeRange(range) {
      if (selectionData.get(this).range !== range) fail('NotFoundError', 'That range is not selected');
      this.removeAllRanges();
    }
    removeAllRanges() { const d = selectionData.get(this); if (d.range) { d.range = null; selectionChanged(d.root); } }
    empty() { this.removeAllRanges(); }
    collapse(node, offset = 0) {
      if (node == null) { this.removeAllRanges(); return; }
      this.setBaseAndExtent(node, offset, node, offset);
    }
    setPosition(node, offset) { this.collapse(node, offset); }
    collapseToStart() {
      const range = selectionData.get(this).range;
      if (!range) fail('InvalidStateError', 'There is no selected range');
      this.collapse(range.startContainer, range.startOffset);
    }
    collapseToEnd() {
      const range = selectionData.get(this).range;
      if (!range) fail('InvalidStateError', 'There is no selected range');
      this.collapse(range.endContainer, range.endOffset);
    }
    extend(node, offset = 0) {
      if (!this.anchorNode) fail('InvalidStateError', 'There is no selected range');
      this.setBaseAndExtent(this.anchorNode, this.anchorOffset, node, offset);
    }
    setBaseAndExtent(anchor, anchorOffset, focus, focusOffset) {
      const d = selectionData.get(this);
      anchorOffset = boundaryOffset(anchor, anchorOffset); focusOffset = boundaryOffset(focus, focusOffset);
      if (anchor.getRootNode() !== d.root || focus.getRootNode() !== d.root) return;
      const range = new Range(d.root.ownerDocument || d.root);
      d.backward = compareBoundary(anchor, anchorOffset, focus, focusOffset) > 0;
      if (d.backward) assignRange(range, focus, focusOffset, anchor, anchorOffset);
      else assignRange(range, anchor, anchorOffset, focus, focusOffset);
      d.range = range; selectionChanged(d.root);
    }
    selectAllChildren(node) { this.setBaseAndExtent(node, 0, node, nodeLength(node)); }
    containsNode(node, partly = false) {
      const r = selectionData.get(this).range;
      if (!r || !r.intersectsNode(node)) return false;
      if (partly) return true;
      const parent = node.parentNode, index = childIndex(node);
      return parent ? r.isPointInRange(parent, index) && r.isPointInRange(parent, index + 1) : false;
    }
    deleteFromDocument() { selectionData.get(this).range?.deleteContents(); }
    toString() { return selectionData.get(this).range?.toString() ?? ''; }
  }
  function selectionFor(root) { const d = nodeInfo.get(root); return d.selectionObject ??= new Selection(token, root); }
  function selectionChanged(root) {
    const d = nodeInfo.get(root);
    if (d.selectionPending) return;
    d.selectionPending = true;
    macro(() => { d.selectionPending = false; dispatch(root, new Event('selectionchange')); });
  }
  function nextTree(node, root, skip = false) {
    if (!skip && node.firstChild) return node.firstChild;
    while (node && node !== root) {
      if (node.nextSibling) return node.nextSibling;
      node = node.parentNode;
    }
    return null;
  }
  class FileList {
    constructor(key) { illegal(key); }
    get length() { return fileListData.get(this).length; }
    item(i) { return fileListData.get(this)[Number(i) >>> 0] ?? null; }
    [Symbol.iterator]() { return fileListData.get(this)[Symbol.iterator](); }
  }
  const fileListData = new SafeWeakMap(), fileBytes = new SafeWeakMap();
  function newFileList(files) {
    const raw = new FileList(token), proxy = indexed(raw, () => files.length, i => files[i] ?? null);
    fileListData.set(raw, files); fileListData.set(proxy, files);
    return proxy;
  }
  function fileList(input) {
    const d = nodeInfo.get(input);
    if (d.assignedFiles) return d.assignedFiles;
    const files = n.files(d.id), key = arrayMap(files, f => f.name + '\0' + f.size + '\0' + f.type + '\0' + (f.path ?? '')).join('\n');
    if (d.files && d.fileKey === key) return d.files;
    const list = arrayMap(files, (info, i) => {
      const bytes = n.readFile(d.id, i);
      const file = new g.File([bytes], info.name, {type:info.type});
      if (bytes instanceof ArrayBuffer) fileBytes.set(file, bytes);
      return file;
    });
    d.fileKey = key;
    return d.files = newFileList(list);
  }
  function emptyFile() {
    const file = new g.File([], '', {type:'application/octet-stream'});
    fileBytes.set(file, new ArrayBuffer(0));
    return file;
  }
  function formEntries(form, submitter = null) {
    if (!(form instanceof HTMLFormElement)) throw new TypeError('Expected an HTMLFormElement');
    if (submitter != null && !isSubmitter(submitter)) throw new TypeError('Expected a submit button');
    if (submitter != null && formOf(submitter) !== form) fail('NotFoundError', 'The submitter belongs to another form');
    const entries = [];
    let controls = formControls(form);
    if (submitter instanceof HTMLInputElement && submitter.type === 'image') {
      controls = arraySort(controls.concat(requireNode(submitter)), n.cmp);
    }
    for (const id of controls) {
      if (n.disabled(id)) continue;
      const el = wrap(id), type = el.type, name = el.getAttribute('name') || '';
      if (el.closest('datalist')) continue;
      const custom = nodeInfo.get(el).custom;
      if (custom?.formAssociated) {
        const v = nodeInfo.get(el).internals && internalsData.get(nodeInfo.get(el).internals).value;
        if (g.FormData && v instanceof g.FormData) for (const entry of v) arrayPush(entries, entry);
        else if (v != null && name) arrayPush(entries, [name, v]);
        continue;
      }
      if (el instanceof HTMLInputElement && type === 'image') {
        if (el === submitter) {
          const prefix = name ? name + '.' : '';
          arrayPush(entries, [prefix + 'x', '0'], [prefix + 'y', '0']);
        }
        continue;
      }
      if (!name) continue;
      if (el instanceof HTMLButtonElement || el instanceof HTMLInputElement && /^(submit|button|reset)$/.test(type)) {
        if (el === submitter) arrayPush(entries, [name, el.value]);
      } else if (el instanceof HTMLSelectElement) {
        for (const option of optionsOf(el)) if (n.optSel(option) && !n.disabled(option) && n.attr(n.par(option),'disabled') == null) arrayPush(entries, [name, n.val(option)]);
      } else if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
        if (/^(checkbox|radio)$/.test(type) && !el.checked) continue;
        if (type === 'file') {
          const list = el.files;
          if (!list.length) arrayPush(entries, [name, emptyFile()]); else for (const file of list) arrayPush(entries, [name, file]);
        } else arrayPush(entries, [name, type === 'hidden' && ascii(name) === '_charset_' ? 'UTF-8' : el.value]);
        if (el.dirName) arrayPush(entries, [el.dirName, el.dir === 'rtl' ? 'rtl' : 'ltr']);
      }
    }
    return entries;
  }
  const invalidFlags = names('valueMissing typeMismatch patternMismatch tooLong tooShort rangeUnderflow rangeOverflow stepMismatch badInput customError');
  const validityData = new SafeWeakMap();
  class ValidityState {
    constructor(key, el) { illegal(key); validityData.set(this, el); }
    get valid() { const state = controlValidity(validityData.get(this)); return arrayEvery(invalidFlags, key => !state[key]); }
  }
  for (const key of invalidFlags) accessor(ValidityState.prototype, key, function () { return !!controlValidity(validityData.get(this))[key]; });
  function willValidate(el) {
    if (n.disabled(requireNode(el)) || el.closest('datalist') || el.readOnly) return false;
    if (el instanceof HTMLInputElement) return !/^(hidden|button|reset)$/.test(el.type);
    if (el instanceof HTMLButtonElement) return el.type === 'submit';
    return el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement || !!nodeInfo.get(el).custom?.formAssociated;
  }
  function controlValidity(el) {
    const d = nodeInfo.get(el);
    if (d.internals && d.custom?.formAssociated) return internalsData.get(d.internals).flags || {};
    const state = {customError:!!d.customValidity};
    if (!willValidate(el)) return state;
    const value = el.value ?? '', type = el.type;
    if (el.required) {
      if (type === 'checkbox') state.valueMissing = !el.checked;
      else if (type === 'radio' && el.name) {
        const root = n.root(d.id);
        state.valueMissing = !arraySome(n.qsa(root, 'input[type=radio]'), id => n.attr(id, 'name') === el.name && n.formOwner(id) === n.formOwner(d.id) && n.chk(id));
      } else if (type === 'file') state.valueMissing = !el.files.length;
      else state.valueMissing = value === '';
    }
    if (!value) return state;
    if (el instanceof HTMLInputElement) {
      if (type === 'email') state.typeMismatch = arraySome(el.multiple ? value.split(',') : [value], v => !/^[^\s@]+@[^\s@.,]+(?:\.[^\s@.,]+)*$/.test(v.trim()));
      else if (type === 'url') state.typeMismatch = !n.url(value, '');
      if (el.hasAttribute('pattern')) {
        try { state.patternMismatch = !(new RegExp('^(?:' + el.pattern + ')$', 'u')).test(value); } catch (_) {}
      }
      const numeric = el.valueAsNumber;
      if (Number.isFinite(numeric) && /^(number|range)$/.test(type)) {
        const lo = el.min === '' ? NaN : Number(el.min), hi = el.max === '' ? NaN : Number(el.max);
        state.rangeUnderflow = numeric < lo; state.rangeOverflow = numeric > hi;
        const step = el.step === '' ? 1 : Number(el.step), delta = (numeric - (Number.isFinite(lo) ? lo : 0)) / step;
        state.stepMismatch = step > 0 && Math.abs(delta - Math.round(delta)) > 1e-7;
      }
    }
    if (d.userEdited) {
      state.tooLong = el.maxLength >= 0 && value.length > el.maxLength;
      state.tooShort = el.minLength >= 0 && value.length < el.minLength;
    }
    return state;
  }
  function validationMessage(el) {
    if (!willValidate(el)) return '';
    const d = nodeInfo.get(el);
    const custom = d.customValidity || (d.internals ? internalsData.get(d.internals).message : '');
    if (custom) return custom;
    const state = controlValidity(el);
    if (state.valueMissing) return 'Please fill out this field.';
    if (state.typeMismatch) return 'Please enter a valid value.';
    if (state.patternMismatch) return 'Please match the requested format.';
    if (arraySome(invalidFlags, key => state[key])) return 'Please enter a valid value.';
    return '';
  }
  function checkControl(el, trusted) {
    if (!willValidate(el) || arrayEvery(invalidFlags, key => !controlValidity(el)[key])) return true;
    dispatch(el, new Event('invalid', {cancelable:true}), trusted);
    return false;
  }
  function validateForm(form, trusted) {
    let valid = true;
    for (const id of formControls(form)) if (!checkControl(wrap(id), trusted)) valid = false;
    return valid;
  }
  for (const C of [HTMLInputElement, HTMLTextAreaElement, HTMLButtonElement, HTMLSelectElement, HTMLFieldSetElement, HTMLOutputElement]) {
    accessor(C.prototype, 'willValidate', function () { return willValidate(this); });
    accessor(C.prototype, 'validity', function () { const d = nodeInfo.get(this); return d.validity ??= new ValidityState(token, this); });
    accessor(C.prototype, 'validationMessage', function () { return validationMessage(this); });
    expose(C.prototype, {
      setCustomValidity(value) {
        const d = nodeInfo.get(this);
        d.customValidity = String(value);
        n.setCustomValidity?.(d.id,d.customValidity);
      },
      checkValidity() { return checkControl(this, false); },
      reportValidity() { return checkControl(this, false); }
    });
  }
  const internalsData = new SafeWeakMap();
  class ElementInternals {
    constructor(key, el) { illegal(key); internalsData.set(this, {el}); }
    get shadowRoot() { return wrap(n.shadowOf(requireNode(internalsData.get(this).el))); }
    get form() { return formOfCustom(internalsTarget(this)); }
    get labels() { return labelsOf(internalsTarget(this)); }
    get willValidate() { return willValidate(internalsTarget(this)); }
    get validity() { const d = internalsData.get(this); internalsTarget(this); return d.validity ??= new ValidityState(token,d.el); }
    get validationMessage() { return validationMessage(internalsTarget(this)); }
    setFormValue(value, state = value) {
      internalsTarget(this);
      const d = internalsData.get(this);
      d.value = value; d.state = state;
    }
    setValidity(flags = {}, message = '', anchor) {
      const el = internalsTarget(this), d = internalsData.get(this), values = {};
      for (const key of invalidFlags) if (flags[key]) values[key] = true;
      if (objectKeys(values).length && !message) throw new TypeError('An invalid control requires a validation message');
      if (anchor != null && !el.contains(anchor)) fail('NotFoundError', 'The validation anchor is outside this element');
      d.flags = values; d.message = String(message); d.anchor = anchor;
      n.setCustomValidity?.(requireNode(el),objectKeys(values).length ? d.message : '');
    }
    checkValidity() { return checkControl(internalsTarget(this), false); }
    reportValidity() { return checkControl(internalsTarget(this), false); }
  }
  function internalsTarget(internals) {
    const el = internalsData.get(internals).el;
    if (!nodeInfo.get(el).custom?.formAssociated) fail('NotSupportedError', 'This custom element is not form-associated');
    return el;
  }
  function attachInternals(el) {
    const d = nodeInfo.get(el);
    if (!d.custom || d.custom.base !== d.custom.name || d.internals) fail('NotSupportedError', 'ElementInternals cannot be attached here');
    return d.internals = new ElementInternals(token, el);
  }
  function formOfCustom(el) {
    const ref = el.getAttribute('form');
    if (ref != null) {
      const form = el.getRootNode().getElementById?.(ref);
      return form instanceof HTMLFormElement ? form : null;
    }
    return el.closest('form');
  }
  function associateControl(el, connected) {
    if (connected) customControls.add(el); else customControls.delete(el);
    const d = nodeInfo.get(el), owner = connected ? formOfCustom(el) : null;
    if ((d.associatedForm ?? null) !== owner) { d.associatedForm = owner; react(el, 'formAssociatedCallback', [owner]); }
    const disabled = n.disabled(d.id) || el.hasAttribute('disabled');
    if (!!d.formDisabled !== disabled) { d.formDisabled = disabled; react(el, 'formDisabledCallback', [disabled]); }
  }
  function isSubmitter(el) {
    return el instanceof HTMLButtonElement && el.type === 'submit' || el instanceof HTMLInputElement && (el.type === 'submit' || el.type === 'image');
  }
  function resetForm(form, trusted) {
    if (!dispatch(form, new Event('reset', {bubbles:true, cancelable:true}), trusted)) return false;
    const id = requireNode(form), controls = formControls(form);
    n.resetForm(id);
    for (const child of controls) {
      const el = cached(child);
      if (!el) continue;
      const d = nodeInfo.get(el);
      d.userEdited = false; d.selection = undefined; d.fileKey = undefined; d.assignedFiles = undefined;
      if (el instanceof HTMLOutputElement) el.value = el.defaultValue;
      if (d.custom?.formAssociated) react(el, 'formResetCallback');
    }
    return true;
  }
  const newline = /\r\n|\r|\n/g;
  function lineEndings(value) { return String(value).replace(newline, '\r\n'); }
  function urlEncode(value) {
    const bytes = new Uint8Array(n.utf8e(lineEndings(value)));
    let out = '';
    const hex = '0123456789ABCDEF';
    for (const b of bytes) {
      if (b === 32) out += '+';
      else if (b >= 48 && b <= 57 || b >= 65 && b <= 90 || b >= 97 && b <= 122 || b === 42 || b === 45 || b === 46 || b === 95) out += String.fromCharCode(b);
      else out += '%' + hex[b >> 4] + hex[b & 15];
    }
    return out;
  }
  const fileName = value => typeof value === 'string' ? value : String(value?.name ?? 'blob');
  function urlEncoded(entries) { return arrayMap(entries, ([key, value]) => urlEncode(key) + '=' + urlEncode(fileName(value))).join('&'); }
  const quotedField = value => lineEndings(value).replace(/[\r\n"]/g, s => s === '\r' ? '%0D' : s === '\n' ? '%0A' : '%22');
  function multipart(entries, nav) {
    const rand = new Uint8Array(n.random(16));
    const boundary = '----moteFormBoundary' + arrayFrom(rand, x => x.toString(16).padStart(2, '0')).join('');
    const type = 'multipart/form-data; boundary=' + boundary;
    const chunks = [];
    for (const [key, value] of entries) {
      const head = '--' + boundary + '\r\nContent-Disposition: form-data; name="' + quotedField(key) + '"';
      if (typeof value === 'string') arrayPush(chunks, n.utf8e(head + '\r\n\r\n' + lineEndings(value) + '\r\n'));
      else {
        const mime = String(value.type || 'application/octet-stream').replace(/[\r\n]/g, '');
        arrayPush(chunks, n.utf8e(head + '; filename="' + quotedField(fileName(value)) + '"\r\nContent-Type: ' + mime + '\r\n\r\n'));
        arrayPush(chunks, fileBytes.get(value) ?? value.arrayBuffer());
        arrayPush(chunks, n.utf8e('\r\n'));
      }
    }
    arrayPush(chunks, n.utf8e('--' + boundary + '--\r\n'));
    const finish = buffers => {
      const result = new Uint8Array(arrayReduce(buffers, (total,b) => total + b.byteLength, 0));
      let offset = 0;
      for (const buf of buffers) { result.set(new Uint8Array(buf), offset); offset += buf.byteLength; }
      nav(result.buffer, type);
    };
    if (arraySome(chunks, chunk => !(chunk instanceof ArrayBuffer))) promiseThen(promiseAll(chunks), finish, reportError); else finish(chunks);
  }
  const submitting = new SafeWeakSet();
  function submitForm(form, submitter, trusted, direct) {
    if (!form.isConnected || submitting.has(form)) return false;
    submitting.add(form);
    try {
      if (!direct) {
        if (!form.noValidate && !submitter?.formNoValidate && !validateForm(form, trusted)) return false;
        if (!dispatch(form, new SubmitEvent('submit', {bubbles:true, cancelable:true, submitter}), trusted)) return false;
        if (!form.isConnected) return false;
      }
      const override = (attr, regular) => submitter?.hasAttribute(attr) ? submitter.getAttribute(attr) : regular;
      const method = ascii(override('formmethod', form.method));
      if (method === 'dialog') {
        const dialog = form.closest('dialog');
        if (dialog instanceof HTMLDialogElement) closeDialog(dialog, submitter?.value ?? '', trusted);
        return !!dialog;
      }
      const target = override('formtarget', form.target || form.ownerDocument.querySelector('base[target]')?.getAttribute('target') || '');
      const rawAction = override('formaction', form.action);
      const action = rawAction ? resolveURL(rawAction, form.baseURI) : form.ownerDocument.URL;
      let entries = formEntries(form, submitter);
      if (g.FormData) {
        const data = new g.FormData();
        for (const [key, value] of entries) data.append(key, value);
        dispatch(form, makeEvent('formdata', {bubbles:true, formData:data}), trusted);
        entries = arrayFrom(data);
      }
      if (method !== 'post') {
        const url = n.url(action, form.baseURI);
        if (!url) return false;
        const base = url[0].split('#',1)[0].split('?',1)[0];
        const query = urlEncoded(entries);
        navigate(base + '?' + query + url[9], {target,form:true});
        return true;
      }
      const encoding = ascii(override('formenctype', form.enctype));
      const nav = (body, contentType) => navigate(action, {method:'POST',body,contentType,target,form:true});
      if (encoding === 'multipart/form-data') multipart(entries, nav);
      else if (encoding === 'text/plain') nav(n.utf8e(arrayMap(entries, ([key,v]) => lineEndings(key) + '=' + lineEndings(fileName(v)) + '\r\n').join('')), 'text/plain');
      else nav(n.utf8e(urlEncoded(entries)), 'application/x-www-form-urlencoded');
      return true;
    } finally { submitting.delete(form); }
  }

  const modalDialogs = new SafeSet(), popovers = new SafeSet(), captures = new SafeMap(), pressedPointers = new SafeSet();
  let focusModality = 'keyboard';
  H.modalDialog = () => {
    let id = 0;
    for (const el of modalDialogs) {
      if (!el.isConnected || !el.open) { modalDialogs.delete(el); continue; }
      id = requireNode(el);
    }
    return id;
  };
  function queueToggle(el, from, to, trusted = false, source = null) {
    const d = nodeInfo.get(el);
    const pending = d.toggle;
    if (pending) { pending.to = to; pending.source = source; pending.trusted = trusted; return; }
    const change = {from, to, source, trusted};
    d.toggle = change;
    macro(() => {
      d.toggle = null;
      dispatch(el, toggleEvent('toggle', change.from, change.to, change.source, false), change.trusted);
    });
  }
  function toggleEvent(type, from, to, source, cancelable) {
    return makeEvent(type, {oldState:from ? 'open' : 'closed', newState:to ? 'open' : 'closed', source, cancelable});
  }
  function showDialog(el, modal, trusted = false) {
    const d = nodeInfo.get(el);
    if (el.open) {
      if (modalDialogs.has(el) !== modal) fail('InvalidStateError', 'Dialog is already open in another mode');
      return;
    }
    if (modal && (!el.isConnected || d.popover)) fail('InvalidStateError', 'Dialog cannot be shown modally');
    if (!dispatch(el, toggleEvent('beforetoggle', false, true, null, true), trusted)) return;
    if (el.open) return;
    d.restoreFocus = deepActive(el.ownerDocument);
    el.open = true;
    if (modal) { modalDialogs.add(el); n.setModal?.(requireNode(el), true); }
    queueToggle(el, false, true, trusted);
    const focus = el.querySelector('[autofocus]') || arrayFind(arrayFrom(el.querySelectorAll(focusSelector)), isFocusable);
    focusNode(focus || el, trusted);
  }
  function closeDialog(el, value, trusted) {
    if (!el.open) return;
    dispatch(el, toggleEvent('beforetoggle', true, false, null, false), trusted);
    const d = nodeInfo.get(el);
    el.open = false;
    modalDialogs.delete(el);
    if (value !== undefined) el.returnValue = value;
    const restore = d.restoreFocus;
    d.restoreFocus = null;
    if (restore?.isConnected && el.contains(deepActive(el.ownerDocument))) focusNode(restore, trusted);
    queueToggle(el, true, false, trusted);
    macro(() => dispatch(el, new Event('close'), trusted));
  }
  function requestClose(el, value, trusted) {
    if (el.open && dispatch(el, new Event('cancel', {cancelable:true}), trusted)) closeDialog(el, value, trusted);
  }
  function togglePopover(el, open, source = null, trusted = false) {
    const d = nodeInfo.get(el), old = !!d.popover;
    if (!el.popover || !el.isConnected || modalDialogs.has(el)) fail('InvalidStateError', 'This element is not a connected popover');
    if (old === open) return open;
    if (!dispatch(el, toggleEvent('beforetoggle', old, open, source, open), trusted)) return old;
    if (open) {
      if (el.popover === 'auto') for (const other of popovers) {
        if (other !== el && other.popover === 'auto' && !other.contains(source)) togglePopover(other, false, null, trusted);
      }
      d.popover = true; popovers.add(el);
      n.setPopoverOpen?.(requireNode(el), true);
      el.querySelector('[autofocus]')?.focus();
    } else {
      d.popover = false; popovers.delete(el);
      n.setPopoverOpen?.(requireNode(el), false);
    }
    queueToggle(el, old, open, trusted, source);
    return open;
  }
  function deepActive(doc) { const el = wrap(n.focused()); return el?.ownerDocument === doc ? el : null; }
  function focusNode(el, trusted, options) {
    if (el && n.shadowOf(requireNode(el))) {
      const shadow = wrap(n.shadowOf(requireNode(el)));
      if (shadow.delegatesFocus) el = arrayFind(arrayFrom(shadow.querySelectorAll(focusSelector)), isFocusable) || el;
    }
    const old = deepActive(el?.ownerDocument || document);
    if (old === el || el && (!el.isConnected || n.disabled(requireNode(el)) || n.hidden(requireNode(el)))) return;
    const oldInfo = old && nodeInfo.get(old);
    if (old) {
      n.focus(0);
      n.setFocusVisible?.(false);
      if (oldInfo.changeOnBlur && oldInfo.focusValue !== readEditable(old)) {
        oldInfo.changeOnBlur = false;
        dispatch(old, new Event('change', {bubbles:true}), trusted);
      }
      dispatch(old, new FocusEvent('blur', {relatedTarget:el, composed:true}), trusted);
      dispatch(old, new FocusEvent('focusout', {relatedTarget:el, bubbles:true, composed:true}), trusted);
    }
    if (el && el.isConnected) {
      n.focus(requireNode(el));
      n.setFocusVisible?.(focusModality !== 'pointer' || editable(el));
      const d = nodeInfo.get(el);
      d.focusValue = readEditable(el);
      dispatch(el, new FocusEvent('focus', {relatedTarget:old, composed:true}), trusted);
      dispatch(el, new FocusEvent('focusin', {relatedTarget:old, bubbles:true, composed:true}), trusted);
      if (!options?.preventScroll && trusted && el.getBoundingClientRect().top - scrollY >= 800) el.scrollIntoView();
    }
  }
  function focusableByDefault(el) {
    if (/^(a|area)$/.test(el.localName)) return el.hasAttribute('href');
    if (el.localName === 'input') return el.type !== 'hidden';
    return /^(button|select|textarea|iframe|summary)$/.test(el.localName) ||
      /^(audio|video)$/.test(el.localName) && el.hasAttribute('controls') || el.hasAttribute('contenteditable') && el.contentEditable !== 'false';
  }
  const focusSelector = 'a[href],area[href],audio[controls],video[controls],button,input,select,textarea,iframe,summary,[tabindex],[contenteditable]';
  function isFocusable(el) { return !!el && (el.hasAttribute('tabindex') || focusableByDefault(el)) && !n.disabled(requireNode(el)) && !n.hidden(requireNode(el)) && !el.closest('[inert]'); }
  function focusNext(old, backwards, trusted) {
    const root = wrap(H.modalDialog()) || document;
    const list = arrayFilter(arrayFrom(root.querySelectorAll(focusSelector)), el => el.tabIndex >= 0 && isFocusable(el));
    arraySort(list, (a,b) => (a.tabIndex || 32768) - (b.tabIndex || 32768));
    const i = list.indexOf(old);
    const next = list.length ? list[(i === -1 ? backwards ? list.length - 1 : 0 : (i + list.length + (backwards ? -1 : 1)) % list.length)] : null;
    focusNode(next, trusted);
  }
  function editingHost(el) {
    if (!(el instanceof Element)) return null;
    let host = null;
    for (let node = el; node; node = node.parentElement) {
      if (node.namespaceURI !== HTML) break;
      const ce = node.contentEditable;
      if (ce === 'false') break;
      if (ce === 'true' || ce === 'plaintext-only') host = node;
    }
    return host;
  }
  function visibleText(el) {
    if (!el.isConnected || n.hidden(requireNode(el))) return el.textContent;
    const pending = [el], out = [];
    while (pending.length) {
      const child = pending.pop();
      if (child === null) { if (out.length && !out[out.length - 1].endsWith('\n')) arrayPush(out, '\n'); continue; }
      if (child instanceof Text) { arrayPush(out, child.data); continue; }
      if (!(child instanceof Element)) continue;
      const id = requireNode(child);
      if (n.hiddenContent(id)) continue;
      const local = child.localName;
      if (local === 'br') { arrayPush(out, '\n'); continue; }
      if (/^(script|style|template)$/.test(local)) continue;
      const block = child !== el && /^(block|list-item|table|flex|grid|flow-root)$/.test(n.cs(id,'display'));
      if (block) { if (out.length && !out[out.length - 1].endsWith('\n')) arrayPush(out, '\n'); arrayPush(pending, null); }
      for (let c = child.lastChild; c; c = c.previousSibling) arrayPush(pending, c);
    }
    return out.join('').replace(/[ \t\f]+/g, ' ').replace(/^\n+|\n+$/g,'');
  }
  function setVisibleText(el, text) {
    const lines = String(text ?? '').split(/\r\n|\r|\n/);
    if (lines.length === 1) { el.textContent = lines[0]; return; }
    const doc = el.ownerDocument, fragment = doc.createDocumentFragment();
    for (let i = 0; i < lines.length; i++) {
      if (i) fragment.appendChild(doc.createElement('br'));
      if (lines[i]) fragment.appendChild(doc.createTextNode(lines[i]));
    }
    el.replaceChildren(fragment);
  }
  function editable(el) {
    return !!editingHost(el) || !el.readOnly && (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement && fillTypes.has(el.type));
  }
  function readEditable(el) { return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement ? el.value : editingHost(el)?.textContent ?? null; }
  function editText(el, text, inputType, trusted, replaceAll, change = false) {
    const host = editingHost(el);
    if (!editable(el) || n.disabled(requireNode(el))) return false;
    const target = host || el;
    const data = inputType.startsWith('delete') ? null : text;
    if (!dispatch(target, new InputEvent('beforeinput', {bubbles:true, cancelable:true, composed:true, data, inputType}), trusted)) return true;
    const old = readEditable(el);
    if (host) {
      const selection = selectionFor(host.getRootNode());
      const range = selection.rangeCount ? selection.getRangeAt(0) : null;
      if (replaceAll) {
        host.textContent = text;
        const end = host.lastChild || host;
        selection.collapse(end, nodeLength(end));
      } else if (range && host.contains(range.startContainer) && host.contains(range.endContainer)) {
        if (inputType === 'deleteContentBackward' && range.collapsed && range.startOffset && range.startContainer instanceof Text) {
          const source = range.startContainer.data.slice(0, range.startOffset), tail = /[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(source) ? 2 : 1;
          range.setStart(range.startContainer, range.startOffset - tail);
        } else if (inputType === 'deleteContentForward' && range.collapsed && range.endContainer instanceof Text && range.endOffset < range.endContainer.length) {
          const cp = range.endContainer.data.codePointAt(range.endOffset);
          range.setEnd(range.endContainer, range.endOffset + (cp > 65535 ? 2 : 1));
        }
        range.deleteContents();
        if (text) { const inserted = host.ownerDocument.createTextNode(text); range.insertNode(inserted); selection.collapse(inserted, text.length); }
        else selection.collapse(range.startContainer, range.startOffset);
      } else if (text) host.append(text);
    } else {
      const id = requireNode(el), d = nodeInfo.get(el), canSelect = hasTextSelection(el);
      let start = replaceAll ? 0 : canSelect ? el.selectionStart : d.inputCaret ?? old.length;
      let end = replaceAll ? old.length : canSelect ? el.selectionEnd : start;
      if (inputType === 'deleteContentBackward' && start === end) start = Math.max(0, start - (/[\uD800-\uDBFF][\uDC00-\uDFFF]$/.test(old.slice(0,start)) ? 2 : 1));
      if (inputType === 'deleteContentForward' && start === end) end = Math.min(old.length, end + (old.codePointAt(end) > 65535 ? 2 : 1));
      let value = old.slice(0,start) + text + old.slice(end);
      if (el instanceof HTMLInputElement && el.type !== 'number') value = sanitizeInput(el, value);
      if (el.maxLength >= 0 && !replaceAll && value.length > el.maxLength) return true;
      // Deliberately bypass React's value tracker.
      n.setVal(id, value);
      if (trusted) n.markUserInteraction?.(id);
      if (canSelect) setSelection(el, start + text.length, start + text.length, 'none');
      else d.inputCaret = start + text.length;
      d.userEdited = true;
      d.changeOnBlur = !change;
    }
    if (readEditable(el) !== old || replaceAll) {
      dispatch(target, new InputEvent('input', {bubbles:true, composed:true, data, inputType}), trusted);
      if (change && !host) dispatch(el, new Event('change', {bubbles:true}), trusted);
    }
    return true;
  }
  function inputAndChange(el, trusted) {
    if (trusted) n.markUserInteraction?.(requireNode(el));
    dispatch(el, new Event('input', {bubbles:true, composed:true}), trusted);
    dispatch(el, new Event('change', {bubbles:true}), trusted);
  }
  function navigate(url, options = {}) {
    const {replace = false,method = 'GET',body = null,contentType = null,target = '',form = false} = options;
    n.nav(resolveURL(url), {replace,method,body,contentType,target,form});
  }
  function activationTarget(el, bubbles, composed) {
    const root = n.root(requireNode(el));
    for (let p = el; p && p !== g; p = bubbles ? eventParent(p,root,composed) : null) {
      if (!(p instanceof Element) || p.namespaceURI !== HTML) continue;
      if (/^(button|input|select|option|label|summary)$/.test(p.localName) || /^(a|area)$/.test(p.localName) && p.hasAttribute('href')) return p;
    }
    return null;
  }
  function activateClick(target, init, trusted) {
    const event = new PointerEvent('click',{bubbles:true,cancelable:true,composed:true,view:g,...init});
    return dispatchClick(target,event,trusted,true);
  }
  function dispatchClick(target,event,trusted,native = false) {
    const state = getEvent(event);
    const el = activationTarget(target,state.bubbles,state.composed);
    if (el && n.disabled(requireNode(el))) return native ? false : dispatch(target,event,false);
    const checkbox = el instanceof HTMLInputElement && el.type === 'checkbox', radio = el instanceof HTMLInputElement && el.type === 'radio';
    const old = checkbox || radio ? el.checked : false, indeterminate = checkbox && el.indeterminate;
    let previousRadio = 0;
    if (checkbox) { n.setChk(requireNode(el), !old); el.indeterminate = false; }
    if (radio && !old) {
      const id = requireNode(el), owner = n.formOwner(id);
      if (el.name) previousRadio = arrayFind(n.qsa(n.root(id), 'input[type=radio]'), r => r !== id && n.formOwner(r) === owner && n.attr(r,'name') === el.name && n.chk(r)) || 0;
      n.setChk(id, true);
    }
    const allowed = dispatch(target,event,trusted);
    if (!allowed) {
      if (checkbox) { n.setChk(requireNode(el), old); el.indeterminate = indeterminate; }
      else if (radio && !old) { n.setChk(requireNode(el), false); if (previousRadio) n.setChk(previousRadio, true); }
      return false;
    }
    if (!el) return true;
    if (checkbox || radio) { if (el.checked !== old) inputAndChange(el, trusted); return true; }
    if (el instanceof HTMLAnchorElement || el instanceof HTMLAreaElement) {
      const href = el.href;
      if (el.hasAttribute('download')) n.download(el.download, href);
      else navigate(href, {target:event.ctrlKey || event.metaKey || event.shiftKey || event.button === 1 ? '_blank' : el.target || el.ownerDocument.querySelector('base[target]')?.getAttribute('target') || ''});
    } else if (el instanceof HTMLButtonElement || el instanceof HTMLInputElement) {
      const form = el.form;
      if (form && isSubmitter(el)) submitForm(form, el, trusted, false);
      else if (form && el.type === 'reset') resetForm(form, trusted);
      else if (el.popoverTargetElement) {
        const popup = el.popoverTargetElement, on = !!nodeInfo.get(popup).popover, action = el.popoverTargetAction;
        if (popup.popover) togglePopover(popup, action === 'toggle' ? !on : action === 'show', el, trusted);
      } else if (el.commandForElement) runCommand(el, trusted);
    } else if (el instanceof HTMLLabelElement) {
      const control = el.control;
      if (control && !control.contains(target) && !nodeInfo.get(el).forwarding) {
        nodeInfo.get(el).forwarding = true;
        try {
          if (isFocusable(control)) focusNode(control,trusted);
          const {button,buttons,detail,ctrlKey,shiftKey,altKey,metaKey,clientX,clientY,screenX,screenY} = event;
          activateClick(control,{button,buttons,detail,ctrlKey,shiftKey,altKey,metaKey,clientX,clientY,screenX,screenY},trusted);
        }
        finally { nodeInfo.get(el).forwarding = false; }
      }
    } else if (el.localName === 'summary') {
      const details = el.parentElement;
      if (details instanceof HTMLDetailsElement && details.querySelector(':scope > summary') === el) {
        details.open = !details.open;
        if (details.open && details.name) for (const other of details.getRootNode().querySelectorAll('details[open]')) if (other !== details && other.name === details.name) other.open = false;
        const change = nodeInfo.get(details).toggle;
        if (change) change.trusted = trusted;
      }
    } else if (el instanceof HTMLOptionElement && !el.selected) {
      el.selected = true;
      const select = el.closest('select');
      if (select) inputAndChange(select, trusted);
    }
    return true;
  }
  function runCommand(source, trusted) {
    const el = source.commandForElement, cmd = ascii(source.command);
    if (!el || !cmd) return;
    const event = makeEvent('command', {command:cmd, source, cancelable:true});
    if (!dispatch(el, event, trusted)) return;
    if (el instanceof HTMLDialogElement) {
      if (cmd === 'show-modal') showDialog(el, true, trusted);
      else if (cmd === 'close') closeDialog(el, undefined, trusted);
      else if (cmd === 'request-close') requestClose(el, undefined, trusted);
    }
    if (el.popover && /^(show|hide|toggle)-popover$/.test(cmd)) togglePopover(el, cmd === 'toggle-popover' ? !nodeInfo.get(el).popover : cmd === 'show-popover', source, trusted);
  }
  function setPointerCapture(el, pointerId) {
    pointerId = Number(pointerId);
    if (!pressedPointers.has(pointerId)) fail('NotFoundError', 'Unknown pointer');
    if (!el.isConnected) fail('InvalidStateError', 'The element is not connected');
    captures.set(pointerId, el);
  }
  function releasePointerCapture(el, pointerId) {
    pointerId = Number(pointerId);
    if (!pressedPointers.has(pointerId)) fail('NotFoundError', 'Unknown pointer');
    if (captures.get(pointerId) === el) captures.delete(pointerId);
  }
  function modsFrom(override) {
    const mods = {...modifiers};
    if (!override) return mods;
    if (typeof override === 'string' || arrayIsArray(override)) {
      for (const key of typeof override === 'string' ? override.split(/[+ ,]+/) : override) {
        const name = ascii(String(key));
        if (name === 'control' || name === 'ctrl') mods.ctrlKey = true;
        if (name === 'meta' || name === 'cmd') mods.metaKey = true;
        if (name === 'alt' || name === 'option') mods.altKey = true;
        if (name === 'shift') mods.shiftKey = true;
      }
    } else for (const key of objectKeys(mods)) mods[key] = !!(override[key] ?? override[key.slice(0,-3)] ?? (key === 'ctrlKey' ? override.control : false));
    return mods;
  }
  let hovered = null;
  function mouseInit(el, args, count = 0) {
    const r = rectFor(el), button = typeof args.button === 'string' ? ({left:0,middle:1,right:2})[args.button] ?? 0 : Number(args.button) || 0;
    const x = r.x + r.width / 2, y = r.y + r.height / 2 - scrollY;
    return {...modsFrom(args.mods), clientX:x, clientY:y, screenX:x, screenY:y, detail:count, button, buttons:0, pointerId:1, pointerType:'mouse', isPrimary:true, view:g};
  }
  function mouseEvent(el, type, init, C = MouseEvent, bubbles = true, cancelable = true) {
    return dispatch(el, new C(type, {bubbles, cancelable, composed:bubbles, ...init}), true);
  }
  function hoverOn(el, init) {
    if (el === hovered) return;
    const old = hovered;
    hovered = el;
    const oldPath = [], newPath = [];
    for (let node = old; node instanceof Element; node = node.parentElement || node.getRootNode().host) arrayPush(oldPath, node);
    for (let node = el; node instanceof Element; node = node.parentElement || node.getRootNode().host) arrayPush(newPath, node);
    while (oldPath.length && oldPath[oldPath.length - 1] === newPath[newPath.length - 1]) { oldPath.pop(); newPath.pop(); }
    if (old) {
      const leave = {...init, relatedTarget:el, button:-1};
      mouseEvent(old, 'pointerout', leave, PointerEvent);
      mouseEvent(old, 'mouseout', leave);
      for (const node of oldPath) { mouseEvent(node, 'pointerleave', leave, PointerEvent, false, false); mouseEvent(node, 'mouseleave', leave, MouseEvent, false, false); }
    }
    const enter = {...init, relatedTarget:old, button:-1};
    mouseEvent(el, 'pointerover', enter, PointerEvent);
    mouseEvent(el, 'mouseover', enter);
    for (let i = newPath.length - 1; i >= 0; i--) {
      mouseEvent(newPath[i], 'pointerenter', enter, PointerEvent, false, false);
      mouseEvent(newPath[i], 'mouseenter', enter, MouseEvent, false, false);
    }
  }
  function actClick(el, args) {
    focusModality = 'pointer';
    const first = mouseInit(el, args, 1);
    hoverOn(el, first);
    const count = Math.min(10, Math.max(1, Number(args.count) | 0));
    for (let click = 1; click <= count; click++) {
      if (!el.isConnected) return;
      const init = {...first, detail:click};
      const down = {...init, buttons:([1,4,2,8,16])[init.button] || 1, pressure:0.5};
      pressedPointers.add(1);
      const pointer = mouseEvent(el, 'pointerdown', down, PointerEvent);
      const compatible = pointer && mouseEvent(el, 'mousedown', down);
      if (compatible && init.button === 0) {
        const focus = activationTarget(el);
        if (isFocusable(el)) focusNode(el, true);
        else if (isFocusable(focus)) focusNode(focus, true);
        else if (focus instanceof HTMLLabelElement && isFocusable(focus.control)) focusNode(focus.control, true);
      }
      const capture = captures.get(1);
      if (capture) mouseEvent(capture, 'gotpointercapture', init, PointerEvent, true, false);
      mouseEvent(capture || el, 'pointerup', init, PointerEvent);
      if (pointer) mouseEvent(capture || el, 'mouseup', init);
      captures.delete(1); pressedPointers.delete(1);
      if (capture) mouseEvent(capture, 'lostpointercapture', init, PointerEvent, true, false);
      if (init.button === 0) {
        activateClick(capture || el, init, true);
        if (click === 2) mouseEvent(el, 'dblclick', init);
      } else {
        if (init.button === 2) mouseEvent(el, 'contextmenu', init, PointerEvent);
        if (mouseEvent(el, 'auxclick', init, PointerEvent) && init.button === 1 && activationTarget(el) instanceof HTMLAnchorElement) {
          navigate(activationTarget(el).href, {target:'_blank'});
        }
      }
    }
  }
  const keyCodes = {Enter:13, Tab:9, Escape:27, Backspace:8, Delete:46, ' ':32, ArrowLeft:37, ArrowUp:38, ArrowRight:39, ArrowDown:40,
    Home:36, End:35, PageUp:33, PageDown:34, Control:17, Shift:16, Alt:18, Meta:91};
  function keyInit(key, mods, phase) {
    const code = /^[A-Za-z]$/.test(key) ? 'Key' + key.toUpperCase() : /^[0-9]$/.test(key) ? 'Digit' + key : key === ' ' ? 'Space' : key;
    const number = keyCodes[key] ?? (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0);
    const char = phase === 'keypress' ? key === 'Enter' ? 13 : key.codePointAt(0) || 0 : 0;
    return {...mods, key, code, keyCode:phase === 'keypress' ? char : number, charCode:char, which:char || number, bubbles:true, cancelable:true, composed:true, view:g};
  }
  function fireKey(target, phase, key, mods) { return dispatch(target, new KeyboardEvent(phase, keyInit(key, mods, phase)), true); }
  function implicitSubmit(el) {
    const form = el.form;
    if (!form) return;
    const controls = arrayFilter(arrayMap(n.qsa(n.root(requireNode(form)), 'button,input'), wrap), c => c.form === form);
    const button = arrayFind(controls, isSubmitter);
    if (button) { if (!n.disabled(requireNode(button))) activateClick(button, {detail:0,button:0}, true); return; }
    if (arrayFilter(controls, c => c instanceof HTMLInputElement && fillTypes.has(c.type)).length <= 1) submitForm(form, null, true, false);
  }
  function keyDefault(el, key, mods) {
    if (key === 'Tab') { focusNext(el === g ? deepActive(document) : el, mods.shiftKey, true); return; }
    if (key === 'Escape') {
      const modal = wrap(H.modalDialog());
      if (modal) requestClose(modal, undefined, true);
      else {
        let top = null;
        for (const pop of popovers) if (pop.isConnected && pop.popover === 'auto') top = pop;
        if (top) togglePopover(top, false, null, true);
      }
      return;
    }
    if (!(el instanceof Element)) return;
    if ((mods.ctrlKey || mods.metaKey) && ascii(key) === 'a') {
      if (hasTextSelection(el)) el.select();
      else { const host = editingHost(el); if (host) selectionFor(host.getRootNode()).selectAllChildren(host); }
      return;
    }
    if (mods.ctrlKey || mods.metaKey || mods.altKey) return;
    if (key === 'Enter') {
      if (el instanceof HTMLButtonElement || el instanceof HTMLAnchorElement || el instanceof HTMLInputElement && /^(submit|reset|button|image)$/.test(el.type)) activateClick(el, {detail:0,button:0}, true);
      else if (el instanceof HTMLTextAreaElement || editingHost(el)) editText(el, '\n', 'insertLineBreak', true, false);
      else if (el instanceof HTMLInputElement) implicitSubmit(el);
      return;
    }
    if (el instanceof HTMLSelectElement && /^(ArrowDown|ArrowUp|Home|End)$/.test(key)) {
      const options = optionsOf(el);
      let i = key === 'Home' ? 0 : key === 'End' ? options.length - 1 : el.selectedIndex + (key === 'ArrowDown' ? 1 : -1);
      const dir = key === 'ArrowDown' || key === 'Home' ? 1 : -1;
      const initial = el.selectedIndex;
      while (options[i] && n.disabled(options[i])) i += dir;
      if (options[i] && initial !== i) { el.selectedIndex = i; inputAndChange(el, true); }
      return;
    }
    if (el instanceof HTMLInputElement && /^(number|range)$/.test(el.type) && /^(ArrowUp|ArrowDown)$/.test(key)) {
      const old = el.value;
      try { stepInput(el, key === 'ArrowUp' ? 1 : -1); } catch (_) { return; }
      if (el.value !== old) inputAndChange(el, true);
      return;
    }
    if (hasTextSelection(el) && /^(ArrowLeft|ArrowRight|Home|End)$/.test(key)) {
      const start = el.selectionStart, end = el.selectionEnd, direction = el.selectionDirection;
      const left = key === 'ArrowLeft' || key === 'Home', focus = direction === 'backward' ? start : end, anchor = direction === 'backward' ? end : start;
      const pos = key === 'Home' ? 0 : key === 'End' ? el.value.length : left ? Math.max(0, (mods.shiftKey ? focus : start) - (start === end || mods.shiftKey ? 1 : 0))
        : Math.min(el.value.length, (mods.shiftKey ? focus : end) + (start === end || mods.shiftKey ? 1 : 0));
      if (!mods.shiftKey) setSelection(el, pos, pos, 'none');
      else setSelection(el, Math.min(pos, anchor), Math.max(pos, anchor), pos < anchor ? 'backward' : 'forward');
      return;
    }
    if (key === 'Backspace' || key === 'Delete') editText(el, '', key === 'Backspace' ? 'deleteContentBackward' : 'deleteContentForward', true, false);
    else if ([...key].length === 1 && !(key === ' ' && !editable(el))) editText(el, key, 'insertText', true, false);
  }
  function press(el, key, mods) {
    const active = el || deepActive(document) || document.body || g;
    const allowed = fireKey(active, 'keydown', key, mods);
    let run = allowed;
    if (run && !mods.ctrlKey && !mods.metaKey && !mods.altKey && (key === 'Enter' || [...key].length === 1)) run = fireKey(active, 'keypress', key, mods);
    if (run) keyDefault(active, key, mods);
    const up = deepActive(document) || active;
    const released = fireKey(up, 'keyup', key, mods);
    if (run && released && key === ' ' && !editable(active) && (active instanceof HTMLButtonElement ||
      active instanceof HTMLInputElement && /^(button|reset|submit|checkbox|radio)$/.test(active.type) || active instanceof Element && active.localName === 'summary')) {
      activateClick(active, {detail:0,button:0}, true);
    }
  }
  function parseKey(spec, override) {
    const pieces = String(spec).split(/(?<!\+)\+(?!$)/), raw = pieces.pop() || '+';
    const key = ({space:' ', spacebar:' ', esc:'Escape', enter:'Enter', return:'Enter', tab:'Tab', escape:'Escape', backspace:'Backspace',
      delete:'Delete', del:'Delete', left:'ArrowLeft', right:'ArrowRight', up:'ArrowUp', down:'ArrowDown', arrowleft:'ArrowLeft', arrowright:'ArrowRight',
      arrowup:'ArrowUp', arrowdown:'ArrowDown', home:'Home', end:'End', pageup:'PageUp', pagedown:'PageDown'})[ascii(raw)] ?? raw;
    return [key, {...modsFrom(override), ...objectFromEntries(arrayFilter(objectEntries(modsFrom(pieces)), ([,v]) => v))}];
  }
  const ok = () => ({ok:true});
  const why = text => ({ok:false, why:text});
  H.act = (kind, id, args = {}) => {
    args ??= {};
    const el = wrap(id);
    if (kind === 'press') {
      if (el && !(el instanceof Element)) return why('The target is not an element');
      focusModality = 'keyboard';
      if (el && isFocusable(el) && deepActive(el.ownerDocument) !== el) focusNode(el, true);
      const [key, mods] = parseKey(args.key ?? '', args.mods);
      if (!key || !String(args.key ?? '')) return why('A key is required');
      press(el, key, mods);
      return ok();
    }
    if (kind === 'scroll') {
      const left = args.x ?? args.left, top = args.y ?? args.top;
      if (args.targeted === false) {
        windowScroll(scrollX, scrollY + viewportRect[3], true);
      } else if (el instanceof Element && left == null && top == null && args.deltaY == null) {
        const rect = rectFor(el);
        const y = Math.max(0, rect.y);
        if (y === scrollY) scrolled(true);
        else windowScroll(scrollX, y, true);
      } else if (el instanceof Element) scrollElement(el, left ?? el.scrollLeft + (Number(args.deltaX) || 0), top ?? el.scrollTop + (Number(args.deltaY) || 0), true);
      else windowScroll(left ?? scrollX + (Number(args.deltaX) || 0), top ?? scrollY + (Number(args.deltaY) || 0), true);
      return ok();
    }
    if (kind === 'blur') { focusNode(null, true); return ok(); }
    if (!(el instanceof Element)) return why('The target is not an element');
    if (!el.isConnected) return why('The target is detached');
    if (n.disabled(id)) return why('The target is disabled');
    if (n.hidden(id)) return why('The target is hidden');
    switch (kind) {
      case 'click': actClick(el, args); return ok();
      case 'hover': {
        const init = mouseInit(el,args);
        hoverOn(el, init); mouseEvent(el, 'pointermove', {...init,button:-1}, PointerEvent); mouseEvent(el, 'mousemove', init);
        return ok();
      }
      case 'focus': focusNode(el, true); return ok();
      case 'fill': {
        if (!editable(el)) return why('The target is not editable');
        focusModality = 'keyboard';
        focusNode(el, true);
        if (hasTextSelection(el)) setSelection(el, 0, el.value.length, 'none');
        editText(el, String(args.text ?? ''), 'insertReplacementText', true, true, true);
        return ok();
      }
      case 'type': {
        if (!editable(el)) return why('The target is not editable');
        focusModality = 'keyboard';
        focusNode(el, true);
        for (const key of String(args.text ?? '')) press(el, key === '\n' ? 'Enter' : key, modifiers);
        return ok();
      }
      case 'check':
        if (!(el instanceof HTMLInputElement) || !/^(checkbox|radio)$/.test(el.type)) return why('The target is not a checkbox or radio button');
        if (el.checked !== !!args.on) {
          if (el.type === 'radio' && !args.on) return why('A radio button cannot be cleared by clicking it');
          actClick(el, {});
        }
        return el.checked === !!args.on ? ok() : {...why('The click did not change the checked state'), acted:true};
      case 'select': {
        if (!(el instanceof HTMLSelectElement)) return why('The target is not a select element');
        const values = arrayIsArray(args.values) ? arrayMap(args.values, String) : [];
        if (!el.multiple && values.length > 1) return why('The select does not allow multiple values');
        const options = optionsOf(el), wanted = new SafeSet();
        for (const value of values) {
          const acceptable = option => !n.disabled(option) && n.attr(n.par(option),'disabled') == null;
          const option = arrayFind(options, option => acceptable(option) && n.val(option) === value) ??
            arrayFind(options, option => acceptable(option) && wrap(option).text === value);
          if (option === undefined) return why('No enabled option matches ' + value);
          wanted.add(option);
        }
        focusNode(el, true);
        let changed = false;
        for (const option of options) if (!wanted.has(option) && n.optSel(option)) { n.setOptSel(option, false); changed = true; }
        for (const option of wanted) if (!n.optSel(option)) { n.setOptSel(option, true); changed = true; }
        if (changed) inputAndChange(el, true);
        return ok();
      }
      case 'submit': {
        const form = el instanceof HTMLFormElement ? el : formOf(el) || el.closest('form');
        if (!form) return why('No form contains the target');
        submitForm(form, isSubmitter(el) ? el : null, true, false);
        return ok();
      }
      case 'files':
        if (!(el instanceof HTMLInputElement) || el.type !== 'file') return why('The target is not a file input');
        nodeInfo.get(el).files = nodeInfo.get(el).assignedFiles = undefined;
        inputAndChange(el, true); return ok();
      default: return why('Unknown action: ' + kind);
    }
  };
  const document = wrap(docId);
  let scrollX = 0, scrollY = 0, windowName = '', closed = false;
  const windowProxies = new SafeMap();
  function targetOrigin(value) {
    if (value === undefined || value === '/') return '/';
    value = String(value);
    if (value === '*') return value;
    const url = n.url(value, '');
    if (!url) fail('SyntaxError', 'Invalid postMessage target origin');
    return url[10];
  }
  function postTo(frame, message, origin, transfer) {
    if (origin === null || typeof origin === 'object') {
      transfer = origin?.transfer;
      origin = origin?.targetOrigin;
    }
    origin = targetOrigin(origin);
    if (transfer === undefined) { n.post(frame,message,origin,[]); return; }
    const list = [...transfer];
    if (!list.length) { n.post(frame,message,origin,list); return; }
    const prepared = S.preparePost(message,list);
    const accepted = n.post(frame,prepared.data,origin,prepared.ids);
    prepared.commit(accepted);
  }
  function windowProxy(frame) {
    const cached = windowProxies.get(frame);
    if (cached) return cached;
    const target = 'frame:' + frame, forbidden = () => fail('SecurityError','Blocked access to a cross-origin window');
    const sameGlobal = info => info?.same ? info.global : null;
    const location = objectCreate(null);
    objectDefineProperty(location,'href',{__proto__:null,get:forbidden,set:url => navigate(String(url),{target})});
    expose(location,{replace(url) { navigate(String(url),{target,replace:true}); }});
    const remoteLocation = new NativeProxy(location,{
      __proto__:null,
      get(object,key,receiver) { if (key === 'then') return undefined; if (!own(object,key)) forbidden(); return reflectGet(object,key,receiver); },
      set(object,key,value,receiver) { if (key !== 'href') forbidden(); return reflectSet(object,key,value,receiver); }
    });
    const remote = objectCreate(null);
    const events = objectCreate(null);
    const proxy = new NativeProxy(remote,{
      __proto__:null,
      get(object,key,receiver) {
        if (key === Symbol.toStringTag) return 'Window';
        if (key !== 'location' && own(object,key)) return reflectGet(object,key,receiver);
        const global = sameGlobal(n.win(target));
        if (global) {
          if (key === 'addEventListener' || key === 'removeEventListener' || key === 'dispatchEvent') {
            return events[key] ??= (...args) => {
              const destination = sameGlobal(n.win(target));
              if (!destination) forbidden();
              return reflectApply(destination[key],destination,args);
            };
          }
          return reflectGet(global,key,global);
        }
        if (key === 'then') return undefined;
        if (!own(object,key)) forbidden();
        return reflectGet(object,key,receiver);
      },
      set(object,key,value,receiver) {
        if (key === 'location') return reflectSet(object,key,value,receiver);
        const global = sameGlobal(n.win(target));
        if (!global) forbidden();
        return !own(object,key) && reflectSet(global,key,value,global);
      },
      has(object,key) {
        if (own(object,key)) return true;
        const global = sameGlobal(n.win(target));
        return !!global && reflectHas(global,key);
      },
      ownKeys(object) {
        const keys = reflectOwnKeys(object), global = sameGlobal(n.win(target));
        if (global) {
          const visible = reflectOwnKeys(global);
          for (let i = 0; i < visible.length; i++) if (!own(object,visible[i])) arrayPush(keys,visible[i]);
        }
        return keys;
      },
      getOwnPropertyDescriptor(object,key) {
        const descriptor = objectGetOwnPropertyDescriptor(object,key);
        if (descriptor) return descriptor;
        const global = sameGlobal(n.win(target));
        if (!global) forbidden();
        const visible = objectGetOwnPropertyDescriptor(global,key);
        return visible && {...visible,configurable:true};
      },
      defineProperty(object,key,descriptor) {
        const global = sameGlobal(n.win(target));
        if (!global) forbidden();
        if (own(object,key) || descriptor.configurable !== true) return false;
        objectDefineProperty(global,key,descriptor);
        return true;
      },
      deleteProperty(object,key) {
        const global = sameGlobal(n.win(target));
        if (!global) forbidden();
        return !own(object,key) && reflectDeleteProperty(global,key);
      },
      getPrototypeOf() {
        const global = sameGlobal(n.win(target));
        return global ? objectGetPrototypeOf(global) : null;
      },
      preventExtensions() { return false; },
      setPrototypeOf:forbidden
    });
    objectDefineProperties(remote,{
      __proto__:null,
      postMessage:{__proto__:null,value:(message,origin,transfer) => postTo(frame,message,origin,transfer),enumerable:true},
      location:{__proto__:null,get:() => remoteLocation,set:url => navigate(String(url),{target}),enumerable:true},
      window:{__proto__:null,get:() => proxy},
      self:{__proto__:null,get:() => proxy},
      frames:{__proto__:null,get:() => proxy,enumerable:true},
      parent:{__proto__:null,get:() => {
        const info = n.win(target);
        return info ? getWindow('frame:' + info.parent) : null;
      }},
      top:{__proto__:null,get:() => getWindow('top')},
      closed:{__proto__:null,get:() => !n.win(target),enumerable:true}
    });
    windowProxies.set(frame,proxy);
    return proxy;
  }
  function getWindow(which,fallback = null) {
    const result = n.win(which);
    if (!result) return fallback;
    return result.global === g ? g : windowProxy(result.frame);
  }
  function windowScroll(x, y, trusted = false) {
    x = Math.max(0, Number(x) || 0); y = Math.max(0, Number(y) || 0);
    if (x === scrollX && y === scrollY) return;
    scrollX = x; scrollY = y;
    scrolled(trusted);
  }
  function scrolled(trusted) {
    updateIntersections();
    dispatch(document, new Event('scroll', {bubbles:true}), trusted);
  }
  function frameElements() { return n.qsa(docId, 'iframe,frame'); }
  class Window extends EventTarget { constructor() { throw new TypeError('Illegal constructor'); } }
  tag(Window.prototype, 'Window');
  const windowProperties = new NativeProxy(objectCreate(EventTarget.prototype), {
    get(target, key, receiver) {
      const i = indexOfKey(key);
      if (i >= 0) {
        const frame = frameElements()[i];
        if (frame) return getWindow(frame) ?? undefined;
      }
      return reflectGet(target, key, receiver);
    },
    has(target, key) {
      const i = indexOfKey(key);
      return i >= 0 && i < frameElements().length || reflectHas(target,key);
    }
  });
  objectSetPrototypeOf(Window.prototype, windowProperties);
  objectSetPrototypeOf(g, Window.prototype);
  const screen = objectFreeze({width:1280, height:800, availWidth:1280, availHeight:800, availLeft:0, availTop:0,
    colorDepth:24, pixelDepth:24, orientation:objectFreeze({angle:0, type:'landscape-primary'})});
  function requestAnimationFrame(callback) {
    if (typeof callback !== 'function') throw new TypeError('Expected a callback');
    return registerTimer(16,() => callback(n.now()),2,callback);
  }
  function requestIdleCallback(callback, options) {
    if (typeof callback !== 'function') throw new TypeError('Expected a callback');
    const timeout = options?.timeout, scheduled = n.now();
    return registerTimer(1, () => {
      const start = n.now(), didTimeout = timeout !== undefined && start - scheduled >= Number(timeout);
      callback({didTimeout, timeRemaining:() => didTimeout ? 0 : Math.max(0, 50 - (n.now() - start))});
    },4,callback);
  }
  for (const [key, fn] of objectEntries({
    addEventListener(type, cb, options) { return functionCall(EventTarget.prototype.addEventListener, this == null ? g : this, type, cb, options); },
    removeEventListener(type, cb, options) { return functionCall(EventTarget.prototype.removeEventListener, this == null ? g : this, type, cb, options); },
    dispatchEvent(event) { return dispatch(this == null ? g : this, event, false); },
    alert(message) { n.dialog('alert', message === undefined ? '' : String(message), ''); },
    confirm(message) { return !!n.dialog('confirm', message === undefined ? '' : String(message), ''); },
    prompt(message, initial = '') {
      const result = n.dialog('prompt', message === undefined ? '' : String(message), String(initial));
      return result == null ? null : String(result);
    },
    queueMicrotask,
    setTimeout(fn, delay = 0, ...args) { return browserTimer(false, fn, delay, args); },
    setInterval(fn, delay = 0, ...args) { return browserTimer(true, fn, delay, args); },
    clearTimeout(id) { cancel(id,0); },
    clearInterval(id) { cancel(id,0); },
    requestAnimationFrame, cancelAnimationFrame(id) { cancel(id,2); },
    requestIdleCallback, cancelIdleCallback(id) { cancel(id,4); },
    getComputedStyle, matchMedia,
    getSelection() { return selectionFor(document); },
    postMessage(message, origin, transfer) { const win = n.win('self'); postTo(win?.frame ?? 0, message, origin, transfer); },
    open(url = '', target = '_blank', features = '') {
      url = String(url || 'about:blank'); target = String(target || '_blank');
      const flags = ascii(String(features)).split(/[,\s]+/), name = ascii(target);
      if (flags.includes('noopener') || flags.includes('noreferrer')) {
        if (!/^_(self|top|parent)$/.test(name)) target = '_blank';
      }
      navigate(url, {target});
      return name === '_self' ? g : name === '_parent' ? getWindow('parent',g) : name === '_top' ? getWindow('top',g) : null;
    },
    close() { closed = true; },
    focus() {},
    blur() { focusNode(null, false); },
    scrollTo(x, y) { const [left, top] = scrollArgs(x, y, scrollX, scrollY); windowScroll(left, top); },
    scroll(x, y) { g.scrollTo(x, y); },
    scrollBy(x, y) { const [left, top] = scrollArgs(x, y); windowScroll(scrollX + left, scrollY + top); },
    reportError
  })) expose(g, {[key]:fn});
  expose(g, {
    ...eventClasses, Window, EventTarget, Node, Attr, CharacterData, Text, Comment, CDATASection, ProcessingInstruction, DocumentType,
    Document, HTMLDocument, XMLDocument, DocumentFragment, ShadowRoot, Element, HTMLElement, ...htmlInterfaces, SVGElement, SVGAnimatedString,
    NodeList, HTMLCollection, RadioNodeList, HTMLOptionsCollection, HTMLFormControlsCollection, NamedNodeMap, DOMTokenList, DOMStringMap,
    MediaQueryList,
    DOMImplementation, AbstractRange, Range, StaticRange, Selection, DOMRect, DOMRectReadOnly,
    DOMException, MutationRecord, MutationObserver, IntersectionObserver, IntersectionObserverEntry, ResizeObserver, ResizeObserverEntry,
    CustomElementRegistry, ElementInternals, FileList, ValidityState, Image, Option, Audio,
    screen, innerWidth:1280, innerHeight:800, outerWidth:1280, outerHeight:800, devicePixelRatio:1, screenX:0, screenY:0,
    screenLeft:0, screenTop:0, document, customElements:new CustomElementRegistry(token)
  });
  for (const C of svgClasses.values()) expose(g, {[C.name]:C});
  for (let i = 0; i < cssInterfaces.length; i++) {
    const name = cssInterfaces[i];
    accessor(g,name,() => { const value = styleAPI()[name]; expose(g,{[name]:value}); return value; },
      value => expose(g,{[name]:value}));
  }
  for (const C of [NodeList,HTMLCollection,RadioNodeList,HTMLOptionsCollection,HTMLFormControlsCollection,NamedNodeMap,DOMTokenList,DOMStringMap,
    Node,Attr,CharacterData,Text,Comment,CDATASection,ProcessingInstruction,DocumentType,Element,HTMLElement,SVGElement,SVGAnimatedString,
    Document,HTMLDocument,XMLDocument,DocumentFragment,ShadowRoot,DOMImplementation,DOMRect,DOMRectReadOnly,
    AbstractRange,Range,StaticRange,Selection,MutationObserver,MutationRecord,MediaQueryList,
    IntersectionObserver,IntersectionObserverEntry,ResizeObserver,ResizeObserverEntry,
    CustomElementRegistry,ElementInternals,FileList,ValidityState]) tag(C.prototype, C.name);
  for (const [key, fn] of objectEntries({
    window:() => g, self:() => g, frames:() => g, parent:() => getWindow('parent',g), top:() => getWindow('top',g),
    opener:() => getWindow('opener'), event:() => currentEvent, closed:() => closed,
    scrollX:() => scrollX, pageXOffset:() => scrollX, scrollY:() => scrollY, pageYOffset:() => scrollY,
    length:() => frameElements().length
  })) accessor(g, key, fn);
  accessor(g, 'name', () => windowName, value => { windowName = String(value); });
  defHandler(g, globalHandlers + ' ' + [...altBodyEvents].join(' '));
  for (const type of altBodyEvents) accessor(htmlInterfaces.HTMLBodyElement.prototype, 'on' + type, function () {
    const target = handlerTarget(this, type), rec = arrayFindOptional(listeners(target, type, false), r => r.handler);
    return rec ? handlerCallback(target, type, rec) ?? null : null;
  }, function (cb) { setHandler(handlerTarget(this, type), type, cb); });
  H.fire = (id, type, init = {}) => {
    const target = id ? wrap(id) : g;
    if (!target) return false;
    if (target instanceof HTMLImageElement && (type === 'load' || type === 'error')) {
      const d = nodeInfo.get(target);
      if (d.imageComplete) return true;
      d.imageComplete = true;
      if (d.imageTimer !== undefined) { cancel(d.imageTimer); d.imageTimer = undefined; }
    }
    return dispatch(target, makeEvent(type, init, init?.ctor));
  };
  H.ready = state => {
    if (readyState === state) return;
    readyState = state;
    dispatch(document, new Event('readystatechange'));
  };
  H.current = id => {
    currentScript = id || 0;
    if (id) {
      startedScripts.add(id);
      const d = nodeInfo.get(wrap(id));
      if (!d.scriptActivated && !d.scriptCreated) d.parserScript = true;
    }
  };
  H.error = (message,url,line,opaque) => reportError(message,url,line,opaque);
  H.message = (data, origin, frame, ids) => {
    const decoded = n.messageValue ? n.messageValue(data) : data;
    const received = S.receivePost?.(decoded,ids,frame);
    return fireWin('message',{data:received ? received.data : decoded,origin,
      source:getWindow('frame:' + frame),ports:received?.ports ?? []},MessageEvent);
  };
  H.popstate = state => fireWin('popstate', {state:typeof state === 'string' ? JSON.parse(state) : state ?? null}, eventClasses.PopStateEvent);
  H.hashchange = (oldURL, newURL) => fireWin('hashchange', {oldURL,newURL}, eventClasses.HashChangeEvent);
  H.scrolled = () => scrolled(false);
  H.beforeunload = () => !fireWin('beforeunload', {cancelable:true});
  H.unload = (skipBeforeUnload = false) => {
    if (!skipBeforeUnload) H.beforeunload();
    fireWin('pagehide', {persisted:false});
    fireWin('unload');
  };
  H.markClickables = () => {
    for (const slot of wrappers.values()) {
      const el = slot.strong ?? (slot.ref ? weakDeref(slot.ref) : undefined);
      if (!(el instanceof Element) || nodeInfo.get(el).marked || !el.isConnected) continue;
      for (const key of reflectOwnKeys(el)) {
        const react = typeof key === 'string' && key.startsWith('__reactProps$');
        const vue = key === '_vei' || typeof key === 'symbol' && key.description === '_vei';
        if (!react && !vue) continue;
        const props = objectGetOwnPropertyDescriptor(el, key)?.value;
        if (props && (typeof props.onClick === 'function' || vue && (props.onClickOnce || props.onClickCapture))) {
          markNode(el); break;
        }
      }
    }
  };
  const evaluations = new SafeMap();
  const indirectEval = eval;
  let evalToken = 0;
  function evalText(value) {
    if (typeof value === 'string') return value;
    const json = JSON.stringify(value);
    return json === undefined ? String(value) : json;
  }
  function evalResult(value, success) {
    try { return success ? {ok:true,text:evalText(value)} : {ok:false,text:String(value?.message ?? value)}; }
    catch (e) { return {ok:false,text:String(e)}; }
  }
  H.evalStart = source => {
    const id = ++evalToken;
    try {
      const value = indirectEval(String(source));
      if (value && typeof value.then === 'function') {
        evaluations.set(id, null);
        promiseThen(promiseResolve(value), v => evaluations.set(id, evalResult(v,true)), e => evaluations.set(id, evalResult(e,false)));
      } else evaluations.set(id, evalResult(value,true));
    } catch (error) { evaluations.set(id, evalResult(error,false)); }
    return id;
  };
  H.evalPoll = id => {
    const result = evaluations.get(id) ?? null;
    if (result !== null) evaluations.delete(id);
    return result;
  };
  objectAssign(S, {
    wrap, unwrap, EventTarget, Event, makeEvent, dispatch, fireWin, reportError, DOMException, defHandler, lazy, loadLazy,
    timers, after, cancel, macro, formEntries,
    domUtilities:{makeDocument, requireNode, nextTree, splitCSS, sheetRules, markInertScripts(id) {
      markInertScripts(id);
    }}
  });
  lazy(['DOMParser','XMLSerializer','TreeWalker','NodeIterator','NodeFilter','FontFace','FontFaceSet','FontFaceSetLoadEvent',
    'TrackEvent','AudioTrackList','VideoTrackList','TextTrackList','TextTrack','TextTrackCueList','TextTrackCue','VTTCue','VTTRegion','TimeRanges',
    'AnimationTimeline','DocumentTimeline','AnimationEffect','Animation','AnimationPlaybackEvent','KeyframeEffect'], 'misc');
  lazy(['XPathEvaluator','XPathExpression','XPathResult','XPathNamespace'], 'xpath');
})
