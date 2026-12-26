(function (n, g, S) {
  'use strict';
  const {
    SafeSet, SafeWeakMap, arrayFrom, arrayIsArray, arraySome, objectDefineProperty, objectTag, promiseResolve
  } = S.primordials;
  const { EventTarget, defHandler, macro, cancel } = S;
  const { fail, emit, own, view, buffer, latin1, blobBuffer, constants, charsetOf } = S.web;
  const { Blob, TextDecoder, queueMicrotask } = g;
  class FileReader extends EventTarget {
    #task; #state = 0; #result = null; #error = null;
    get readyState() { return this.#state; }
    get result() { return this.#result; }
    get error() { return this.#error; }
    abort() {
      this.#result = null;
      if (this.#state !== 1) return;
      cancel(this.#task); this.#state = 2;
      emit(this, 'abort'); if (this.#state !== 1) emit(this, 'loadend');
    }
    #read(blob, kind, label) {
      if (!(blob instanceof Blob)) throw new TypeError('Expected Blob');
      if (this.#state === 1) throw fail('InvalidStateError', 'Already reading');
      this.#state = 1; this.#result = null; this.#error = null;
      this.#task = macro(() => {
        const task = this.#task, progress = { loaded: 0, total: blob.size, lengthComputable: true };
        emit(this, 'loadstart', progress);
        if (this.#state !== 1 || this.#task !== task) return;
        try {
          const data = blobBuffer(blob);
          if (kind === 0) this.#result = data.slice(0);
          else if (kind === 1) {
            let decoder;
            try { decoder = new TextDecoder(label || charsetOf(blob.type)); } catch (_) { decoder = new TextDecoder(); }
            this.#result = decoder.decode(data);
          } else if (kind === 2) this.#result = 'data:' + (blob.type || 'application/octet-stream') + ';base64,' + n.b64e(data);
          else this.#result = latin1(data);
        } catch (err) { this.#error = fail('NotReadableError', String(err)); }
        progress.loaded = blob.size;
        if (!this.#error) emit(this, 'progress', progress);
        if (this.#state !== 1 || this.#task !== task) return;
        this.#state = 2;
        emit(this, this.#error ? 'error' : 'load', progress);
        if (this.#state !== 1) emit(this, 'loadend', progress);
      });
    }
    readAsArrayBuffer(blob) { this.#read(blob, 0); }
    readAsText(blob, label) { this.#read(blob, 1, label); }
    readAsDataURL(blob) { this.#read(blob, 2); }
    readAsBinaryString(blob) { this.#read(blob, 3); }
  }
  constants(FileReader, { EMPTY: 0, LOADING: 1, DONE: 2 });
  defHandler(FileReader.prototype, ['loadstart', 'progress', 'load', 'abort', 'error', 'loadend']);
  const keyObjects = new SafeWeakMap(), cryptoKeyToken = {};
  class CryptoKey {
    constructor(token, data) { if (token !== cryptoKeyToken) throw new TypeError('Illegal constructor'); keyObjects.set(this, data); }
    get type() { return 'secret'; }
    get extractable() { return keyObjects.get(this).extractable; }
    get algorithm() { const key = keyObjects.get(this); return { name: 'HMAC', hash: { name: key.hash }, length: key.length }; }
    get usages() { return keyObjects.get(this).usages.slice(); }
  }
  function algorithmName(algorithm) { return String(typeof algorithm === 'string' ? algorithm : algorithm?.name).toUpperCase(); }
  function hashName(algorithm) {
    const name = algorithmName(algorithm);
    if (!['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512'].includes(name)) throw fail('NotSupportedError', 'Unsupported hash');
    return name;
  }
  function hmacKey(algorithm, key, usage) {
    if (algorithmName(algorithm) !== 'HMAC') throw fail('NotSupportedError');
    const data = keyObjects.get(key);
    if (!data?.usages.includes(usage)) throw fail('InvalidAccessError');
    return data;
  }
  async function notSupported() { throw fail('NotSupportedError'); }
  const subtle = {
    async digest(algorithm, data) { return n.digest(hashName(algorithm), buffer(data)); },
    async importKey(format, data, algorithm, extractable, usages) {
      if (format !== 'raw' && format !== 'jwk' || algorithmName(algorithm) !== 'HMAC') throw fail('NotSupportedError');
      usages = arrayFrom(usages, String);
      if (!usages.length || arraySome(usages, usage => usage !== 'sign' && usage !== 'verify')) throw fail('SyntaxError', 'Invalid HMAC usages');
      let key;
      const hash = hashName(algorithm.hash);
      if (format === 'raw') key = view(data).slice().buffer;
      else {
        if (data?.kty !== 'oct' || typeof data.k !== 'string' || !/^[a-z\d_-]*$/i.test(data.k) || data.ext === false && extractable || data.use !== undefined && data.use !== 'sig' || data.key_ops !== undefined && (!arrayIsArray(data.key_ops) || arraySome(usages, usage => !data.key_ops.includes(usage))) || data.alg !== undefined && data.alg !== 'HS' + hash.slice(4)) throw fail('DataError');
        key = n.b64d(data.k.replace(/-/g, '+').replace(/_/g, '/'));
        if (key === null) throw fail('DataError');
      }
      const bits = key.byteLength * 8, length = algorithm.length === undefined ? bits : Number(algorithm.length);
      if (!bits || !Number.isInteger(length) || length > bits || length <= bits - 8) throw fail('DataError', 'Invalid HMAC key length');
      return new CryptoKey(cryptoKeyToken, { key, hash, length, extractable: !!extractable, usages: [...new SafeSet(usages)] });
    },
    async sign(algorithm, key, data) { const material = hmacKey(algorithm, key, 'sign'); return n.hmac(material.hash, material.key, buffer(data)); },
    async verify(algorithm, key, signature, data) {
      const material = hmacKey(algorithm, key, 'verify'), actual = view(signature), expected = new Uint8Array(n.hmac(material.hash, material.key, buffer(data)));
      if (actual.length !== expected.length) return false;
      let mismatch = 0;
      for (let i = 0; i < expected.length; i++) mismatch |= expected[i] ^ actual[i];
      return mismatch === 0;
    },
    encrypt: notSupported, decrypt: notSupported, generateKey: notSupported, deriveBits: notSupported, deriveKey: notSupported,
    exportKey: notSupported, wrapKey: notSupported, unwrapKey: notSupported
  };
  const crypto = {
    subtle,
    getRandomValues(array) {
      if (!ArrayBuffer.isView(array) || !/^\[object (?:Int(?:8|16|32)|Uint(?:8(?:Clamped)?|16|32)|Big(?:Int|Uint)64)Array\]$/.test(objectTag(array))) throw fail('TypeMismatchError', 'Expected an integer typed array');
      if (array.byteLength > 65536) throw fail('QuotaExceededError');
      view(array).set(new Uint8Array(n.random(array.byteLength))); return array;
    },
    randomUUID() {
      const bytes = new Uint8Array(n.random(16));
      bytes[6] = bytes[6] & 15 | 64; bytes[8] = bytes[8] & 63 | 128;
      let uuid = '';
      for (let i = 0; i < bytes.length; i++) uuid += (i === 4 || i === 6 || i === 8 || i === 10 ? '-' : '') + bytes[i].toString(16).padStart(2, '0');
      return uuid;
    }
  };
  class Notification extends EventTarget {
    constructor() { super(); throw new TypeError('Notifications are not permitted'); }
    static get permission() { return 'denied'; }
    static requestPermission(callback) { if (typeof callback === 'function') queueMicrotask(() => callback('denied')); return promiseResolve('denied'); }
  }
  objectDefineProperty(g, 'crypto', { __proto__: null, value: crypto, writable: true, configurable: true });
  for (const value of [FileReader, CryptoKey, ...(S.worker ? [] : [Notification])]) {
    objectDefineProperty(value.prototype, Symbol.toStringTag, { __proto__: null, value: value.name, configurable: true });
    objectDefineProperty(g, value.name, { __proto__: null, value, writable: true, configurable: true });
  }
})
