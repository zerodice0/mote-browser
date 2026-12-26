(function (n, g, S) {
  'use strict';
  const {
    SafeWeakMap, arrayFilter, arrayMap, arrayPush, arraySort, objectAssign, objectCreate, objectDefineProperty,
    objectFreeze, objectFromEntries, objectHasOwn, addEvent
  } = S.primordials;
  const token = {}, records = new SafeWeakMap(), entries = [];
  const timeOrigin = n.timeOrigin(), own = (obj, key) => objectHasOwn(obj, key);
  const fail = (name, message = '') => new S.DOMException(message, name);
  const navigationFields = ['unloadEventStart', 'unloadEventEnd', 'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart', 'responseEnd', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
  const points = objectAssign(objectCreate(null), { navigationStart: 0, fetchStart: 0 });
  const legacyFields = ['navigationStart', 'domLoading', ...navigationFields];
  function guard(key) { if (key !== token) throw new TypeError('Illegal constructor'); }
  class PerformanceEntry {
    constructor(key, data) { guard(key); records.set(this, data); }
    get name() { return records.get(this).name; }
    get entryType() { return records.get(this).entryType; }
    get startTime() { return records.get(this).startTime; }
    get duration() { return records.get(this).duration; }
    toJSON() { return { name: this.name, entryType: this.entryType, startTime: this.startTime, duration: this.duration }; }
  }
  class PerformanceMark extends PerformanceEntry {
    constructor(name, options = {}) {
      if (arguments.length === 0) throw new TypeError('A mark name is required');
      name = String(name);
      if (!S.worker && legacyFields.includes(name)) throw fail('SyntaxError', 'Reserved performance mark: ' + name);
      const startTime = options.startTime === undefined ? n.now() : timestamp(Number(options.startTime));
      super(token, { name, startTime, entryType: 'mark', duration: 0, detail: g.structuredClone(options.detail ?? null) });
    }
    get detail() { return records.get(this).detail; }
    toJSON() { return { ...super.toJSON(), detail: this.detail }; }
  }
  class PerformanceMeasure extends PerformanceEntry {
    get detail() { return records.get(this).detail; }
    toJSON() { return { ...super.toJSON(), detail: this.detail }; }
  }
  class PerformanceResourceTiming extends PerformanceEntry {
    get initiatorType() { return ''; }
    get deliveryType() { return ''; }
    get nextHopProtocol() { return ''; }
    get transferSize() { return 0; }
    get encodedBodySize() { return 0; }
    get decodedBodySize() { return 0; }
    get serverTiming() { return []; }
  }
  class PerformanceNavigationTiming extends PerformanceResourceTiming {
    get initiatorType() { return 'navigation'; }
    get duration() { return this.loadEventEnd; }
    get type() { return 'navigate'; }
    get redirectCount() { return 0; }
    get activationStart() { return 0; }
    toJSON() {
      const result = { ...super.toJSON(), type: this.type, redirectCount: this.redirectCount, initiatorType: this.initiatorType };
      for (const key of navigationFields) result[key] = this[key];
      return result;
    }
  }
  class PerformanceTiming {
    constructor(key) { guard(key); }
    toJSON() { return objectFromEntries(arrayMap(legacyFields, key => [key, this[key]])); }
  }
  for (const key of legacyFields) objectDefineProperty(PerformanceTiming.prototype, key, { __proto__: null,
    get() { return own(points, key) ? Math.trunc(timeOrigin + points[key]) : 0; }, configurable: true, enumerable: true
  });
  for (const key of navigationFields) objectDefineProperty(PerformanceNavigationTiming.prototype, key, { __proto__: null,
    get() { return points[key] ?? 0; }, configurable: true, enumerable: true
  });
  const timing = S.worker ? undefined : new PerformanceTiming(token);
  if (timing) {
    arrayPush(entries, new PerformanceNavigationTiming(token, { name: n.loc(), entryType: 'navigation', startTime: 0 }));
    if (g.document.readyState === 'loading') {
      addEvent(g.document, 'readystatechange', () => {
        if (g.document.readyState === 'interactive') points.domInteractive = n.now();
        else if (g.document.readyState === 'complete') points.domComplete = n.now();
      });
      addEvent(g.document, 'DOMContentLoaded', () => {
        points.domContentLoadedEventStart = n.now();
        S.web.queueMicrotask(() => { points.domContentLoadedEventEnd = n.now(); });
      }, { once: true });
    }
    if (g.document.readyState !== 'complete') addEvent(g, 'load', () => {
      points.loadEventStart = n.now();
      S.web.queueMicrotask(() => { points.loadEventEnd = n.now(); });
    }, { once: true });
  }
  function timestamp(value) {
    if (value < 0 || !Number.isFinite(value)) throw new TypeError('Invalid timestamp');
    return value;
  }
  function markTime(mark) {
    if (typeof mark === 'number') return timestamp(mark);
    mark = String(mark);
    if (timing && legacyFields.includes(mark)) {
      if (own(points, mark)) return points[mark];
      throw fail('InvalidAccessError', 'Performance timing is not available: ' + mark);
    }
    for (let i = entries.length - 1; i >= 0; i--) if (entries[i].entryType === 'mark' && entries[i].name === mark) return entries[i].startTime;
    throw fail('SyntaxError', 'Unknown performance mark: ' + mark);
  }
  function clearEntries(type, name) {
    if (name !== undefined) name = String(name);
    let write = 0;
    for (const entry of entries) if (entry.entryType !== type || name !== undefined && name !== entry.name) entries[write++] = entry;
    entries.length = write;
  }
  class Performance extends S.EventTarget {
    constructor(key) { super(); guard(key); }
    get timeOrigin() { return timeOrigin; }
    now() { return n.now(); }
    mark(name, options) {
      if (arguments.length === 0) throw new TypeError('A mark name is required');
      const mark = new PerformanceMark(name, options);
      arrayPush(entries, mark);
      return mark;
    }
    measure(name, options, endMark) {
      if (arguments.length === 0) throw new TypeError('A measure name is required');
      let start = 0, end = n.now(), detail = null;
      if (options != null && typeof options === 'object') {
        const { start: startMark, end: endOption, duration, detail: data } = options;
        const hasStart = startMark !== undefined, hasEnd = endOption !== undefined, hasDuration = duration !== undefined;
        const hasOptions = hasStart || hasEnd || hasDuration || data !== undefined;
        if (hasOptions && (endMark !== undefined || !hasStart && !hasEnd || hasStart && hasEnd && hasDuration)) throw new TypeError('Invalid measure options');
        if (hasStart) start = markTime(startMark);
        if (hasEnd) end = markTime(endOption);
        if (endMark !== undefined) end = markTime(String(endMark));
        if (hasDuration) {
          const delta = timestamp(Number(duration));
          if (hasStart) end = start + delta; else start = end - delta;
        }
        detail = g.structuredClone(data ?? null);
      } else {
        if (options !== undefined) start = markTime(String(options));
        if (endMark !== undefined) end = markTime(String(endMark));
      }
      const measure = new PerformanceMeasure(token, { name: String(name), entryType: 'measure', startTime: start, duration: end - start, detail });
      arrayPush(entries, measure);
      return measure;
    }
    getEntries() { return arraySort(entries.slice(), (a, b) => a.startTime - b.startTime); }
    getEntriesByName(name, type) {
      name = String(name);
      if (type !== undefined) type = String(type);
      return arraySort(arrayFilter(entries, e => e.name === name && (type === undefined || e.entryType === type)), (a, b) => a.startTime - b.startTime);
    }
    getEntriesByType(type) { type = String(type); return arraySort(arrayFilter(entries, e => e.entryType === type), (a, b) => a.startTime - b.startTime); }
    clearMarks(name) { clearEntries('mark', name); }
    clearMeasures(name) { clearEntries('measure', name); }
    clearResourceTimings() { clearEntries('resource'); }
    setResourceTimingBufferSize() {}
    toJSON() { return timing ? { timeOrigin, timing } : { timeOrigin }; }
  }
  if (timing) objectDefineProperty(Performance.prototype, 'timing', { __proto__: null, get() { return timing; }, enumerable: true, configurable: true });
  const observedTypes = objectFreeze([]);
  class PerformanceObserver {
    constructor(callback) { if (typeof callback !== 'function') throw new TypeError('Expected a callback'); }
    static get supportedEntryTypes() { return observedTypes; }
    observe(options) { if (options == null || options.type === undefined && options.entryTypes === undefined || options.type !== undefined && options.entryTypes !== undefined) throw new TypeError('Invalid observer options'); }
    disconnect() {}
    takeRecords() { return []; }
  }
  for (const ctor of [Performance, PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformanceResourceTiming, PerformanceObserver,
    ...(timing ? [PerformanceNavigationTiming, PerformanceTiming] : [])]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: ctor.name, configurable: true });
    objectDefineProperty(g, ctor.name, { __proto__: null, value: ctor, writable: true, configurable: true });
  }
  objectDefineProperty(g, 'performance', { __proto__: null, value: new Performance(token), writable: true, configurable: true, enumerable: true });
})
