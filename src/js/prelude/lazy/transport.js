(function (n, g, S) {
  'use strict';
  const {
    SafeMap, SafeSet, arrayFrom, arrayPush, arraySome, objectDefineProperties, objectDefineProperty
  } = S.primordials;
  const { Event, EventTarget, defHandler, after, cancel, macro, H } = S;
  const { fail, emit, text, encode, isBuffer, view, buffer, join, decodeUTF8, blobBuffer, blobFromBuffer, constants, resolveURL, bodyInput, tokenPattern, makeHeaders, responseHeaders, charsetOf, method, pendingNet, hostRequest } = S.web;
  const { Blob, TextDecoder, URL } = g;
  class CloseEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      objectDefineProperties(this, { code: { value: Number(init.code ?? 0) & 65535, enumerable: true },
        reason: { value: String(init.reason ?? ''), enumerable: true }, wasClean: { value: !!init.wasClean, enumerable: true } });
    }
  }
  class XMLHttpRequestUpload extends EventTarget {}
  const progressEvents = ['loadstart', 'progress', 'abort', 'error', 'load', 'timeout', 'loadend'];
  defHandler(XMLHttpRequestUpload.prototype, progressEvents);
  class XMLHttpRequest extends EventTarget {
    #state = 0; #id; #generation = 0; #timer; #sending = false; #async = true; #request; #head; #loaded = 0; #total = null;
    #data = []; #value; #parsed = false; #type = ''; #timeout = 0; #credentials = false; #mime = ''; #upload = new XMLHttpRequestUpload();
    #textDecoder; #uploadState;
    get readyState() { return this.#state; }
    get upload() { return this.#upload; }
    get responseURL() { return this.#head?.url || ''; }
    get status() { return this.#head?.status || 0; }
    get statusText() { return this.#head?.statusText || ''; }
    get timeout() { return this.#timeout; }
    set timeout(value) { if (!this.#async) throw fail('InvalidAccessError'); this.#timeout = Number(value) >>> 0; }
    get withCredentials() { return this.#credentials; }
    set withCredentials(value) {
      if (this.#state > 1 || this.#sending) throw fail('InvalidStateError');
      this.#credentials = !!value;
    }
    get responseType() { return this.#type; }
    set responseType(value) {
      if (this.#state >= 3) throw fail('InvalidStateError');
      if (!this.#async) throw fail('InvalidAccessError');
      value = String(value);
      if (['', 'text', 'arraybuffer', 'blob', 'document', 'json'].includes(value)) this.#type = value;
    }
    #decoder() {
      let a, b, c, i = 0;
      find: for (const part of this.#data) for (const byte of new Uint8Array(part)) {
        if (i++ === 0) a = byte;
        else if (i === 2) b = byte;
        else { c = byte; break find; }
      }
      if (a === 0xfe && b === 0xff) return new TextDecoder('utf-16be');
      if (a === 0xff && b === 0xfe) return new TextDecoder('utf-16le');
      if (a === 0xef && b === 0xbb && c === 0xbf) return new TextDecoder();
      if (this.#state !== 4 && (a === undefined || (a === 0xfe || a === 0xff) && b === undefined || a === 0xef && (b === undefined || b === 0xbb && c === undefined))) return null;
      const label = charsetOf(this.#mime || this.getResponseHeader('content-type'));
      try { return new TextDecoder(label); } catch (_) { return new TextDecoder(); }
    }
    get responseText() {
      if (this.#type && this.#type !== 'text') throw fail('InvalidStateError');
      if (this.#state < 3 || !this.#head) return '';
      if (this.#state === 4 && this.#parsed) return this.#value;
      this.#textDecoder ??= this.#decoder();
      if (!this.#textDecoder) return '';
      let value = this.#value ?? '';
      for (const chunk of this.#data) value += this.#textDecoder.decode(chunk, { stream: true });
      this.#data.length = 0;
      if (this.#state === 4) { value += this.#textDecoder.decode(); this.#parsed = true; }
      return this.#value = value;
    }
    get response() {
      if (!this.#type || this.#type === 'text') return this.responseText;
      if (this.#state !== 4 || !this.#head) return null;
      if (this.#parsed) return this.#value;
      this.#parsed = true;
      const bytes = join(this.#data, this.#loaded), decoder = this.#type === 'document' ? this.#decoder() : null;
      this.#data.length = 0;
      const type = this.#mime || this.getResponseHeader('content-type') || '';
      switch (this.#type) {
        case 'arraybuffer': return this.#value = bytes;
        case 'blob': return this.#value = blobFromBuffer(bytes, type);
        case 'json': try { return this.#value = JSON.parse(decodeUTF8(bytes)); } catch (_) { return this.#value = null; }
        case 'document': return this.#value = this.#document(decoder.decode(bytes), type, true);
      }
      return null;
    }
    #document(source, type, html) {
      type = type.split(';', 1)[0].trim().toLowerCase() || 'text/xml';
      if (type !== 'text/xml' && type !== 'application/xml' && !type.endsWith('+xml') && !(html && type === 'text/html')) return null;
      try { return S.wrap(n.parseDoc(source, type)); } catch (_) { return null; }
    }
    get responseXML() {
      if (this.#type && this.#type !== 'document') throw fail('InvalidStateError');
      if (this.#type === 'document') return this.response;
      if (this.#state !== 4 || !this.#head) return null;
      return this.#document(this.responseText, this.#mime || this.getResponseHeader('content-type') || '', false);
    }
    #setState(value) { this.#state = value; emit(this, 'readystatechange'); }
    #clear() {
      if (this.#timer !== undefined) { cancel(this.#timer); this.#timer = undefined; }
      if (this.#id !== undefined) { pendingNet.delete(this.#id); n.abort(this.#id); this.#id = undefined; }
      this.#sending = false; this.#generation++;
    }
    open(verb, input, async = true, username, password) {
      verb = method(verb);
      const url = resolveURL(input);
      if (username != null) url.username = username;
      if (password != null) url.password = password;
      url.hash = '';
      async = !!async;
      if (!async && (this.#type || this.#timeout)) throw fail('InvalidAccessError');
      this.#clear(); this.#async = async; this.#request = { method: verb, url: url.href, headers: makeHeaders(null, 'request'), mode: 'cors', redirect: 'follow', referrer: 'about:client', keepalive: false };
      this.#head = null; this.#resetBody(); this.#mime = ''; this.#uploadState = undefined;
      if (this.#state !== 1) this.#setState(1);
    }
    #resetBody() { this.#data.length = 0; this.#value = undefined; this.#parsed = false; this.#loaded = 0; this.#total = null; this.#textDecoder = undefined; }
    setRequestHeader(name, value) {
      if (this.#state !== 1 || this.#sending) throw fail('InvalidStateError');
      this.#request.headers.append(name, value);
    }
    getResponseHeader(name) { return this.#head?.headers.get(name) ?? null; }
    getAllResponseHeaders() {
      let result = '';
      if (this.#head) for (const [key, value] of this.#head.headers) result += key + ': ' + value + '\r\n';
      return result;
    }
    overrideMimeType(value) {
      if (this.#state >= 3) throw fail('InvalidStateError');
      this.#mime = String(value);
    }
    #progress() { return { loaded: this.#loaded, total: this.#total ?? 0, lengthComputable: this.#total !== null }; }
    #done(event, upload) {
      this.#id = undefined;
      this.#clear();
      const generation = this.#generation;
      const progress = this.#progress();
      this.#setState(4);
      if (generation !== this.#generation) return;
      if (upload) {
        emit(this.#upload, event, upload);
        if (generation !== this.#generation) return;
        emit(this.#upload, 'loadend', upload);
        if (generation !== this.#generation) return;
      }
      emit(this, event, progress);
      if (generation === this.#generation) emit(this, 'loadend', progress);
    }
    #error(event) {
      const upload = this.#uploadState;
      this.#uploadState = undefined; this.#head = null; this.#resetBody(); this.#done(event, upload);
    }
    abort() {
      if (this.#sending) {
        this.#clear();
        const generation = this.#generation + 1;
        this.#error('abort');
        if (generation === this.#generation) this.#state = 0;
      } else if (this.#state === 4) { this.#head = null; this.#resetBody(); this.#state = 0; }
    }
    send(value = null) {
      if (this.#state !== 1 || this.#sending) throw fail('InvalidStateError');
      const request = this.#request, [body, type] = bodyInput(request.method === 'GET' || request.method === 'HEAD' ? null : value);
      if (type && !request.headers.has('content-type')) request.headers.set('content-type', type);
      request.credentials = this.#credentials ? 'include' : 'same-origin';
      this.#sending = true;
      const generation = this.#generation;
      const setHead = head => {
        const headers = responseHeaders(head.headers);
        const length = headers.get('content-length');
        this.#total = length !== null && /^\d+$/.test(length) ? Number(length) : null;
        this.#head = { ...head, headers };
      };
      if (!this.#async) {
        let response;
        try { response = n.syncFetch(hostRequest(request, body)); }
        catch (err) { this.#clear(); this.#state = 4; throw fail('NetworkError', String(err)); }
        setHead(response);
        if (response.body) { arrayPush(this.#data, response.body); this.#loaded = response.body.byteLength; }
        this.#done('load');
        return;
      }
      emit(this, 'loadstart', this.#progress());
      if (generation !== this.#generation) return;
      const upload = this.#uploadState = body !== null ? { loaded: 0, total: body.byteLength, lengthComputable: true } : null;
      if (upload) emit(this.#upload, 'loadstart', upload);
      if (generation !== this.#generation) return;
      try { this.#id = n.fetch(hostRequest(request, body)); }
      catch (_) { this.#error('error'); return; }
      const id = this.#id;
      if (this.#timeout) this.#timer = after(this.#timeout, () => { this.#clear(); this.#error('timeout'); });
      pendingNet.set(id, (kind, chunk) => {
        if (kind === 'head') {
          if (this.#uploadState) {
            this.#uploadState = undefined; upload.loaded = upload.total;
            for (const event of ['progress', 'load', 'loadend']) {
              emit(this.#upload, event, upload); if (generation !== this.#generation) return;
            }
          }
          setHead(chunk); this.#setState(2);
        } else if (kind === 'data') {
          this.#loaded += chunk.byteLength; arrayPush(this.#data, chunk);
          this.#setState(3);
          if (generation === this.#generation) emit(this, 'progress', this.#progress());
        } else if (kind === 'end') this.#done('load');
        else this.#error('error');
      });
    }
  }
  constants(XMLHttpRequest, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
  defHandler(XMLHttpRequest.prototype, ['readystatechange', ...progressEvents]);

  const sockets = new SafeMap();
  let wsEvent;
  H.ws = (id, kind, value) => { const socket = sockets.get(id); if (socket) wsEvent(socket, kind, value); };
  class WebSocket extends EventTarget {
    #id; #url; #state = 0; #protocol = ''; #binary = 'blob';
    constructor(input, protocols = []) {
      super();
      const url = resolveURL(input);
      if (url.protocol === 'http:' || url.protocol === 'https:') url.protocol = url.protocol === 'http:' ? 'ws:' : 'wss:';
      if (url.protocol !== 'ws:' && url.protocol !== 'wss:' || url.href.includes('#') || url.username || url.password) throw fail('SyntaxError', 'Invalid WebSocket URL');
      protocols = typeof protocols === 'string' ? [protocols] : arrayFrom(protocols, String);
      if (arraySome(protocols, value => !tokenPattern.test(value)) || new SafeSet(protocols).size !== protocols.length) throw fail('SyntaxError', 'Invalid WebSocket protocol');
      this.#url = url.href;
      this.#id = n.wsOpen(this.#url, protocols);
      sockets.set(this.#id, this);
    }
    get url() { return this.#url; }
    get protocol() { return this.#protocol; }
    get extensions() { return ''; }
    get readyState() { return this.#state; }
    get bufferedAmount() { return 0; }
    get binaryType() { return this.#binary; }
    set binaryType(value) { if (value === 'blob' || value === 'arraybuffer') this.#binary = value; }
    send(value) {
      if (!this.#state) throw fail('InvalidStateError', 'WebSocket is connecting');
      if (this.#state !== 1) return;
      n.wsSend(this.#id, value instanceof Blob ? blobBuffer(value) : isBuffer(value) || ArrayBuffer.isView(value) ? buffer(value) : text(value));
    }
    close(code, reason = '') {
      if (code !== undefined) {
        code = Number(code);
        if (code !== 1000 && !(code >= 3000 && code <= 4999 && Number.isInteger(code))) throw fail('InvalidAccessError', 'Invalid close code');
      }
      reason = text(reason);
      if (encode(reason).byteLength > 123) throw fail('SyntaxError', 'Close reason is too long');
      if (this.#state >= 2) return;
      this.#state = 2; n.wsClose(this.#id, code ?? 1000, reason);
    }
    static {
      wsEvent = (socket, kind, value) => {
        if (kind === 'open' && socket.#state === 0) { socket.#state = 1; socket.#protocol = value?.protocol || ''; emit(socket, 'open'); }
        else if (kind === 'close') {
          socket.#state = 3; sockets.delete(socket.#id);
          emit(socket, 'close', { code: value?.code ?? 1006, reason: value?.reason ?? '', wasClean: !!value?.clean });
        } else if (kind === 'error') emit(socket, 'error');
        else if ((kind === 'text' || kind === 'binary') && socket.#state === 1) {
          emit(socket, 'message', { data: kind === 'binary' && socket.#binary === 'blob' ? blobFromBuffer(value, '') : value, origin: new URL(socket.#url).origin });
        }
      };
    }
  }
  constants(WebSocket, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
  defHandler(WebSocket.prototype, ['open', 'message', 'close', 'error']);

  class EventSource extends EventTarget {
    #id; #timer; #state = 0; #url; #credentials; #retry = 3000; #last = '';
    constructor(input, options = {}) { super(); this.#url = resolveURL(input).href; this.#credentials = !!options.withCredentials; this.#connect(); }
    get url() { return this.#url; }
    get readyState() { return this.#state; }
    get withCredentials() { return this.#credentials; }
    close() {
      this.#state = 2;
      if (this.#timer !== undefined) { cancel(this.#timer); this.#timer = undefined; }
      if (this.#id !== undefined) { pendingNet.delete(this.#id); n.abort(this.#id); this.#id = undefined; }
    }
    #retryLater() {
      if (this.#state === 2) return;
      this.#state = 0;
      emit(this, 'error');
      if (this.#state !== 2) this.#timer = after(this.#retry, () => { this.#timer = undefined; this.#connect(); });
    }
    #connect() {
      const headers = ['accept', 'text/event-stream', 'cache-control', 'no-cache'];
      if (this.#last) arrayPush(headers, 'last-event-id', this.#last);
      try {
        this.#id = n.fetch({ method: 'GET', url: this.#url, headers, body: null, mode: 'cors', creds: this.#credentials ? 'include' : 'same-origin', redirect: 'follow', referrer: n.loc(), keepalive: false });
      } catch (_) { this.#timer = macro(() => this.#retryLater()); return; }
      const decoder = new TextDecoder();
      let rest = '', data = [], eventType = '', eventId = this.#last, origin = '', skipLF = false;
      const line = value => {
        if (!value) {
          this.#last = eventId;
          if (data.length) emit(this, eventType || 'message', { data: data.join('\n'), origin, lastEventId: this.#last });
          data = []; eventType = '';
          return;
        }
        const i = value.indexOf(':'), name = i < 0 ? value : value.slice(0, i);
        let field = i < 0 ? '' : value.slice(i + 1);
        if (field[0] === ' ') field = field.slice(1);
        if (name === 'data') arrayPush(data, field);
        else if (name === 'event') eventType = field;
        else if (name === 'id' && !field.includes('\0')) eventId = field;
        else if (name === 'retry' && /^\d+$/.test(field)) this.#retry = Math.min(Number(field), 2147483647);
      };
      pendingNet.set(this.#id, (kind, value) => {
        if (kind === 'head') {
          const type = responseHeaders(value.headers).get('content-type');
          if (value.status !== 200 || !/^text\/event-stream(?:\s*;|$)/i.test(type || '')) {
            this.close(); emit(this, 'error'); return;
          }
          origin = new URL(value.url).origin;
          this.#state = 1; emit(this, 'open');
        } else if (kind === 'data') {
          if (this.#state !== 1) return;
          let chunk = decoder.decode(value, { stream: true });
          if (!chunk) return;
          if (skipLF && chunk[0] === '\n') chunk = chunk.slice(1);
          skipLF = chunk.endsWith('\r');
          const lines = chunk.split(/\r\n|\r|\n/);
          if (lines.length === 1) { rest += lines[0]; return; }
          line(rest + lines[0]);
          for (let i = 1; i < lines.length - 1 && this.#state === 1; i++) line(lines[i]);
          rest = lines[lines.length - 1];
        } else { this.#id = undefined; this.#retryLater(); }
      });
    }
  }
  constants(EventSource, { CONNECTING: 0, OPEN: 1, CLOSED: 2 });
  defHandler(EventSource.prototype, ['open', 'message', 'error']);
  for (const value of [CloseEvent, XMLHttpRequest, XMLHttpRequestUpload, WebSocket, EventSource]) {
    objectDefineProperty(value.prototype, Symbol.toStringTag, { __proto__: null, value: value.name, configurable: true });
    objectDefineProperty(g, value.name, { __proto__: null, value, writable: true, configurable: true });
  }
})
