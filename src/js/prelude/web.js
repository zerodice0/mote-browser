(function (n, g, S) {
  'use strict';
  const { EventTarget, Event, DOMException, makeEvent, dispatch, defHandler, reportError, after, cancel, macro } = S;
  const H = S.H;
  const uncurry = Function.prototype.bind.bind(Function.prototype.call);
  Object.assign(S.primordials, {
    arrayFlatMap: uncurry(Array.prototype.flatMap),
    arrayShift: uncurry(Array.prototype.shift),
    arrayPop: uncurry(Array.prototype.pop),
    arraySplice: uncurry(Array.prototype.splice),
    arrayUnshift: uncurry(Array.prototype.unshift),
    regexpReplace: uncurry(RegExp.prototype[Symbol.replace]),
    objectTag: uncurry(Object.prototype.toString),
    NativeMap: Map, NativeSet: Set,
    mapEntries: uncurry(Map.prototype.entries), mapSet: uncurry(Map.prototype.set),
    setAdd: uncurry(Set.prototype.add), setValues: uncurry(Set.prototype.values),
    finalizerRegister: g.FinalizationRegistry && uncurry(g.FinalizationRegistry.prototype.register),
    finalizerUnregister: g.FinalizationRegistry && uncurry(g.FinalizationRegistry.prototype.unregister),
    weakDeref: g.WeakRef && uncurry(g.WeakRef.prototype.deref),
    addEvent: uncurry(EventTarget.prototype.addEventListener)
  });
  const {
    NativeFinalizationRegistry, NativePromise, NativeProxy, NativeWeakRef, SafeMap, SafeSet, SafeWeakMap,
    arrayEvery, arrayFilter, arrayFind, arrayFindIndex, arrayFrom, arrayIsArray, arrayMap, arrayPop, arrayPush,
    arrayShift, arraySome, arraySort, arraySplice, finalizerRegister, finalizerUnregister, functionCall, objectAssign, objectCreate,
    objectDefineProperty, objectFreeze, objectGetOwnPropertyDescriptor, objectHasOwn, objectKeys, objectSetPrototypeOf,
    promiseCatch, promiseResolve, promiseThen, reflectApply, reflectDeleteProperty, reflectGet, reflectOwnKeys,
    reflectSet, regexpReplace, weakDeref
  } = S.primordials;
  const fail = (name, message = '') => new DOMException(message, name);
  class FormDataEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      if (!(init.formData instanceof FormData)) throw new TypeError('Expected FormData');
      objectDefineProperty(this, 'formData', { __proto__: null, value: init.formData, enumerable: true });
    }
  }
  function emit(target, type, init = {}) {
    const ctor = init.lengthComputable !== undefined ? g.ProgressEvent : init.origin !== undefined ? g.MessageEvent :
      init.wasClean !== undefined ? g.CloseEvent : init.formData !== undefined ? FormDataEvent : Event;
    return dispatch(target, makeEvent(type, init, ctor));
  }
  const own = objectHasOwn;
  function exposeLazy(key, create) {
    function publish(value) {
      objectDefineProperty(g, key, { __proto__: null, value, configurable: true, enumerable: true, writable: true });
      return value;
    }
    objectDefineProperty(g, key, { __proto__: null, configurable: true, enumerable: true, get() { return publish(create()); }, set: publish });
  }
  let defer;
  const text = value => String(value).toWellFormed();
  const encode = value => n.utf8e(text(value));
  const isBuffer = value => value instanceof ArrayBuffer;
  const view = value => {
    if (ArrayBuffer.isView(value)) return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    if (isBuffer(value)) return new Uint8Array(value);
    throw new TypeError('Expected a BufferSource');
  };
  function buffer(value) {
    if (isBuffer(value)) return value;
    const bytes = view(value);
    return bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer;
  }
  function join(parts, size) {
    if (parts.length === 1) return parts[0];
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const part of parts) { bytes.set(new Uint8Array(part), offset); offset += part.byteLength; }
    return bytes.buffer;
  }
  const queueMicrotask = callback => {
    if (typeof callback !== 'function') throw new TypeError('Expected a callback');
    if (!defer) {
      defer = promiseResolve();
      objectDefineProperty(defer, 'constructor', { __proto__: null, value: undefined });
    }
    promiseThen(defer, () => { try { callback(); } catch (error) { reportError(error); } });
  };

  function tagClass(ctor) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: ctor.name, configurable: true });
    return ctor;
  }
  let encoderClass;
  function textEncoder() { return encoderClass ??= tagClass(class TextEncoder {
    get encoding() { return 'utf-8'; }
    encode(input = '') { return new Uint8Array(encode(input)); }
    encodeInto(input, destination) {
      if (!(destination instanceof Uint8Array)) throw new TypeError('Expected a Uint8Array');
      input = String(input);
      let read = 0, written = 0;
      for (const cp of input) {
        let value = cp.codePointAt(0);
        if (value >= 0xd800 && value <= 0xdfff) value = 0xfffd;
        const len = value < 0x80 ? 1 : value < 0x800 ? 2 : value < 0x10000 ? 3 : 4;
        if (written + len > destination.length) break;
        if (len === 1) destination[written++] = value;
        else {
          destination[written++] = (0xff << (8 - len)) | (value >> (6 * (len - 1)));
          for (let shift = 6 * (len - 2); shift >= 0; shift -= 6) destination[written++] = 0x80 | ((value >> shift) & 63);
        }
        read += cp.length;
      }
      return { read, written };
    }
  }); }
  let encodingAliases;
  function encodingLabels() {
    const labels = objectCreate(null);
    for (const group of [
    'utf-8 unicode-1-1-utf-8 unicode11utf8 unicode20utf8 utf8 x-unicode20utf8',
    'utf-16le utf-16 csunicode iso-10646-ucs-2 ucs-2 unicode unicodefeff', 'utf-16be unicodefffe',
    'windows-1252 ansi_x3.4-1968 ascii us-ascii cp1252 cp819 csisolatin1 ibm819 iso-8859-1 iso-ir-100 iso8859-1 iso88591 iso_8859-1 iso_8859-1:1987 l1 latin1 x-cp1252',
    'euc-kr cseuckr csksc56011987 iso-ir-149 korean ks_c_5601-1987 ks_c_5601-1989 ksc5601 ksc_5601 windows-949',
    'shift_jis csshiftjis ms932 ms_kanji shift-jis sjis windows-31j x-sjis',
    'gbk chinese csgb2312 csiso58gb231280 gb2312 gb_2312 gb_2312-80 iso-ir-58 x-gbk', 'gb18030',
    'big5 big5-hkscs cn-big5 csbig5 x-x-big5', 'euc-jp cseucpkdfmtjapanese x-euc-jp', 'iso-2022-jp csiso2022jp',
    'ibm866 866 cp866 csibm866', 'koi8-r cskoi8r koi koi8 koi8_r', 'koi8-u koi8-ru', 'macintosh csmacintosh mac x-mac-roman',
    'windows-874 dos-874 iso-8859-11 iso8859-11 iso885911 tis-620', 'x-mac-cyrillic x-mac-ukrainian', 'x-user-defined',
    'iso-8859-8-i csiso88598i logical', 'iso-8859-8 csiso88598e visual hebrew', 'iso-8859-6 csiso88596e csiso88596i arabic',
    'iso-8859-2 latin2 l2', 'iso-8859-3 latin3 l3', 'iso-8859-4 latin4 l4', 'iso-8859-5 cyrillic', 'iso-8859-7 greek greek8',
    'iso-8859-10 latin6 l6', 'iso-8859-13', 'iso-8859-14', 'iso-8859-15 latin9', 'iso-8859-16'
  ]) {
      const names = group.split(' '), name = names[0];
      for (const alias of names) labels[alias] = name;
      if (/^iso-8859-\d+$/.test(name)) {
        const suffix = name.slice(9);
        labels['iso8859-' + suffix] = labels['iso8859' + suffix] = labels['iso_8859-' + suffix] = name;
      }
    }
    for (let i = 1250; i <= 1258; i++) labels['cp' + i] = labels['x-cp' + i] = labels['windows-' + i] = 'windows-' + i;
    labels['iso-8859-9'] = labels.latin5 = 'windows-1254';
    return labels;
  }
  function decodeBoundary(bytes, label) {
    let end = bytes.length;
    if (!end) return end;
    if (label === 'utf-8') {
      let i = end - 1;
      while (i >= 0 && end - i <= 3 && (bytes[i] & 0xc0) === 0x80) i--;
      if (i >= 0) {
        const b = bytes[i], length = b >= 0xf0 && b <= 0xf4 ? 4 : b >= 0xe0 && b <= 0xef ? 3 : b >= 0xc2 && b <= 0xdf ? 2 : 0;
        const second = bytes[i + 1];
        if (end - i < length && !(b === 0xe0 && second < 0xa0 || b === 0xed && second >= 0xa0 || b === 0xf0 && second < 0x90 || b === 0xf4 && second >= 0x90)) end = i;
      }
    } else if (label === 'utf-16le' || label === 'utf-16be') {
      end -= end % 2;
      if (end >= 2 && ((label === 'utf-16le' ? bytes[end - 1] : bytes[end - 2]) & 0xfc) === 0xd8) end -= 2;
    } else if (label === 'euc-kr' || label === 'shift_jis' || label === 'gbk' || label === 'gb18030' || label === 'big5' || label === 'euc-jp') {
      const shift = label === 'shift_jis', jp = label === 'euc-jp', gb = label === 'gb18030' || label === 'gbk';
      for (let i = 0; i < end;) {
        const b = bytes[i], c = bytes[i + 1];
        const lead = shift ? b >= 0x81 && b <= 0x9f || b >= 0xe0 && b <= 0xfc : jp ? b === 0x8e || b === 0x8f || b >= 0xa1 && b <= 0xfe : b >= 0x81 && b <= 0xfe;
        if (!lead) { i++; continue; }
        if (i + 1 === end) return i;
        if (gb && c >= 0x30 && c <= 0x39) {
          if (i + 2 === end || (bytes[i + 2] >= 0x81 && bytes[i + 2] <= 0xfe && i + 3 === end)) return i;
          i += bytes[i + 2] >= 0x81 && bytes[i + 2] <= 0xfe && bytes[i + 3] >= 0x30 && bytes[i + 3] <= 0x39 ? 4 : 1;
        } else if (jp && b === 0x8f && c >= 0xa1 && c <= 0xfe) {
          if (i + 2 === end) return i;
          i += bytes[i + 2] >= 0xa1 && bytes[i + 2] <= 0xfe ? 3 : 2;
        } else {
          const trail = jp ? c >= 0xa1 && c <= (b === 0x8e ? 0xdf : 0xfe) : shift ? c >= 0x40 && c <= 0xfc && c !== 0x7f : gb ? c >= 0x40 && c <= 0xfe && c !== 0x7f : label === 'big5' ? c >= 0x40 && c <= 0x7e || c >= 0xa1 && c <= 0xfe : c >= 0x41 && c <= 0xfe;
          i += trail ? 2 : 1;
        }
      }
    }
    return end;
  }
  const isoModes = [[27, 40, 66], [27, 40, 74], [27, 40, 73], [27, 36, 66]];
  function isoBoundary(bytes, mode) {
    let i = 0;
    while (i < bytes.length) {
      const a = bytes[i], b = bytes[i + 1], c = bytes[i + 2];
      if (a === 27) {
        if (b === undefined || (b === 40 || b === 36) && c === undefined) break;
        if (b === 40 && (c === 66 || c === 74 || c === 73)) { mode = c === 66 ? 0 : c === 74 ? 1 : 2; i += 3; continue; }
        if (b === 36 && (c === 64 || c === 66)) { mode = 3; i += 3; continue; }
      } else if (mode === 3 && a >= 33 && a <= 126) {
        if (b === undefined) break;
        if (b >= 33 && b <= 126) { i += 2; continue; }
      }
      i++;
    }
    return [i, mode];
  }
  function decodeUTF8(data, preserveBOM = false) {
    const bytes = new Uint8Array(data);
    return n.utf8d(!preserveBOM && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf ? data.slice(3) : data, 'utf-8', false);
  }
  let decoderClass;
  function textDecoder() { return decoderClass ??= tagClass(class TextDecoder {
    #encoding; #fatal; #ignoreBOM; #tail = null; #start = true; #iso = 0;
    constructor(label = 'utf-8', options = {}) {
      label = String(label).replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, '').toLowerCase();
      encodingAliases ??= encodingLabels();
      if (!own(encodingAliases, label)) throw new RangeError('Unsupported encoding: ' + label);
      this.#encoding = encodingAliases[label]; this.#fatal = !!options.fatal; this.#ignoreBOM = !!options.ignoreBOM;
    }
    get encoding() { return this.#encoding; }
    get fatal() { return this.#fatal; }
    get ignoreBOM() { return this.#ignoreBOM; }
    decode(input, options = {}) {
      const stream = !!options.stream, label = this.#encoding;
      let bytes = input === undefined ? new Uint8Array(0) : view(input);
      if (this.#tail) bytes = new Uint8Array(join([this.#tail, buffer(bytes)], this.#tail.byteLength + bytes.byteLength));
      const mode = this.#iso;
      let end = bytes.length;
      if (stream) {
        if (label === 'iso-2022-jp') [end, this.#iso] = isoBoundary(bytes, mode);
        else end = decodeBoundary(bytes, label);
      } else this.#iso = 0;
      this.#tail = end < bytes.length ? bytes.slice(end).buffer : null;
      if (!end) { if (!stream) this.#start = true; return ''; }
      const bom = label === 'utf-8' ? bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf ? 3 : 0 :
        label === 'utf-16le' && bytes[0] === 0xff && bytes[1] === 0xfe || label === 'utf-16be' && bytes[0] === 0xfe && bytes[1] === 0xff ? 2 : 0;
      const start = this.#start;
      this.#start = !stream;
      try {
        let data = buffer(bytes.subarray(bom, end));
        if (mode) data = join([Uint8Array.from(isoModes[mode]).buffer, data], 3 + data.byteLength);
        const value = n.utf8d(data, label, this.#fatal);
        return bom && (!start || this.#ignoreBOM) ? '\ufeff' + value : value;
      } catch (err) {
        this.#tail = null; this.#start = true; this.#iso = 0;
        throw new TypeError(String(err.message || err));
      }
    }
  }); }

  const atob = input => {
    const bytes = n.b64d(String(input));
    if (bytes == null) throw fail('InvalidCharacterError', 'Invalid base64');
    return latin1(bytes);
  };
  function latin1(bytes) {
    bytes = new Uint8Array(bytes);
    let result = '';
    for (let i = 0; i < bytes.length; i += 4096) result += String.fromCharCode(...bytes.subarray(i, i + 4096));
    return result;
  }
  const btoa = input => {
    input = String(input);
    const bytes = new Uint8Array(input.length);
    for (let i = 0; i < bytes.length; i++) {
      const c = input.charCodeAt(i);
      if (c > 255) throw fail('InvalidCharacterError', 'Value is not Latin-1');
      bytes[i] = c;
    }
    return n.b64e(bytes.buffer);
  };

  const signalKey = {};
  let triggerAbort, onAbort, abortReason, dependentSignals;
  function removeAbortSteps(steps) { for (const remove of steps) remove(); }
  function relayAbort(ref, source) { return () => { const dependent = weakDeref(ref); if (dependent) triggerAbort(dependent, abortReason(source)); }; }
  class AbortSignal extends EventTarget {
    #aborted = false; #reason; #steps;
    constructor(key) { super(); if (key !== signalKey) throw new TypeError('Illegal constructor'); }
    get aborted() { return this.#aborted; }
    get reason() { return this.#reason; }
    throwIfAborted() { if (this.#aborted) throw this.#reason; }
    static abort(reason) { const signal = new AbortSignal(signalKey); triggerAbort(signal, reason); return signal; }
    static timeout(ms) {
      ms = Number(ms);
      if (!Number.isFinite(ms) || ms < 0 || ms > Number.MAX_SAFE_INTEGER) throw new RangeError('Invalid timeout');
      const signal = new AbortSignal(signalKey);
      after(Math.min(Math.trunc(ms), 2147483647), () => triggerAbort(signal, fail('TimeoutError', 'The operation timed out')));
      return signal;
    }
    static any(signals) {
      const signal = new AbortSignal(signalKey), sources = arrayFrom(signals);
      for (const source of sources) if (S.abortState(source) === undefined) throw new TypeError('Expected AbortSignal');
      for (const source of sources) if (S.abortState(source)) { triggerAbort(signal, abortReason(source)); return signal; }
      if (sources.length) {
        const removals = [], weak = !!(NativeWeakRef && NativeFinalizationRegistry);
        const ref = weak ? new NativeWeakRef(signal) : null;
        for (const source of new SafeSet(sources)) arrayPush(removals, onAbort(source, weak ? relayAbort(ref, source) : () => triggerAbort(signal, abortReason(source))));
        if (weak) {
          dependentSignals ??= new NativeFinalizationRegistry(removeAbortSteps);
          finalizerRegister(dependentSignals, signal, removals, ref);
        }
        onAbort(signal, () => { if (ref) finalizerUnregister(dependentSignals, ref); removeAbortSteps(removals); });
      }
      return signal;
    }
    static {
      S.abortState = signal => signal !== null && typeof signal === 'object' && #aborted in signal ? signal.#aborted : undefined;
      abortReason = signal => signal.#reason;
      triggerAbort = (signal, reason = fail('AbortError', 'The operation was aborted')) => {
        if (signal.#aborted) return;
        signal.#aborted = true; signal.#reason = reason;
        const steps = signal.#steps;
        signal.#steps = undefined;
        if (steps) for (const step of steps) step();
        emit(signal, 'abort');
      };
      onAbort = S.onAbort = (signal, step) => {
        if (signal.#aborted) { step(); return () => {}; }
        const steps = signal.#steps || (signal.#steps = new SafeSet());
        steps.add(step);
        return () => steps.delete(step);
      };
    }
  }
  class AbortController {
    #signal = new AbortSignal(signalKey);
    get signal() { return this.#signal; }
    abort(reason) { triggerAbort(this.#signal, reason); }
  }
  defHandler(AbortSignal.prototype, ['abort']);

  const pair = value => {
    const items = arrayFrom(value);
    if (items.length !== 2) throw new TypeError('Expected a name/value pair');
    return items;
  };
  function initPairs(init, append) {
    if (init == null) return;
    if (typeof init === 'object' && typeof init[Symbol.iterator] === 'function') {
      for (const entry of init) { const [key, value] = pair(entry); append(key, value); }
    } else for (const key of objectKeys(init)) append(key, init[key]);
  }
  let paramsOwner, paramsRead;
  class URLSearchParams {
    #list = []; #owner;
    constructor(init = '') {
      if (typeof init === 'object') initPairs(init, (k, v) => this.append(k, v));
      else this.#read(text(init));
    }
    #read(query) {
      this.#list.length = 0;
      if (query[0] === '?') query = query.slice(1);
      for (const field of query.split('&')) {
        if (!field) continue;
        const i = field.indexOf('=');
        arrayPush(this.#list, [urlDecode(i < 0 ? field : field.slice(0, i)), urlDecode(i < 0 ? '' : field.slice(i + 1))]);
      }
    }
    #update() { if (this.#owner) this.#owner.search = this.toString(); }
    get size() { return this.#list.length; }
    append(name, value) { arrayPush(this.#list, [text(name), text(value)]); this.#update(); }
    delete(name, value) {
      name = text(name); if (value !== undefined) value = text(value);
      this.#list = arrayFilter(this.#list, entry => entry[0] !== name || value !== undefined && entry[1] !== value);
      this.#update();
    }
    get(name) { name = text(name); const item = arrayFind(this.#list, entry => entry[0] === name); return item ? item[1] : null; }
    getAll(name) { name = text(name); return arrayMap(arrayFilter(this.#list, entry => entry[0] === name), entry => entry[1]); }
    has(name, value) { name = text(name); if (value !== undefined) value = text(value); return arraySome(this.#list, entry => entry[0] === name && (value === undefined || entry[1] === value)); }
    set(name, value) {
      name = text(name); value = text(value);
      const i = arrayFindIndex(this.#list, entry => entry[0] === name);
      if (i < 0) arrayPush(this.#list, [name, value]);
      else { this.#list[i][1] = value; this.#list = arrayFilter(this.#list, (entry, j) => j <= i || entry[0] !== name); }
      this.#update();
    }
    sort() { arraySort(this.#list, (a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.#update(); }
    *entries() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i].slice(); }
    *keys() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i][0]; }
    *values() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i][1]; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(callback, self) { for (let i = 0; i < this.#list.length; i++) functionCall(callback, self, this.#list[i][1], this.#list[i][0], this); }
    toString() { return arrayMap(this.#list, ([k, v]) => urlEncode(k) + '=' + urlEncode(v)).join('&'); }
    static { paramsOwner = (params, owner) => { params.#owner = owner; }; paramsRead = (params, query) => params.#read(query); }
  }
  function urlDecode(value) {
    value = value.replace(/\+/g, ' ');
    if (!value.includes('%')) return value;
    const raw = new Uint8Array(encode(value)), bytes = new Uint8Array(raw.length);
    let size = 0;
    for (let i = 0; i < raw.length; i++) {
      const c = raw[i];
      if (c === 37 && i + 2 < raw.length) {
        const a = hex(raw[i + 1]), b = hex(raw[i + 2]);
        if (a >= 0 && b >= 0) { bytes[size++] = a * 16 + b; i += 2; continue; }
      }
      bytes[size++] = c;
    }
    return decodeUTF8(buffer(bytes.subarray(0, size)), true);
  }
  function hex(c) { return c >= 48 && c <= 57 ? c - 48 : (c | 32) >= 97 && (c | 32) <= 102 ? (c | 32) - 87 : -1; }
  const urlEncode = value => regexpReplace(/%20|[!'()~]/g, encodeURIComponent(value), match => match === '%20' ? '+' : '%' + match.charCodeAt(0).toString(16).toUpperCase());
  const urlParts = ['href', 'protocol', 'username', 'password', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin'];
  let urlGet, urlWrite;
  class URL {
    #parts; #params;
    constructor(input, base) {
      this.#parts = urlParse(input, base);
      if (!this.#parts) throw new TypeError('Invalid URL');
    }
    get searchParams() {
      if (!this.#params) { this.#params = new URLSearchParams(this.search); paramsOwner(this.#params, this); }
      return this.#params;
    }
    toString() { return this.href; }
    toJSON() { return this.href; }
    static canParse(input, base) { return !!urlParse(input, base); }
    static parse(input, base) {
      input = text(input); base = base === undefined ? undefined : text(base);
      try { return new URL(input, base); } catch (_) { return null; }
    }
    static createObjectURL(blob) { if (!(blob instanceof Blob)) throw new TypeError('Expected Blob'); return n.blobPut(blobBuffer(blob), blob.type); }
    static revokeObjectURL(url) { n.blobDel(String(url)); }
    static {
      urlGet = (url, i) => url.#parts[i];
      urlWrite = (url, i, value) => {
        const parts = i === 0 ? n.url(text(value), '') : n.urlSet(url.href, urlParts[i], text(value));
        if (!parts) { if (i === 0) throw new TypeError('Invalid URL'); return; }
        const previous = url.#parts[8];
        url.#parts = parts;
        if (url.#params && previous !== parts[8]) paramsRead(url.#params, parts[8]);
      };
    }
  }
  function urlParse(input, base) {
    input = text(input);
    if (base === undefined) return n.url(input, '');
    base = text(base);
    return base ? n.url(input, base) : null;
  }
  for (const [i, part] of urlParts.entries()) objectDefineProperty(URL.prototype, part, { __proto__: null,
    configurable: true, enumerable: true, get() { return urlGet(this, i); },
    set: i === 10 ? undefined : function (value) { urlWrite(this, i, value); }
  });
  const resolveURL = value => new URL(value, n.base());

  const mime = value => /^[\x20-\x7e]*$/.test(value) ? value.toLowerCase() : '';
  let blobBuffer, blobFromBuffer;
  class Blob {
    #data; #type;
    constructor(parts = [], options = {}) {
      const chunks = [];
      let size = 0;
      for (const part of parts) {
        const chunk = part instanceof Blob ? part.#data : isBuffer(part) || ArrayBuffer.isView(part) ? view(part).slice().buffer : encode(part);
        if (chunk.byteLength) { arrayPush(chunks, chunk); size += chunk.byteLength; }
      }
      this.#data = join(chunks, size);
      this.#type = mime(String(options.type ?? ''));
    }
    get size() { return this.#data.byteLength; }
    get type() { return this.#type; }
    slice(start = 0, end = this.size, type = '') {
      const output = new Blob([], { type });
      start = Math.trunc(start) || 0; end = Math.trunc(end) || 0;
      if (start < 0) start = Math.max(this.size + start, 0);
      if (end < 0) end = Math.max(this.size + end, 0);
      output.#data = this.#data.slice(start, end);
      return output;
    }
    async arrayBuffer() { return this.#data.slice(0); }
    async bytes() { return new Uint8Array(this.#data.slice(0)); }
    async text() { return decodeUTF8(this.#data); }
    stream() {
      const data = this.#data;
      let offset = 0;
      return makeReadable({ type: 'bytes', pull(controller) {
        const end = Math.min(offset + 65536, data.byteLength);
        if (end > offset) controller.enqueue(new Uint8Array(data.slice(offset, end)));
        offset = end;
        if (end === data.byteLength) controller.close();
      } });
    }
    static {
      blobBuffer = blob => blob.#data;
      blobFromBuffer = (bytes, type) => {
        const blob = new Blob([], { type });
        blob.#data = bytes;
        return blob;
      };
    }
  }
  class File extends Blob {
    #name; #lastModified;
    constructor(parts, name, options = {}) {
      super(parts, options); this.#name = text(name); this.#lastModified = options.lastModified === undefined ? Date.now() : Math.trunc(Number(options.lastModified)) || 0;
    }
    get name() { return this.#name; }
    get lastModified() { return this.#lastModified; }
    get webkitRelativePath() { return ''; }
  }
  function constants(ctor, values) {
    for (const key of objectKeys(values)) {
      const desc = { value: values[key], enumerable: true };
      objectDefineProperty(ctor, key, desc); objectDefineProperty(ctor.prototype, key, desc);
    }
  }

  function formValue(value, name) {
    if (!(value instanceof Blob)) {
      if (name !== undefined) throw new TypeError('Expected Blob for a filename');
      return text(value);
    }
    return name === undefined && value instanceof File ? value : new File([value], name === undefined ? 'blob' : name, { type: value.type, lastModified: value instanceof File ? value.lastModified : undefined });
  }
  class FormData {
    #list = [];
    constructor(form, submitter) {
      if (form !== undefined) {
        if (!g.HTMLFormElement || !(form instanceof g.HTMLFormElement)) throw new TypeError('Expected an HTMLFormElement');
        for (const [name, value] of S.formEntries(form, submitter)) this.append(name, value);
        emit(form, 'formdata', { formData: this, bubbles: true });
      }
    }
    append(name, value, filename) { arrayPush(this.#list, [text(name), formValue(value, filename)]); }
    delete(name) { name = text(name); this.#list = arrayFilter(this.#list, item => item[0] !== name); }
    get(name) { name = text(name); return arrayFind(this.#list, item => item[0] === name)?.[1] ?? null; }
    getAll(name) { name = text(name); return arrayMap(arrayFilter(this.#list, item => item[0] === name), item => item[1]); }
    has(name) { name = text(name); return arraySome(this.#list, item => item[0] === name); }
    set(name, value, filename) {
      name = text(name); value = formValue(value, filename);
      const i = arrayFindIndex(this.#list, item => item[0] === name);
      if (i < 0) arrayPush(this.#list, [name, value]);
      else { this.#list[i][1] = value; this.#list = arrayFilter(this.#list, (entry, j) => j <= i || entry[0] !== name); }
    }
    *entries() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i].slice(); }
    *keys() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i][0]; }
    *values() { for (let i = 0; i < this.#list.length; i++) yield this.#list[i][1]; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(callback, self) { for (let i = 0; i < this.#list.length; i++) functionCall(callback, self, this.#list[i][1], this.#list[i][0], this); }
  }
  const crlf = value => value.replace(/\r\n|\r|\n/g, '\r\n');
  const escapeField = value => regexpReplace(/[\r\n"]/g, value, c => c === '\r' ? '%0D' : c === '\n' ? '%0A' : '%22');
  function multipart(form) {
    const boundary = '----mote' + regexpReplace(/[+/]/g, n.b64e(n.random(18)), c => c === '+' ? '-' : '_');
    const chunks = [];
    let size = 0;
    function push(part) { arrayPush(chunks, part); size += part.byteLength; }
    for (const [name, value] of form) {
      const prefix = '--' + boundary + '\r\nContent-Disposition: form-data; name="' + escapeField(crlf(name)) + '"';
      if (value instanceof File) {
        push(encode(prefix + '; filename="' + escapeField(value.name) + '"\r\nContent-Type: ' + (value.type || 'application/octet-stream') + '\r\n\r\n'));
        push(blobBuffer(value)); push(encode('\r\n'));
      } else push(encode(prefix + '\r\n\r\n' + crlf(value) + '\r\n'));
    }
    push(encode('--' + boundary + '--\r\n'));
    return [join(chunks, size), 'multipart/form-data; boundary=' + boundary];
  }
  function bodyInput(value) {
    if (value == null) return [null, ''];
    if (value instanceof Blob) return [blobBuffer(value), value.type];
    if (value instanceof FormData) return multipart(value);
    if (value instanceof URLSearchParams) return [encode(value), 'application/x-www-form-urlencoded;charset=UTF-8'];
    if (isBuffer(value) || ArrayBuffer.isView(value)) return [view(value).slice().buffer, ''];
    if (typeof value.getReader === 'function') throw new TypeError('Streaming uploads are not supported');
    return [encode(value), 'text/plain;charset=UTF-8'];
  }

  const tokenPattern = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;
  function headerName(name) {
    name = String(name);
    if (!tokenPattern.test(name)) throw new TypeError('Invalid header name');
    return name.toLowerCase();
  }
  function headerValue(value) {
    value = String(value).replace(/^[\t\r\n ]+|[\t\r\n ]+$/g, '');
    if (/[\0\r\n]|[^\x00-\xff]/.test(value)) throw new TypeError('Invalid header value');
    return value;
  }
  const forbiddenHeader = /^(?:accept-charset|accept-encoding|access-control-request-headers|access-control-request-method|connection|content-length|cookie2?|date|dnt|expect|host|keep-alive|origin|referer|set-cookie|te|trailer|transfer-encoding|upgrade|via|proxy-.*|sec-.*)$/;
  let setGuard;
  class Headers {
    #map = new SafeMap(); #guard = '';
    constructor(init) { initPairs(init, (name, value) => this.append(name, value)); }
    #allowed(name, value) {
      if (this.#guard === 'immutable') throw new TypeError('Headers are immutable');
      if (this.#guard === 'request' || this.#guard === 'request-no-cors') {
        if (forbiddenHeader.test(name) || /^(?:x-http-method|x-http-method-override|x-method-override)$/.test(name) && /(?:^|,)\s*(?:CONNECT|TRACE|TRACK)\s*(?:,|$)/i.test(value)) return false;
      }
      if (this.#guard === 'request-no-cors') {
        if (value.length > 128) return false;
        if (name === 'accept') return !/[\x00-\x08\x0a-\x1f\x7f"():<>?@\[\]{}\\]/.test(value);
        if (name === 'accept-language' || name === 'content-language') return /^[0-9a-z *,.;=\-]*$/i.test(value);
        if (name === 'content-type') return /^(?:application\/x-www-form-urlencoded|multipart\/form-data|text\/plain)$/i.test(value.split(';', 1)[0].trim());
        return false;
      }
      return this.#guard !== 'response' || name !== 'set-cookie' && name !== 'set-cookie2';
    }
    append(name, value) {
      name = headerName(name); value = headerValue(value);
      const prev = this.#map.get(name);
      if (!this.#allowed(name, prev ? prev.join(', ') + ', ' + value : value)) return;
      if (prev) arrayPush(prev, value); else this.#map.set(name, [value]);
    }
    delete(name) { name = headerName(name); if (this.#guard === 'immutable') throw new TypeError('Headers are immutable'); this.#map.delete(name); }
    get(name) { return this.#map.get(headerName(name))?.join(', ') ?? null; }
    getSetCookie() { return this.#map.get('set-cookie')?.slice() || []; }
    has(name) { return this.#map.has(headerName(name)); }
    set(name, value) { name = headerName(name); value = headerValue(value); if (this.#allowed(name, value)) this.#map.set(name, [value]); }
    *entries() {
      for (const name of arraySort([...this.#map.keys()])) {
        const values = this.#map.get(name);
        if (values) {
          if (name === 'set-cookie') for (const value of values) yield [name, value];
          else yield [name, values.join(', ')];
        }
      }
    }
    *keys() { for (const item of this) yield item[0]; }
    *values() { for (const item of this) yield item[1]; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(callback, self) { for (const [name, value] of this) functionCall(callback, self, value, name, this); }
    static { setGuard = (headers, guard) => { headers.#guard = guard; }; }
  }
  function makeHeaders(init, guard) { const headers = new Headers(); setGuard(headers, guard); initPairs(init, (k, v) => headers.append(k, v)); return headers; }
  function responseHeaders(flat) {
    const headers = new Headers();
    for (let i = 0; i < flat.length; i += 2) {
      if (!tokenPattern.test(flat[i]) || /^set-cookie2?$/i.test(flat[i]) || /[\r\n\0]/.test(flat[i + 1])) continue;
      const name = flat[i].toLowerCase(), value = flat[i + 1];
      headers.append(name, /[^\x00-\xff]/.test(value) ? latin1(encode(value)) : value);
    }
    setGuard(headers, 'immutable');
    return headers;
  }
  const noBodyStatus = status => status === 101 || status === 103 || status === 204 || status === 205 || status === 304;
  const charsetOf = type => {
    const charset = /;\s*charset\s*=\s*(?:"([^"]*)"|([^;\s]*))/i.exec(type || '');
    return charset?.[1] || charset?.[2] || 'utf-8';
  };
  class Body {
    parts = []; size = 0; state = 0; consumed = false; stream = null; branches; parent; wait; controller; stop; error; shared = false; discard = false;
    get used() { return this.consumed || !!this.stream?._disturbed; }
    add(chunk) {
      if (this.state || !chunk.byteLength) return;
      const stack = this.branches?.size ? [] : null;
      let body = this;
      while (body) {
        if (body.branches) for (const branch of body.branches) arrayPush(stack, branch);
        if (!body.discard) {
          if (body.controller && body.wait) {
            body.controller.enqueue(new Uint8Array(body.shared ? chunk.slice(0) : chunk));
            body.wait(); body.wait = undefined;
          } else { arrayPush(body.parts, chunk); body.size += chunk.byteLength; }
        }
        body = stack?.pop();
      }
    }
    finish(error) {
      const stack = this.branches?.size ? [] : null;
      let body = this;
      while (body) {
        if (!body.state) {
          body.state = error === undefined ? 1 : 2; body.error = error; body.stop = body.parent = undefined;
          if (body.branches) for (const branch of body.branches) arrayPush(stack, branch);
          body.branches = undefined;
          if (body.state === 2) { body.parts.length = 0; body.size = 0; }
          if (body.controller && (body.state === 2 || !body.parts.length)) body.#flush(body.controller);
          if (body.wait) { body.wait(); body.wait = undefined; }
        }
        body = stack?.pop();
      }
    }
    #flush(controller) {
      if (this.state === 2) { this.controller = undefined; controller.error(this.error); }
      else if (this.parts.length) {
        const chunk = arrayShift(this.parts); this.size -= chunk.byteLength;
        controller.enqueue(new Uint8Array(this.shared ? chunk.slice(0) : chunk));
        if (!this.parts.length && this.state === 1) { this.controller = undefined; controller.close(); }
      } else if (this.state === 1) { this.controller = undefined; controller.close(); }
    }
    #discard(reason) {
      this.discard = true; this.parts.length = 0; this.size = 0; this.controller = undefined;
      if (this.wait) { this.wait(); this.wait = undefined; }
      for (let body = this; body && body.discard && !body.branches?.size;) {
        const parent = body.parent;
        parent?.branches.delete(body);
        body.stop?.(reason); body.finish(reason);
        body = parent;
      }
    }
    asStream() {
      if (!this.stream) {
        const self = this;
        this.stream = makeReadable({ type: 'bytes',
          start(controller) {
            if (self.consumed) controller.error(new TypeError('Body already used'));
            else if (self.state === 2) controller.error(self.error);
            else if (self.state === 1 && !self.parts.length) controller.close();
            else self.controller = controller;
          },
          pull(controller) {
            self.controller = controller;
            if (self.parts.length || self.state) self.#flush(controller);
            else return new NativePromise(resolve => { self.wait = resolve; });
          },
          cancel(reason) { self.#discard(reason); }
        });
      }
      return this.stream;
    }
    async consume(expose = false) {
      if (this.used || this.stream?.locked) throw new TypeError('Body already used');
      if (this.stream) return new StreamBody(this.stream, true).consume();
      this.consumed = true;
      if (!this.state) await new NativePromise(resolve => { this.wait = resolve; });
      if (this.state === 2) throw this.error;
      const output = join(this.parts, this.size), copy = expose && this.shared && this.parts.length === 1;
      this.parts.length = 0; this.size = 0;
      return copy ? output.slice(0) : output;
    }
    take() {
      const branch = this.clone();
      this.consumed = true;
      if (this.stream) promiseCatch(this.stream.cancel(), () => {});
      else this.#discard();
      return branch;
    }
    clone() {
      if (this.used || this.stream?.locked) throw new TypeError('Body already used');
      const branch = new Body();
      this.shared = branch.shared = true;
      branch.parts = this.parts.slice(); branch.size = this.size; branch.state = this.state; branch.error = this.error;
      if (!this.state) {
        (this.branches || (this.branches = new SafeSet())).add(branch); branch.parent = this;
      }
      return branch;
    }
  }
  function loadedBody(chunk, shared = false) { if (chunk === null) return null; const body = new Body(); body.shared = shared; body.add(chunk); body.finish(); return body; }
  const bodies = new SafeWeakMap(), requestData = new SafeWeakMap(), responseData = new SafeWeakMap();
  class BodyMethods {
    get body() { return bodies.get(this)?.asStream() ?? null; }
    get bodyUsed() { return bodies.get(this)?.used ?? false; }
    async arrayBuffer() { return await bodies.get(this)?.consume(true) ?? new ArrayBuffer(0); }
    async bytes() { return new Uint8Array(await this.arrayBuffer()); }
    async text() { return decodeUTF8(await bodies.get(this)?.consume() ?? new ArrayBuffer(0)); }
    async json() { return JSON.parse(await this.text()); }
    async blob() {
      const bytes = await bodies.get(this)?.consume(true) ?? new ArrayBuffer(0);
      return blobFromBuffer(bytes, this.headers.get('content-type') || '');
    }
    async formData() { return parseForm(await bodies.get(this)?.consume() ?? new ArrayBuffer(0), this.headers.get('content-type') || ''); }
  }
  function parseForm(bytes, type) {
    const form = new FormData();
    if (/^application\/x-www-form-urlencoded(?:\s*;|$)/i.test(type)) {
      for (const [name, value] of new URLSearchParams(new (textDecoder())().decode(bytes))) form.append(name, value);
      return form;
    }
    const boundary = /^multipart\/form-data\s*;/i.test(type) && /;\s*boundary\s*=\s*(?:"([^"]+)"|([^\s;]+))/i.exec(type);
    if (!boundary) throw new TypeError('Unsupported form encoding');
    const delimiter = '--' + (boundary[1] || boundary[2]), data = new Uint8Array(bytes);
    let cursor = findBytes(data, delimiter, 0);
    while (cursor >= 0) {
      cursor += delimiter.length;
      if (data[cursor] === 45 && data[cursor + 1] === 45) return form;
      if (data[cursor] !== 13 || data[cursor + 1] !== 10) throw new TypeError('Malformed multipart body');
      const endHeader = findBytes(data, '\r\n\r\n', cursor + 2);
      if (endHeader < 0) break;
      const header = new (textDecoder())().decode(data.subarray(cursor + 2, endHeader));
      const disposition = /^Content-Disposition:\s*form-data([^\r\n]*)/im.exec(header);
      const name = disposition && /;\s*name="([^"]*)"/i.exec(disposition[1]);
      const filename = disposition && /;\s*filename="([^"]*)"/i.exec(disposition[1]);
      const start = endHeader + 4;
      let end = start - 1;
      do { end = findBytes(data, '\r\n' + delimiter, end + 1); }
      while (end >= 0 && !((data[end + delimiter.length + 2] === 13 && data[end + delimiter.length + 3] === 10) || (data[end + delimiter.length + 2] === 45 && data[end + delimiter.length + 3] === 45)));
      if (end < 0 || !name) break;
      const value = data.subarray(start, end);
      if (filename) form.append(name[1], new File([value], filename[1], { type: /^Content-Type:\s*([^\r\n]+)/im.exec(header)?.[1] || 'application/octet-stream' }));
      else form.append(name[1], new (textDecoder())().decode(value));
      cursor = end + 2;
    }
    throw new TypeError('Malformed multipart body');
  }
  function findBytes(bytes, pattern, from) {
    for (let i = from; i <= bytes.length - pattern.length; i++) {
      let j = 0;
      while (j < pattern.length && bytes[i + j] === pattern.charCodeAt(j)) j++;
      if (j === pattern.length) return i;
    }
    return -1;
  }
  const method = value => {
    value = String(value);
    const upper = value.toUpperCase();
    if (!tokenPattern.test(value) || /^(?:CONNECT|TRACE|TRACK)$/.test(upper)) throw new TypeError('Invalid HTTP method');
    return /^(?:DELETE|GET|HEAD|OPTIONS|POST|PUT)$/.test(upper) ? upper : value;
  };
  function choice(value, options) { value = String(value); if (!options.includes(value)) throw new TypeError('Invalid value: ' + value); return value; }
  class Request extends BodyMethods {
    constructor(input, init = {}) {
      super();
      const prev = requestData.get(input), url = prev ? new URL(prev.url) : resolveURL(input);
      if (url.username || url.password) throw new TypeError('Request URL contains credentials');
      url.hash = '';
      let data, contentType, streamed;
      const source = bodies.get(input), body = init.body;
      const keepalive = !!(init.keepalive ?? prev?.keepalive);
      if (body != null) {
        if (S.readableState?.(body)) {
          if (body.locked || body._disturbed) throw new TypeError('Body already used');
          streamed = new StreamBody(body);
        } else [data, contentType] = bodyInput(body);
      } else if (prev && source && (source.used || source.stream?.locked)) throw new TypeError('Body already used');
      const verb = init.method === undefined ? prev?.method ?? 'GET' : method(init.method);
      if ((verb === 'GET' || verb === 'HEAD') && (body != null || prev && source)) throw new TypeError('GET and HEAD requests cannot have a body');
      const mode = choice(init.mode ?? prev?.mode ?? 'cors', ['cors', 'no-cors', 'same-origin', 'navigate']);
      if (mode === 'navigate' || mode === 'no-cors' && !['GET', 'HEAD', 'POST'].includes(verb)) throw new TypeError('Invalid request mode');
      const duplex = init.duplex;
      if (duplex !== undefined ? String(duplex) !== 'half' : streamed) throw new TypeError('A streaming request body requires duplex: half');
      if (streamed || body == null && source instanceof StreamBody) {
        if (mode === 'no-cors' || keepalive) throw new TypeError('Streaming bodies require CORS or same-origin mode and cannot use keepalive');
      }
      const headers = makeHeaders(init.headers ?? prev?.headers, mode === 'no-cors' ? 'request-no-cors' : 'request');
      if (contentType && !headers.has('content-type')) headers.set('content-type', contentType);
      const signal = init.signal === undefined ? prev?.signal : init.signal;
      if (signal != null && !(signal instanceof AbortSignal)) throw new TypeError('Expected AbortSignal');
      let referrer = String(init.referrer ?? prev?.referrer ?? 'about:client');
      if (referrer && referrer !== 'about:client') referrer = resolveURL(referrer).href;
      requestData.set(this, {
        url: url.href, method: verb, headers, mode, credentials: choice(init.credentials ?? prev?.credentials ?? 'same-origin', ['omit', 'same-origin', 'include']),
        redirect: choice(init.redirect ?? prev?.redirect ?? 'follow', ['follow', 'error', 'manual']), signal: AbortSignal.any(signal == null ? [] : [signal]),
        referrer, referrerPolicy: String(init.referrerPolicy ?? prev?.referrerPolicy ?? ''), cache: String(init.cache ?? prev?.cache ?? 'default'),
        integrity: String(init.integrity ?? prev?.integrity ?? ''), keepalive, destination: '', duplex: 'half'
      });
      if (streamed) bodies.set(this, streamed);
      else if (data != null) bodies.set(this, loadedBody(data, body instanceof Blob));
      else if (prev && source) bodies.set(this, source.take());
    }
    clone() {
      const request = objectCreate(Request.prototype), state = requestData.get(this);
      requestData.set(request, { ...state, headers: makeHeaders(state.headers, state.mode === 'no-cors' ? 'request-no-cors' : 'request'), signal: AbortSignal.any([state.signal]) });
      bodies.set(request, bodies.get(this)?.clone() ?? null);
      return request;
    }
  }
  for (const key of ['url', 'method', 'headers', 'mode', 'credentials', 'redirect', 'signal', 'referrer', 'referrerPolicy', 'cache', 'integrity', 'keepalive', 'destination', 'duplex']) {
    objectDefineProperty(Request.prototype, key, { __proto__: null, configurable: true, enumerable: true, get() { return requestData.get(this)[key]; } });
  }
  function makeResponse(head, body) { const response = objectCreate(Response.prototype); responseData.set(response, head); bodies.set(response, body); return response; }
  class Response extends BodyMethods {
    constructor(value = null, init = {}) {
      super();
      const status = Math.trunc(Number(init.status ?? 200)), statusText = String(init.statusText ?? '');
      if (!(status >= 200 && status <= 599)) throw new RangeError('Invalid response status');
      if (/[\r\n]|[^\x00-\xff]/.test(statusText)) throw new TypeError('Invalid status text');
      if (value != null && noBodyStatus(status)) throw new TypeError('Response status does not allow a body');
      const headers = makeHeaders(init.headers, 'response');
      if (S.readableState?.(value)) {
        if (value.locked || value._disturbed) throw new TypeError('Body already used');
        bodies.set(this, new StreamBody(value));
      } else {
        const [bytes, type] = bodyInput(value);
        if (type && !headers.has('content-type')) headers.set('content-type', type);
        bodies.set(this, loadedBody(bytes, value instanceof Blob));
      }
      responseData.set(this, { status, statusText, headers, url: '', type: 'default', redirected: false });
    }
    get ok() { return this.status >= 200 && this.status <= 299; }
    clone() {
      const head = responseData.get(this), headers = new Headers(head.headers);
      setGuard(headers, head.type === 'default' ? 'response' : 'immutable');
      return makeResponse({ ...head, headers }, bodies.get(this)?.clone() ?? null);
    }
    static error() { return makeResponse({ status: 0, statusText: '', headers: makeHeaders(null, 'immutable'), url: '', type: 'error', redirected: false }, null); }
    static redirect(url, status = 302) {
      status = Number(status);
      if (![301, 302, 303, 307, 308].includes(status)) throw new RangeError('Invalid redirect status');
      const response = new Response(null, { status, headers: { location: resolveURL(url).href } });
      setGuard(response.headers, 'immutable');
      return response;
    }
    static json(value, init) {
      const content = JSON.stringify(value);
      if (content === undefined) throw new TypeError('Value is not JSON serializable');
      const headers = new Headers(init?.headers);
      if (!headers.has('content-type')) headers.set('content-type', 'application/json');
      return new Response(content, { ...init, headers });
    }
  }
  class StreamBody {
    constructor(stream, owned = false) { this.stream = stream; this.owned = owned; }
    get used() { return !!this.stream._disturbed; }
    asStream() { return this.stream; }
    async consume(expose, signal, limit = Infinity) {
      signal?.throwIfAborted();
      if (this.used || this.stream.locked) throw new TypeError('Body already used');
      const reader = this.stream.getReader(), chunks = [];
      const stop = signal && onAbort(signal, () => promiseCatch(reader.cancel(signal.reason), () => {}));
      let size = 0;
      try {
        while (true) {
          const { value, done } = await reader.read();
          signal?.throwIfAborted();
          if (done) return join(chunks, size);
          if (!(value instanceof Uint8Array)) throw new TypeError('Expected Uint8Array chunks');
          if (size + value.byteLength > limit) throw new TypeError('Request body exceeds 64 MiB');
          if (value.byteLength) {
            arrayPush(chunks, this.owned ? buffer(value) : view(value).slice().buffer);
            size += value.byteLength;
          }
        }
      } catch (error) {
        if (!signal?.aborted) promiseCatch(reader.cancel(error), () => {});
        throw error;
      } finally { stop?.(); reader.releaseLock(); }
    }
    clone() {
      if (this.used || this.stream.locked) throw new TypeError('Body already used');
      const [a, b] = this.stream.tee(); this.stream = a; return new StreamBody(b);
    }
    take() {
      if (this.used || this.stream.locked) throw new TypeError('Body already used');
      return new StreamBody(S.transferBody(this.stream), this.owned);
    }
  }
  for (const key of ['status', 'statusText', 'headers', 'url', 'type', 'redirected']) {
    objectDefineProperty(Response.prototype, key, { __proto__: null, configurable: true, enumerable: true, get() { return responseData.get(this)[key]; } });
  }
  let pendingNet;
  H.net = (id, kind, payload) => {
    const receive = pendingNet?.get(id);
    if (receive) {
      if (kind === 'end' || kind === 'error') pendingNet.delete(id);
      receive(kind, payload);
    }
  };
  function hostRequest(request, body) {
    return { method: request.method, url: request.url, headers: arrayFrom(request.headers).flat(), body,
      mode: request.mode, creds: request.credentials, redirect: request.redirect, referrer: request.referrer === 'about:client' ? n.loc() : request.referrer, keepalive: request.keepalive };
  }
  const networkError = message => new TypeError(String(message || 'Network request failed'));
  async function fetch(input, init) {
    const request = new Request(input, init), source = bodies.get(request), signal = request.signal;
    signal.throwIfAborted();
    const body = source ? await source.consume(false, signal, 64 * 1024 * 1024) : null;
    signal.throwIfAborted();
    return new NativePromise((resolve, reject) => {
      let id, data, headed = false;
      try { id = n.fetch(hostRequest(request, body)); } catch (err) { reject(networkError(err)); return; }
      const cleanup = onAbort(signal, () => {
        pendingNet?.delete(id); n.abort(id);
        if (data) data.finish(signal.reason); else if (!headed) reject(signal.reason);
      });
      (pendingNet ??= new SafeMap()).set(id, (kind, value) => {
        if (kind === 'head') {
          const hidden = value.type === 'opaque' || value.type === 'opaqueredirect';
          headed = true;
          if (!hidden && request.method !== 'HEAD' && !noBodyStatus(value.status)) {
            data = new Body();
            data.stop = () => { pendingNet.delete(id); n.abort(id); cleanup(); };
          }
          resolve(makeResponse({ status: hidden ? 0 : value.status, statusText: hidden ? '' : value.statusText,
            url: hidden ? '' : value.url, headers: responseHeaders(hidden ? [] : value.headers), type: value.type, redirected: !hidden && value.redirected }, data ?? null));
        } else if (kind === 'data') data?.add(value);
        else {
          cleanup();
          if (kind === 'error') {
            const error = networkError(value);
            if (data) data.finish(error); else if (!headed) reject(error);
          } else if (data) data.finish();
          else if (!headed) reject(networkError());
        }
      });
    });
  }
  let timerHandles;
  let timerDepth = 0;
  function timer(callback, delay, args, repeat) {
    if (typeof callback !== 'function') callback = String(callback);
    delay = Math.max(0, Number(delay) | 0);
    let depth = timerDepth + 1, handle;
    function schedule() { return after(depth > 5 ? Math.max(delay, 4) : delay, run); }
    function run() {
      if (!repeat) timerHandles.delete(handle);
      const previous = timerDepth; timerDepth = depth;
      try { if (typeof callback === 'function') reflectApply(callback, g, args); else (0, eval)(callback); }
      catch (err) { reportError(err); }
      finally {
        timerDepth = previous;
        if (repeat && timerHandles.has(handle)) { depth++; timerHandles.set(handle, schedule()); }
      }
    }
    handle = schedule();
    (timerHandles ??= new SafeMap()).set(handle, handle);
    return handle;
  }
  function clearTimer(id) {
    id = Number(id);
    if (timerHandles?.has(id)) { cancel(timerHandles.get(id)); timerHandles.delete(id); }
  }

  const transferList = options => {
    const list = arrayIsArray(options) ? options : options?.transfer;
    return list == null ? [] : arrayFrom(list);
  };
  function loadMessages() { S.loadLazy('messaging'); return S.messageTransfer; }
  function structuredClone(value, options) { return loadMessages().structuredClone(value, options); }
  S.preparePost = (value, list) => loadMessages().preparePost(value, list);
  S.receivePost = (decoded, ids, source) => ids?.length ? loadMessages().receivePost(decoded, ids, source) : { data: decoded, ports: [] };
  const languages = objectFreeze(['en-US', 'en']);
  const navigator = {
    get userAgent() { return n.userAgent(); }, get appVersion() { return this.userAgent.replace(/^Mozilla\//, ''); }, get appName() { return 'Netscape'; },
    get language() { return 'en-US'; }, get languages() { return languages; }, get onLine() { return true; }, get webdriver() { return true; },
    get hardwareConcurrency() { return 1; }, get platform() { return /Macintosh/.test(this.userAgent) ? 'MacIntel' : 'Linux x86_64'; }
  };
  let storageAPI;
  function storage() {
    if (storageAPI) return storageAPI;
    const storageAreas = new SafeWeakMap();
    const storageKey = {};
    function callStorage(area, op, key = '', value = '') {
      try { return n.store(area, op, key, value); }
      catch (error) {
        const name = error?.name;
        if (name === 'SecurityError' || name === 'QuotaExceededError') throw fail(name, error.message);
        throw error;
      }
    }
    class Storage {
      constructor(key, area) { if (key !== storageKey) throw new TypeError('Illegal constructor'); storageAreas.set(this, area); }
      get length() { return callStorage(storageAreas.get(this), 'keys').length; }
      key(index) { return callStorage(storageAreas.get(this), 'keys')[Number(index) >>> 0] ?? null; }
      getItem(key) { return callStorage(storageAreas.get(this), 'get', String(key)) ?? null; }
      setItem(key, value) { callStorage(storageAreas.get(this), 'set', String(key), String(value)); }
      removeItem(key) { callStorage(storageAreas.get(this), 'del', String(key)); }
      clear() { callStorage(storageAreas.get(this), 'clear'); }
    }
    const storageTraps = {
      get(target, key, self) { return typeof key === 'string' && !(key in target) ? target.getItem(key) ?? undefined : reflectGet(target, key, self); },
      set(target, key, value, self) { if (typeof key !== 'string') return reflectSet(target, key, value, self); target.setItem(key, value); return true; },
      deleteProperty(target, key) { if (typeof key !== 'string') return reflectDeleteProperty(target, key); target.removeItem(key); return true; },
      has(target, key) { return key in target || typeof key === 'string' && target.getItem(key) !== null; },
      ownKeys(target) { return reflectOwnKeys(target).concat(arrayFilter(callStorage(storageAreas.get(target), 'keys'), key => !(key in target))); },
      getOwnPropertyDescriptor(target, key) {
        if (typeof key !== 'string' || key in target) return Reflect.getOwnPropertyDescriptor(target, key);
        const value = target.getItem(key);
        return value === null ? undefined : { value, configurable: true, writable: true, enumerable: true };
      },
      defineProperty(target, key, desc) {
        if (typeof key !== 'string') return Reflect.defineProperty(target, key, desc);
        if (desc.configurable === false || !own(desc, 'value')) return false;
        target.setItem(key, desc.value); return true;
      },
      preventExtensions() { return false; }
    };
    function createStorage(area) {
      callStorage(area, 'access');
      const storage = new Storage(storageKey, area), proxy = new NativeProxy(storage, storageTraps);
      storageAreas.set(proxy, area); return proxy;
    }
    objectDefineProperty(Storage.prototype, Symbol.toStringTag, { __proto__: null, value: 'Storage', configurable: true });
    return storageAPI = { Storage, createStorage };
  }
  function installWindow() {
    function go(url, replace) { n.nav(resolveURL(url).href, { replace, method: 'GET', body: null, contentType: '', target: '_self' }); }
    const location = {
      assign(url) { go(url, false); }, replace(url) { go(url, true); }, reload() { n.reload(); }, toString() { return n.loc(); }
    };
    for (const [i, part] of urlParts.entries()) {
      if (part === 'username' || part === 'password') continue;
      objectDefineProperty(location, part, { __proto__: null, configurable: false, enumerable: true,
        get() { return i === 0 ? n.loc() : i === 10 ? n.origin() : n.url(n.loc(), '')?.[i] ?? ''; },
        set: i === 10 ? undefined : function (value) {
          if (i === 0) go(value, false);
          else { const parts = n.urlSet(n.loc(), part, text(value)); if (parts) go(parts[0], false); }
        }
      });
    }
    objectDefineProperty(location, 'ancestorOrigins', { __proto__: null, value: objectFreeze({ length: 0, item: () => null, contains: () => false, [Symbol.iterator]: function* () {} }) });
    objectDefineProperty(g, 'location', { __proto__: null, configurable: false, enumerable: true, get: () => location, set: value => go(value, false) });
    function historyWrite(state, url, replace) {
      const copy = structuredClone(state);
      const json = JSON.stringify(copy) ?? 'null';
      const target = url == null || url === '' ? null : resolveURL(url);
      if (target && target.origin !== n.origin()) throw fail('SecurityError', 'History URL has a different origin');
      n.histPush(json, target?.href ?? null, replace);
    }
    const history = {
      get length() { return n.histLen(); }, get state() { return n.histState(); }, scrollRestoration: 'auto',
      go(delta = 0) { delta = Number(delta) | 0; if (delta) n.histGo(delta); else n.reload(); },
      back() { n.histGo(-1); }, forward() { n.histGo(1); },
      pushState(state, unused, url) { historyWrite(state, url, false); }, replaceState(state, unused, url) { historyWrite(state, url, true); }
    };
    let clipboardText = '';
    const clipboard = { async readText() { return clipboardText; }, async writeText(value) { clipboardText = text(value); } };
    const permissions = { async query(descriptor) {
      if (typeof descriptor?.name !== 'string') throw new TypeError('Missing permission name');
      const status = new EventTarget();
      objectDefineProperty(status, 'state', { __proto__: null, value: /^clipboard-(read|write)$/.test(descriptor.name) ? 'granted' : 'denied' });
      defHandler(status, ['change']);
      return status;
    } };
    objectAssign(navigator, { maxTouchPoints: 0, clipboard, permissions,
      sendBeacon(url, data = null) {
        const target = resolveURL(url);
        if (!/^https?:$/.test(target.protocol)) throw new TypeError('Unsupported beacon URL');
        const [body, type] = bodyInput(data);
        if (body && body.byteLength > 65536) return false;
        const headers = type ? ['content-type', type] : [];
        const mode = !type || /^(?:application\/x-www-form-urlencoded|multipart\/form-data|text\/plain)(?:;|$)/i.test(type) ? 'no-cors' : 'cors';
        try { n.fetch({ method: 'POST', url: target.href, headers, body, mode, creds: 'include', redirect: 'follow', referrer: n.loc(), keepalive: true }); return true; }
        catch (_) { return false; }
      }
    });
    g.history = history;
    exposeLazy('Storage', () => storage().Storage);
    exposeLazy('localStorage', () => storage().createStorage('local'));
    exposeLazy('sessionStorage', () => storage().createStorage('session'));
    exposeLazy('CSS', createCSS);
  }
  function installWorker() {
    const globals = S.worker;
    const address = new URL(n.loc()), location = { toString() { return address.href; } };
    for (const part of ['href', 'origin', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash']) {
      objectDefineProperty(location, part, { __proto__: null, value: address[part], enumerable: true });
    }
    objectAssign(g, {
      self: g, name: globals.name, location,
      setTimeout(callback, delay, ...args) { return timer(callback, delay, args, false); },
      setInterval(callback, delay, ...args) { return timer(callback, delay, args, true); },
      clearTimeout: clearTimer, clearInterval: clearTimer,
      postMessage(value, options) {
        if (arguments.length === 0) throw new TypeError('A message is required');
        const transfer = transferList(options);
        if (!transfer.length) n.workerSend(value);
        else {
          const pending = S.preparePost(value, transfer);
          pending.commit(n.workerSend(pending.data, pending.ids));
        }
      },
      importScripts(...urls) {
        if (globals.type === 'module') throw new TypeError('importScripts is unavailable in module workers');
        n.workerImport(arrayMap(urls, url => new URL(url, address).href));
      },
      close() { n.workerClose(); }
    });
    defHandler(g, ['message', 'messageerror', 'error']);
    H.workerMessage = (wire, ids, frame) => {
      let message;
      try { message = S.receivePost(n.messageValue(wire), ids, frame); }
      catch (_) { emit(g, 'messageerror', { origin: '', ports: [] }); return; }
      emit(g, 'message', { data: message.data, origin: '', ports: message.ports });
    };
    H.workerError = (message, filename, lineno) => dispatch(g, makeEvent('error',
      { cancelable: true, message, filename, lineno, colno: 0, error: null }, g.ErrorEvent));
  }

  function preview(value) {
    if (typeof value === 'string') return value.slice(0, 512);
    if (typeof value === 'bigint') return String(value) + 'n';
    if (typeof value === 'function') return '[Function' + (value.name ? ' ' + value.name : '') + ']';
    if (!value || typeof value !== 'object') return String(value);
    if (value instanceof Error) return String(value).slice(0, 512);
    const array = arrayIsArray(value), fields = [];
    for (const key of objectKeys(value).slice(0, 8)) {
      const desc = objectGetOwnPropertyDescriptor(value, key);
      if (!desc) continue;
      const item = desc.value;
      const display = !own(desc, 'value') ? '[Getter]' : typeof item === 'string' ? JSON.stringify(item.slice(0, 64)) : item && typeof item === 'object' ? arrayIsArray(item) ? '[Array]' : '[Object]' : String(item);
      arrayPush(fields, (array ? '' : key.slice(0, 64) + ': ') + display);
    }
    return ((array ? '[' : '{') + fields.join(', ') + (array ? ']' : '}')).slice(0, 512);
  }
  function log(level, args) {
    const values = [];
    for (const arg of args.slice(0, 16)) { try { arrayPush(values, preview(arg)); } catch (_) { arrayPush(values, '[Unprintable]'); } }
    n.log(level, values.join(' ').slice(0, 2048));
  }
  function createConsole() {
    const console = objectCreate(null);
    for (const level of ['log', 'info', 'warn', 'error', 'debug', 'trace']) console[level] = (...args) => log(level, args);
    for (const name of ['dir', 'dirxml', 'table', 'group', 'groupCollapsed']) console[name] = console.log;
    console.assert = (condition, ...args) => { if (!condition) log('error', ['Assertion failed', ...args]); };
    console.groupEnd = console.clear = () => {};
    const consoleTimers = new SafeMap(), consoleCounts = new SafeMap();
    console.time = (label = 'default') => { label = String(label); if (!consoleTimers.has(label)) consoleTimers.set(label, n.now()); };
    console.timeLog = (label = 'default', ...args) => { label = String(label); if (consoleTimers.has(label)) log('log', [label + ': ' + (n.now() - consoleTimers.get(label)).toFixed(3) + ' ms', ...args]); };
    console.timeEnd = (label = 'default') => { console.timeLog(label); consoleTimers.delete(String(label)); };
    console.count = (label = 'default') => { label = String(label); const count = (consoleCounts.get(label) || 0) + 1; consoleCounts.set(label, count); log('log', [label + ': ' + count]); };
    console.countReset = (label = 'default') => { consoleCounts.delete(String(label)); };
    return objectSetPrototypeOf(console, Object.prototype);
  }

  function createCSS() { return {
    escape(value) {
      value = String(value);
      let output = '';
      for (let i = 0; i < value.length; i++) {
        const c = value.charCodeAt(i), char = value[i];
        if (!c) output += '\ufffd';
        else if (c <= 31 || c === 127 || c >= 48 && c <= 57 && (!i || i === 1 && value[0] === '-')) output += '\\' + c.toString(16) + ' ';
        else if (!i && char === '-' && value.length === 1) output += '\\-';
        else if (c >= 128 || char === '-' || char === '_' || /[a-z0-9]/i.test(char)) output += char;
        else output += '\\' + char;
      }
      return output;
    },
    supports(property, value) {
      if (value !== undefined) return supportsDeclaration(String(property), String(value));
      const input = String(property).replace(/\/\*[\s\S]*?\*\//g, ' ').trim();
      const declaration = /^([\w-]+)\s*:([\s\S]+)$/.exec(input);
      return declaration ? supportsDeclaration(declaration[1], declaration[2]) : supportsCondition(input);
    }
  }; }
  function supportsCondition(input) {
    const pairs = new SafeMap(), parentheses = [];
    let quote = '', escaped = false;
    for (let i = 0; i < input.length; i++) {
      const ch = input[i];
      if (escaped) { escaped = false; continue; }
      if (ch === '\\') { escaped = true; continue; }
      if (quote) { if (ch === quote) quote = ''; continue; }
      if (ch === '"' || ch === "'") quote = ch;
      else if (ch === '(') arrayPush(parentheses, i);
      else if (ch === ')') { if (!parentheses.length) return false; pairs.set(arrayPop(parentheses), i); }
    }
    if (quote || parentheses.length) return false;
    const stack = [{ start: 0, end: input.length }], results = [];
    while (stack.length) {
      const frame = arrayPop(stack);
      if (frame.count) {
        const values = arraySplice(results, results.length - frame.count);
        arrayPush(results, frame.op === 'not' ? !values[0] : frame.op === 'or' ? arraySome(values, Boolean) : arrayEvery(values, Boolean));
        continue;
      }
      let { start, end } = frame;
      while (start < end && /\s/.test(input[start])) start++;
      while (end > start && /\s/.test(input[end - 1])) end--;
      if (input.slice(start, start + 9) === 'selector(' && pairs.get(start + 8) === end - 1) {
        try { n.qs(n.doc(), input.slice(start + 9, end - 1)); arrayPush(results, true); } catch (_) { arrayPush(results, false); }
        continue;
      }
      if (/^not\s/i.test(input.slice(start, start + 4))) {
        let next = start + 4;
        while (next < end && /\s/.test(input[next])) next++;
        if (!pairs.has(next) && input.slice(next, next + 9) !== 'selector(') arrayPush(results, false);
        else arrayPush(stack, { op: 'not', count: 1 }, { start: next, end });
        continue;
      }
      if (pairs.get(start) === end - 1) {
        start++; end--;
        while (start < end && /\s/.test(input[start])) start++;
        let i = start;
        while (i < end && /[\w-]/.test(input[i])) i++;
        const key = input.slice(start, i);
        while (i < end && /\s/.test(input[i])) i++;
        if (key && input[i] === ':') arrayPush(results, supportsDeclaration(key, input.slice(i + 1, end)));
        else arrayPush(stack, { start, end });
        continue;
      }
      const conditions = [];
      let cursor = start, op = '', malformed = false;
      while (cursor < end) {
        while (cursor < end && /\s/.test(input[cursor])) cursor++;
        const first = cursor;
        if (input.slice(cursor, cursor + 9) === 'selector(') cursor += 8;
        if (!pairs.has(cursor) || pairs.get(cursor) >= end) { malformed = true; break; }
        cursor = pairs.get(cursor) + 1;
        arrayPush(conditions, { start: first, end: cursor });
        while (cursor < end && /\s/.test(input[cursor])) cursor++;
        if (cursor === end) break;
        const operator = /^[a-z]+/i.exec(input.slice(cursor, cursor + 4))?.[0].toLowerCase();
        if (operator !== 'and' && operator !== 'or' || op && op !== operator || !/\s/.test(input[cursor + operator.length] || '')) { malformed = true; break; }
        op = operator; cursor += operator.length;
      }
      if (malformed || !op || conditions.length < 2) arrayPush(results, false);
      else { arrayPush(stack, { op, count: conditions.length }); for (const condition of conditions) arrayPush(stack, condition); }
    }
    return results[0] === true;
  }
  function supportsDeclaration(key, value) {
    key = key.trim().toLowerCase(); value = value.trim().toLowerCase();
    if (!value || /[{};]/.test(value)) return false;
    if (key.startsWith('--')) return key.length > 2;
    const known = /^(?:display|position|visibility|content-visibility|opacity|(?:min-|max-)?(?:width|height)|top|right|bottom|left|(?:margin|padding|border)(?:-[\w-]+)?|overflow(?:-[xy])?|clip(?:-path)?|white-space|text-transform|content|z-index|pointer-events|color|background(?:-[\w-]+)?|font(?:-[\w-]+)?|line-height|text-(?:align|decoration|overflow|wrap)|(?:align|justify|place)-(?:items|content|self)|flex(?:-[\w-]+)?|grid(?:-[\w-]+)?|(?:row-|column-)?gap|transform(?:-[\w-]+)?|animation(?:-[\w-]+)?|transition(?:-[\w-]+)?|box-(?:sizing|shadow)|cursor|appearance|user-select|object-fit|aspect-ratio)$/;
    if (!known.test(key)) return false;
    if (/^(?:inherit|initial|unset|revert(?:-layer)?|var\(.+\))$/.test(value)) return true;
    switch (key) {
      case 'display': return /^(?:none|contents|block|inline|inline-block|flow-root|flex|inline-flex|grid|inline-grid|list-item|table(?:-[\w-]+)?|ruby(?:-[\w-]+)?|inherit|initial|unset|revert)(?: (?:flow|flow-root|flex|grid|table|ruby|list-item))*$/.test(value);
      case 'position': return /^(?:static|relative|absolute|fixed|sticky|inherit|initial|unset|revert)$/.test(value);
      case 'visibility': return /^(?:visible|hidden|collapse|inherit|initial|unset|revert)$/.test(value);
      case 'content-visibility': return /^(?:visible|auto|hidden|inherit|initial|unset|revert)$/.test(value);
      case 'opacity': return /^(?:[-+]?(?:\d+(?:\.\d*)?|\.\d+)%?|calc\(.+\))$/.test(value);
      case 'overflow': case 'overflow-x': case 'overflow-y':
        return /^(?:visible|hidden|clip|scroll|auto)(?: (?:visible|hidden|clip|scroll|auto))?$/.test(value);
      case 'pointer-events':
        return /^(?:auto|none|visiblepainted|visiblefill|visiblestroke|visible|painted|fill|stroke|bounding-box|all)$/.test(value);
      case 'color': case 'background-color':
        return /^(?:#[a-f\d]{3,4}|#[a-f\d]{6}|#[a-f\d]{8}|(?:rgb|rgba|hsl|hsla|hwb|lab|lch|oklab|oklch|color|color-mix|light-dark)\(.+\)|transparent|currentcolor|black|white|red|green|blue|gray|grey|orange|yellow|purple|rebeccapurple|pink|brown|cyan|magenta|lime|teal|navy|silver|gold|olive|maroon|aqua|fuchsia)$/.test(value);
      default: return !/^invalid(?:[- ]|$)/.test(value);
    }
  }
  for (const ctor of [FormDataEvent, AbortController, AbortSignal, URL, URLSearchParams, Blob, File,
    FormData, Headers, Request, Response]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: ctor.name, configurable: true });
  }
  objectAssign(g, { FormDataEvent, atob, btoa, AbortController, AbortSignal, URL, URLSearchParams, Blob, File,
    FormData, Headers, Request, Response, fetch, navigator, structuredClone, queueMicrotask, reportError });
  exposeLazy('console', createConsole);
  exposeLazy('TextEncoder', textEncoder);
  exposeLazy('TextDecoder', textDecoder);
  S.web = { __proto__: null, fail, emit, own, text, encode, isBuffer, view, buffer, join, latin1, decodeUTF8, blobBuffer, blobFromBuffer, constants, resolveURL,
    bodyInput, tokenPattern, makeHeaders, responseHeaders, charsetOf, method, get pendingNet() { return pendingNet ??= new SafeMap(); }, hostRequest,
    abortReason, queueMicrotask, textEncoder, textDecoder, makeAbortController: () => new AbortController(),
    transferList, loadStreams, Blob, File,
    arrayBufferSlice: ArrayBuffer.prototype.slice, arrayBufferTransfer: ArrayBuffer.prototype.transfer };
  function loadStreams() { S.loadLazy('streams'); return S.streamProxy; }
  function makeReadable(source) { S.loadLazy('streams'); return S.makeReadable(source); }
  S.lazy(['ReadableStream', 'ReadableStreamDefaultReader', 'ReadableStreamDefaultController', 'ReadableByteStreamController', 'WritableStream', 'WritableStreamDefaultWriter', 'WritableStreamDefaultController', 'TransformStream', 'TransformStreamDefaultController', 'TextEncoderStream', 'TextDecoderStream', 'CompressionStream', 'DecompressionStream', 'ByteLengthQueuingStrategy', 'CountQueuingStrategy'], 'streams');
  S.lazy(['CloseEvent', 'XMLHttpRequest', 'XMLHttpRequestUpload', 'WebSocket', 'EventSource'], 'transport');
  S.lazy(['MessageChannel', 'MessagePort', 'BroadcastChannel'], 'messaging');
  S.lazy(['performance', 'Performance', 'PerformanceEntry', 'PerformanceMark', 'PerformanceMeasure', 'PerformanceResourceTiming',
    'PerformanceObserver', ...(S.worker ? [] : ['PerformanceNavigationTiming', 'PerformanceTiming'])], 'performance');
  S.lazy(['FileReader', 'CryptoKey', 'crypto', ...(S.worker ? [] : ['Notification'])], 'extras');
  S.lazy(['Intl'], 'intl');
  S.lazy(['indexedDB', 'IDBFactory', 'IDBDatabase', 'IDBTransaction', 'IDBObjectStore', 'IDBIndex', 'IDBRequest', 'IDBOpenDBRequest', 'IDBCursor', 'IDBCursorWithValue', 'IDBKeyRange', 'IDBVersionChangeEvent'], 'idb');
  S.lazy(['CanvasRenderingContext2D', 'OffscreenCanvasRenderingContext2D', 'CanvasGradient', 'CanvasPattern', 'Path2D', 'OffscreenCanvas', 'ImageData'], 'canvas');
  S.lazy(['Worker'], 'worker');
  function deferMethods(proto, names, key) {
    const load = objectGetOwnPropertyDescriptor(g, key).get;
    for (const name of names) objectDefineProperty(proto, name, { __proto__: null, configurable: true, writable: true,
      value: function (...args) { functionCall(load, g); return reflectApply(proto[name], this, args); }
    });
  }
  if (S.worker) installWorker();
  else {
    installWindow();
    if (g.HTMLCanvasElement) deferMethods(g.HTMLCanvasElement.prototype, ['getContext', 'toDataURL', 'toBlob', 'transferControlToOffscreen'], 'CanvasRenderingContext2D');
  }
  deferMethods(Number.prototype, ['toLocaleString'], 'Intl');
  deferMethods(Date.prototype, ['toLocaleString', 'toLocaleDateString', 'toLocaleTimeString'], 'Intl');
  deferMethods(String.prototype, ['localeCompare'], 'Intl');
})
