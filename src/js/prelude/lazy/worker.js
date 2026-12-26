(function (n, g, S) {
  'use strict';
  const { EventTarget, defHandler, reportError, makeEvent, dispatch, H } = S;
  const { emit, resolveURL, transferList } = S.web;
  const { SafeMap, SafeWeakMap, objectDefineProperty } = S.primordials;
  const workers = new SafeMap();
  const ids = new SafeWeakMap();
  class Worker extends EventTarget {
    constructor(input, options = {}) {
      super();
      if (arguments.length === 0) throw new TypeError('A worker script URL is required');
      options ??= {};
      const url = resolveURL(input);
      const type = String(options.type ?? 'classic'), name = String(options.name ?? ''), credentials = String(options.credentials ?? 'same-origin');
      if (type !== 'classic' && type !== 'module') throw new TypeError('Invalid worker type');
      if (credentials !== 'omit' && credentials !== 'include' && credentials !== 'same-origin') throw new TypeError('Invalid worker credentials');
      const id = n.workerNew(url.href, { type, name, credentials });
      workers.set(id, this); ids.set(this, id);
    }
    postMessage(value, options) {
      if (arguments.length === 0) throw new TypeError('A message is required');
      const id = ids.get(this);
      if (id === undefined) return;
      const transfer = transferList(options);
      if (!transfer.length) n.workerPost(id, value);
      else {
        const pending = S.preparePost(value, transfer);
        pending.commit(n.workerPost(id, pending.data, pending.ids));
      }
    }
    terminate() {
      const id = ids.get(this);
      if (id === undefined) return;
      workers.delete(id); ids.delete(this);
      n.workerEnd(id);
    }
  }
  defHandler(Worker.prototype, ['message', 'messageerror', 'error']);
  H.worker = (id, kind, payload, ports, source) => {
    const worker = workers.get(id);
    if (!worker) return;
    if (kind === 'message') {
      let message;
      try { message = S.receivePost(n.messageValue(payload), ports, source); }
      catch (_) { emit(worker, 'messageerror', { origin: '', ports: [] }); return; }
      emit(worker, 'message', { data: message.data, origin: '', ports: message.ports });
    } else if (kind === 'error') {
      const init = { cancelable: true, message: payload.message, filename: payload.filename, lineno: payload.lineno, colno: payload.colno, error: null };
      if (dispatch(worker, makeEvent('error', init, g.ErrorEvent))) reportError(payload.message, payload.filename, payload.lineno);
    } else if (kind === 'close') {
      workers.delete(id); ids.delete(worker);
    }
  };
  objectDefineProperty(Worker.prototype, Symbol.toStringTag, { value: 'Worker', configurable: true });
  objectDefineProperty(g, 'Worker', { value: Worker, writable: true, configurable: true });
})
