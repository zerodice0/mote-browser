(function (n, g, S) {
  'use strict';
  const {
    NativeFinalizationRegistry, NativePromise, SafeMap, SafeWeakMap, arrayPush, finalizerRegister,
    finalizerUnregister, objectDefineProperty, objectHasOwn, promiseCatch, promiseReject, promiseResolve,
    promiseThen, reflectApply
  } = S.primordials;
  const token = {};
  const rstreams = new SafeWeakMap(), readers = new SafeWeakMap(), rcontrollers = new SafeWeakMap();
  const wstreams = new SafeWeakMap(), writers = new SafeWeakMap(), wcontrollers = new SafeWeakMap(), tcontrollers = new SafeWeakMap();
  const bad = message => new TypeError(message);
  const promise = () => {
    let resolve, reject;
    const value = new NativePromise((yes, no) => { resolve = yes; reject = no; });
    return { value, resolve, reject };
  };
  function statePromise() {
    const result = promise();
    promiseCatch(result.value, () => {});
    return result;
  }
  function invoke(target, name, ...args) {
    const callback = target[name];
    if (callback !== undefined) return reflectApply(callback, target, args);
  }
  function validateMethods(target, methods) {
    for (const name of methods) if (target[name] !== undefined && typeof target[name] !== 'function') throw bad(name + ' is not a function');
  }
  function strategy(options, defaultMark, bytes = false) {
    const mark = options.highWaterMark === undefined ? defaultMark : Number(options.highWaterMark);
    if (Number.isNaN(mark) || mark < 0) throw new RangeError('Invalid highWaterMark');
    const size = options.size;
    if (size !== undefined && (bytes || typeof size !== 'function')) throw bad('Invalid size strategy');
    return { mark, size };
  }
  function amount(size, chunk) {
    const number = Number(size(chunk));
    if (!Number.isFinite(number) || number < 0) throw new RangeError('Invalid chunk size');
    return number;
  }
  class Queue {
    items = []; index = 0;
    get length() { return this.items.length - this.index; }
    push(value) { arrayPush(this.items, value); }
    shift() {
      const value = this.items[this.index];
      this.items[this.index++] = undefined;
      if (this.index === this.items.length) this.clear();
      else if (this.index >= 32 && this.index * 2 >= this.items.length) { this.items = this.items.slice(this.index); this.index = 0; }
      return value;
    }
    clear() { this.items.length = 0; this.index = 0; }
  }
  const done = () => ({ value: undefined, done: true });
  const item = value => ({ value, done: false });
  function readableClose(state) {
    state.status = 1;
    const reader = state.reader;
    if (reader) { reader.closed.resolve(); while (reader.requests.length) reader.requests.shift().resolve(done()); }
  }
  function readableError(state, error) {
    if (state.status) return;
    state.status = 2; state.error = error; state.queue.clear(); state.total = 0;
    const reader = state.reader;
    if (reader) { reader.closed.reject(error); while (reader.requests.length) reader.requests.shift().reject(error); }
  }
  function pull(state) {
    if (!state.started || state.status || state.close || (!state.reader?.requests.length && state.mark - state.total <= 0)) return;
    if (state.pulling) { state.again = true; return; }
    state.pulling = true;
    let result;
    try { result = invoke(state.source, 'pull', state.controller); }
    catch (error) { readableError(state, error); return; }
    promiseThen(promiseResolve(result), () => {
      state.pulling = false;
      if (state.again) { state.again = false; pull(state); }
    }, error => readableError(state, error));
  }
  async function cancelReadable(state, reason) {
    state.disturbed = true;
    if (state.status === 1) return;
    if (state.status === 2) throw state.error;
    state.queue.clear(); state.total = 0; readableClose(state);
    await invoke(state.source, 'cancel', reason);
  }
  function read(state, reader) {
    state.disturbed = true;
    if (state.status === 1) return promiseResolve(done());
    if (state.status === 2) return promiseReject(state.error);
    if (state.queue.length) {
      const { value, size } = state.queue.shift();
      state.total = Math.max(0, state.total - size);
      if (state.close && !state.queue.length) readableClose(state);
      else pull(state);
      return promiseResolve(item(value));
    }
    const request = promise();
    reader.requests.push(request); pull(state);
    return request.value;
  }
  class ReadableStreamDefaultController {
    constructor(key, state) { if (key !== token) throw bad('Illegal constructor'); rcontrollers.set(this, state); }
    get desiredSize() { const state = rcontrollers.get(this); return state.status === 2 ? null : state.status === 1 ? 0 : state.mark - state.total; }
    enqueue(value) {
      const state = rcontrollers.get(this);
      if (state.status || state.close) throw bad('Readable stream is not open');
      if (state.bytes) {
        if (!ArrayBuffer.isView(value) || value.byteLength === 0) throw bad('Expected a nonempty buffer view');
        value = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      }
      if (state.reader?.requests.length) state.reader.requests.shift().resolve(item(value));
      else {
        let size;
        try { size = state.bytes ? value.byteLength : state.size === undefined ? 1 : amount(state.size, value); }
        catch (error) { readableError(state, error); throw error; }
        state.queue.push({ value, size }); state.total += size;
      }
      pull(state);
    }
    close() {
      const state = rcontrollers.get(this);
      if (state.status || state.close) throw bad('Readable stream is not open');
      state.close = true;
      if (!state.queue.length) readableClose(state);
    }
    error(reason) { readableError(rcontrollers.get(this), reason); }
  }
  class ReadableByteStreamController extends ReadableStreamDefaultController { get byobRequest() { return null; } }
  class ReadableStreamDefaultReader {
    constructor(stream) {
      const state = rstreams.get(stream);
      if (!state || state.reader) throw bad('Readable stream is locked or invalid');
      const reader = { stream: state, closed: statePromise(), requests: new Queue() };
      state.reader = reader; readers.set(this, reader);
      if (state.status === 1) reader.closed.resolve();
      if (state.status === 2) reader.closed.reject(state.error);
    }
    get closed() { return readers.get(this).closed.value; }
    async read() { const reader = readers.get(this); if (!reader.stream) throw bad('Reader lock was released'); return read(reader.stream, reader); }
    async cancel(reason) { const reader = readers.get(this); if (!reader.stream) throw bad('Reader lock was released'); return cancelReadable(reader.stream, reason); }
    releaseLock() {
      const reader = readers.get(this), stream = reader.stream;
      if (!stream) return;
      const error = bad('Reader lock was released');
      if (stream.status) reader.closed = statePromise();
      reader.closed.reject(error);
      while (reader.requests.length) reader.requests.shift().reject(error);
      stream.reader = null; reader.stream = null;
    }
  }
  class ReadableStream {
    constructor(source = {}, options = {}) {
      if (source == null) source = {};
      validateMethods(source, ['start', 'pull', 'cancel']);
      if (source.type !== undefined && source.type !== 'bytes') throw new RangeError('Invalid readable stream type');
      const bytes = source.type === 'bytes';
      const state = { ...strategy(options, bytes ? 0 : 1, bytes), source, bytes, queue: new Queue(), total: 0, status: 0, disturbed: false };
      state.controller = bytes ? new ReadableByteStreamController(token, state) : new ReadableStreamDefaultController(token, state);
      rstreams.set(this, state);
      promiseThen(promiseResolve(invoke(source, 'start', state.controller)), () => { state.started = true; pull(state); }, error => readableError(state, error));
    }
    get locked() { return !!rstreams.get(this).reader; }
    get _disturbed() { return rstreams.get(this).disturbed; }
    async cancel(reason) { if (this.locked) throw bad('Readable stream is locked'); return cancelReadable(rstreams.get(this), reason); }
    getReader(options = {}) { if (options.mode !== undefined) throw bad('BYOB readers are not supported'); return new ReadableStreamDefaultReader(this); }
    tee() {
      const reader = this.getReader(), byteStream = rstreams.get(this).bytes;
      const controllers = [], canceled = [], finished = promise();
      let reading, ended = false;
      function finish(error, failed) {
        if (ended) return;
        ended = true;
        for (let i = 0; i < 2; i++) if (!(i in canceled)) failed ? controllers[i].error(error) : controllers[i].close();
        finished.resolve(); reader.releaseLock();
      }
      function create(i) {
        return new ReadableStream({
          type: byteStream ? 'bytes' : undefined,
          start(controller) { controllers[i] = controller; },
          pull() {
            if (ended) return;
            if (!reading) reading = promiseThen(reader.read(), ({ value, done }) => {
              reading = undefined;
              if (ended) return;
              if (done) { finish(undefined, false); return; }
              const copy = byteStream && !(0 in canceled) && !(1 in canceled) ? value.slice() : value;
              if (!(0 in canceled)) controllers[0].enqueue(value);
              if (!(1 in canceled)) controllers[1].enqueue(copy);
              if (readers.get(reader).stream?.status === 1) finish(undefined, false);
            }, error => finish(error, true));
            return reading;
          },
          cancel(reason) {
            canceled[i] = reason;
            if (0 in canceled && 1 in canceled && !ended) {
              ended = true;
              finished.resolve((async () => { try { await reader.cancel(canceled); } finally { reader.releaseLock(); } })());
            }
            return finished.value;
          }
        }, { highWaterMark: 0 });
      }
      const branches = [create(0), create(1)];
      promiseThen(reader.closed, () => { if (!reading) finish(undefined, false); }, error => finish(error, true));
      return branches;
    }
    values(options = {}) {
      const reader = this.getReader();
      let finished = false, work = promiseResolve();
      const run = callback => { const result = promiseThen(work, callback); work = promiseCatch(result, () => {}); return result; };
      return {
        next() { return run(async () => {
          if (finished) return done();
          try { const result = await reader.read(); if (!result.done) return result; }
          catch (error) { finished = true; reader.releaseLock(); throw error; }
          finished = true; reader.releaseLock(); return done();
        }); },
        return(value) { return run(async () => {
          if (!finished) { finished = true; try { if (!options.preventCancel) await reader.cancel(value); } finally { reader.releaseLock(); } }
          return { value, done: true };
        }); },
        [Symbol.asyncIterator]() { return this; }
      };
    }
    [Symbol.asyncIterator](options) { return this.values(options); }
    pipeTo(destination, options = {}) { return pipe(this, destination, options); }
    pipeThrough(transform, options = {}) {
      if (!rstreams.has(transform?.readable) || !wstreams.has(transform?.writable) || this.locked || transform.writable.locked) throw bad('Invalid or locked transform');
      promiseCatch(pipe(this, transform.writable, options), () => {});
      return transform.readable;
    }
    static from(iterable) {
      const iterator = iterable[Symbol.asyncIterator]?.() ?? iterable[Symbol.iterator]();
      return new ReadableStream({
        async pull(controller) { const result = await iterator.next(); if (result.done) controller.close(); else controller.enqueue(await result.value); },
        async cancel(reason) { if (iterator.return) await iterator.return(reason); }
      }, { highWaterMark: 0 });
    }
  }

  function updateReady(state) {
    const writer = state.writer;
    if (!writer) return;
    const blocked = !state.close && state.total >= state.mark;
    if (blocked && !writer.blocked) writer.ready = statePromise();
    else if (!blocked && writer.blocked) writer.ready.resolve();
    writer.blocked = blocked;
  }
  function writableError(state, error) {
    if (state.status) return;
    state.status = 2; state.error = error;
    if (state.writer) {
      if (!state.writer.blocked) state.writer.ready = statePromise();
      state.writer.ready.reject(error); state.writer.closed.reject(error);
    }
    if (state.active) state.active.reject(error);
    while (state.queue.length) state.queue.shift().reject(error);
    state.total = 0;
  }
  function advance(state) {
    if (!state.started || state.status || state.active || !state.queue.length) return;
    const operation = state.active = state.queue.shift();
    let result;
    try { result = operation.close ? invoke(state.sink, 'close') : invoke(state.sink, 'write', operation.value, state.controller); }
    catch (error) { writableError(state, error); state.active = null; return; }
    state.inFlight = promiseThen(promiseResolve(result), () => {
      state.active = null; state.inFlight = null;
      if (state.status) return;
      if (operation.close) { state.status = 1; state.writer?.closed.resolve(); }
      else { state.total = Math.max(0, state.total - operation.size); updateReady(state); }
      operation.resolve(); advance(state);
    }, error => { writableError(state, error); state.active = null; state.inFlight = null; });
  }
  async function abortWritable(state, reason) {
    if (state.status) return;
    const inFlight = state.inFlight;
    writableError(state, reason);
    state.abort.abort(reason);
    if (inFlight) await inFlight;
    await invoke(state.sink, 'abort', reason);
  }
  function closeWritable(state) {
    if (state.close || state.status) return promiseReject(state.status === 2 ? state.error : bad('Writable stream is closed or closing'));
    state.close = true; updateReady(state);
    const operation = promise(); operation.close = true; state.queue.push(operation); advance(state);
    return operation.value;
  }
  class WritableStreamDefaultController {
    constructor(key, state) { if (key !== token) throw bad('Illegal constructor'); wcontrollers.set(this, state); }
    get signal() { return wcontrollers.get(this).abort.signal; }
    error(reason) { writableError(wcontrollers.get(this), reason); }
  }
  class WritableStreamDefaultWriter {
    constructor(stream) {
      const state = wstreams.get(stream);
      if (!state || state.writer) throw bad('Writable stream is locked or invalid');
      const writer = { stream: state, closed: statePromise(), ready: statePromise(), blocked: false };
      writers.set(this, writer); state.writer = writer;
      if (state.status === 2) { writer.closed.reject(state.error); writer.ready.reject(state.error); }
      else if (state.status === 1) { writer.closed.resolve(); writer.ready.resolve(); }
      else if (!state.close && state.total >= state.mark) writer.blocked = true;
      else writer.ready.resolve();
    }
    get closed() { return writers.get(this).closed.value; }
    get ready() { return writers.get(this).ready.value; }
    get desiredSize() {
      const state = writers.get(this).stream;
      if (!state) throw bad('Writer lock was released');
      return state.status === 2 ? null : state.status === 1 ? 0 : state.mark - state.total;
    }
    async write(chunk) {
      const state = writers.get(this).stream;
      if (!state) throw bad('Writer lock was released');
      if (state.status === 2) throw state.error;
      if (state.status || state.close) throw bad('Writable stream is closed or closing');
      let size;
      try { size = state.size === undefined ? 1 : amount(state.size, chunk); }
      catch (error) { writableError(state, error); throw error; }
      const pending = promise(), operation = { value: chunk, size, resolve: pending.resolve, reject: pending.reject };
      state.queue.push(operation); state.total += size; updateReady(state); advance(state);
      return pending.value;
    }
    async close() { const state = writers.get(this).stream; if (!state) throw bad('Writer lock was released'); return closeWritable(state); }
    async abort(reason) { const state = writers.get(this).stream; if (!state) throw bad('Writer lock was released'); return abortWritable(state, reason); }
    releaseLock() {
      const writer = writers.get(this), state = writer.stream;
      if (!state) return;
      const error = bad('Writer lock was released');
      if (state.status) writer.closed = statePromise();
      if (!writer.blocked || state.status) writer.ready = statePromise();
      writer.closed.reject(error); writer.ready.reject(error); state.writer = null; writer.stream = null;
    }
  }
  class WritableStream {
    constructor(sink = {}, options = {}) {
      if (sink == null) sink = {};
      validateMethods(sink, ['start', 'write', 'close', 'abort']);
      if (sink.type !== undefined) throw new RangeError('Unsupported writable stream type');
      const state = { ...strategy(options, 1), sink, abort: S.web.makeAbortController(), queue: new Queue(), total: 0, status: 0 };
      state.controller = new WritableStreamDefaultController(token, state);
      wstreams.set(this, state);
      promiseThen(promiseResolve(invoke(sink, 'start', state.controller)), () => { state.started = true; advance(state); }, error => writableError(state, error));
    }
    get locked() { return !!wstreams.get(this).writer; }
    getWriter() { return new WritableStreamDefaultWriter(this); }
    async close() { if (this.locked) throw bad('Writable stream is locked'); return closeWritable(wstreams.get(this)); }
    async abort(reason) { if (this.locked) throw bad('Writable stream is locked'); return abortWritable(wstreams.get(this), reason); }
  }
  const promiseRace = promises => new NativePromise((resolve, reject) => {
    for (let i = 0; i < promises.length; i++) promiseThen(promises[i], resolve, reject);
  });
  async function pipe(source, destination, options) {
    if (source.locked || !wstreams.has(destination) || destination.locked) throw bad('Invalid or locked pipe destination');
    const { preventClose, preventAbort, preventCancel, signal } = options;
    if (signal !== undefined && S.abortState(signal) === undefined) throw bad('Expected AbortSignal');
    const reader = source.getReader(), writer = destination.getWriter();
    const interrupted = statePromise();
    const interrupt = () => interrupted.reject({ reason: S.web.abortReason(signal), abort: true });
    const destinationClosed = promiseThen(writer.closed, () => promiseReject({ reason: bad('Destination closed before source') }), reason => promiseReject({ reason }));
    promiseCatch(destinationClosed, () => {});
    const detach = signal && S.onAbort(signal, interrupt);
    try {
      if (signal && S.abortState(signal)) throw { reason: S.web.abortReason(signal), abort: true };
      while (true) {
        const read = promiseCatch(reader.read(), reason => promiseReject({ reason, reading: true }));
        const { value, done } = await promiseRace([interrupted.value, destinationClosed, read]);
        if (done) {
          if (!preventClose) await promiseRace([interrupted.value, promiseCatch(writer.close(), reason => promiseReject({ reason }))]);
          break;
        }
        const writing = promiseCatch(writer.write(value), reason => promiseReject({ reason }));
        await promiseRace([interrupted.value, destinationClosed, writing]);
      }
    } catch (problem) {
      const reason = problem?.reading || problem?.abort || problem && objectHasOwn(problem, 'reason') ? problem.reason : problem;
      const actions = [];
      if (!preventAbort && (problem?.reading || problem?.abort)) arrayPush(actions, writer.abort(reason));
      if (!preventCancel && (!problem?.reading || problem?.abort)) arrayPush(actions, reader.cancel(reason));
      for (let i = 0; i < actions.length; i++) promiseCatch(actions[i], () => {});
      for (let i = 0; i < actions.length; i++) await actions[i];
      throw reason;
    } finally { detach?.(); reader.releaseLock(); writer.releaseLock(); }
  }

  class TransformStreamDefaultController {
    constructor(key, state) { if (key !== token) throw bad('Illegal constructor'); tcontrollers.set(this, state); }
    get desiredSize() { return tcontrollers.get(this).readable.desiredSize; }
    enqueue(chunk) { tcontrollers.get(this).readable.enqueue(chunk); }
    error(reason) { const state = tcontrollers.get(this); state.readable.error(reason); state.writable.error(reason); state.wait?.resolve(); }
    terminate() {
      const state = tcontrollers.get(this);
      state.readable.close(); state.writable.error(bad('Transform stream was terminated')); state.wait?.resolve();
    }
  }
  class TransformStream {
    #readable; #writable;
    constructor(transformer = {}, writableStrategy = {}, readableStrategy = {}) {
      if (transformer === token) { this.#readable = writableStrategy; this.#writable = readableStrategy; return; }
      if (transformer == null) transformer = {};
      if (transformer.readableType !== undefined || transformer.writableType !== undefined) throw new RangeError('Unsupported transform stream type');
      validateMethods(transformer, ['start', 'transform', 'flush', 'cancel']);
      const state = {}, controller = new TransformStreamDefaultController(token, state);
      this.#readable = new ReadableStream({
        start(readable) { state.readable = readable; },
        pull() { state.demand = true; state.wait?.resolve(); },
        async cancel(reason) { state.writable.error(reason); state.wait?.resolve(); await invoke(transformer, 'cancel', reason); }
      }, { highWaterMark: 0, ...readableStrategy });
      this.#writable = new WritableStream({
        start(writable) {
          state.writable = writable;
          S.onAbort(writable.signal, () => { state.readable.error(S.web.abortReason(writable.signal)); state.wait?.resolve(); });
          return promiseCatch(promiseResolve(invoke(transformer, 'start', controller)), error => { state.readable.error(error); throw error; });
        },
        async write(chunk) {
          if (!state.demand && state.readable.desiredSize <= 0) { state.wait = promise(); await state.wait.value; state.wait = undefined; }
          if (state.readable.desiredSize === null) return;
          state.demand = false;
          try { if (transformer.transform) await invoke(transformer, 'transform', chunk, controller); else controller.enqueue(chunk); }
          catch (error) { state.readable.error(error); throw error; }
          const readable = rcontrollers.get(state.readable);
          state.demand = !!readable.reader?.requests.length;
        },
        async close() {
          try { await invoke(transformer, 'flush', controller); state.readable.close(); }
          catch (error) { state.readable.error(error); throw error; }
        },
        async abort(reason) { state.readable.error(reason); state.wait?.resolve(); await invoke(transformer, 'cancel', reason); }
      }, writableStrategy);
    }
    get readable() { return this.#readable; }
    get writable() { return this.#writable; }
    static {
      S.streamTransfer = value => {
        if (value === null || typeof value !== 'object') return null;
        if (#readable in value) return transferStream('transform', [value.#readable, value.#writable]);
        if (rstreams.has(value)) return transferStream('readable', [value]);
        if (wstreams.has(value)) return transferStream('writable', [value]);
        return null;
      };
    }
  }

  const readerRead = ReadableStreamDefaultReader.prototype.read;
  const readerCancel = ReadableStreamDefaultReader.prototype.cancel;
  const readableEnqueue = ReadableStreamDefaultController.prototype.enqueue;
  const readableCloseController = ReadableStreamDefaultController.prototype.close;
  S.readableState = value => rstreams.has(value);
  S.makeReadable = source => new ReadableStream(source);
  S.transferBody = stream => {
    const reader = new ReadableStreamDefaultReader(stream);
    rstreams.get(stream).disturbed = true;
    return new ReadableStream({
      async pull(controller) {
        const { value, done } = await reflectApply(readerRead, reader, []);
        if (done) reflectApply(readableCloseController, controller, []);
        else reflectApply(readableEnqueue, controller, [value]);
      },
      cancel(reason) { return reflectApply(readerCancel, reader, [reason]); }
    }, { highWaterMark: 0 });
  };
  const writerWrite = WritableStreamDefaultWriter.prototype.write;
  const writerClose = WritableStreamDefaultWriter.prototype.close;
  const writerAbort = WritableStreamDefaultWriter.prototype.abort;
  function streamSide(type, index) { return type === 'readable' || type === 'transform' && index === 0; }
  function transferStream(type, parts) {
    function check() {
      for (let i = 0; i < parts.length; i++) {
        const locked = streamSide(type, i) ? rstreams.get(parts[i]).reader : wstreams.get(parts[i]).writer;
        if (locked) throw S.web.fail('DataCloneError', 'Cannot transfer a locked stream');
      }
    }
    function acquire() {
      const handles = [];
      for (let i = 0; i < parts.length; i++) handles[i] = streamSide(type, i) ?
        new ReadableStreamDefaultReader(parts[i]) : new WritableStreamDefaultWriter(parts[i]);
      return handles;
    }
    function dispose(handles) {
      for (let i = 0; i < handles.length; i++) {
        if (!handles[i]) continue;
        promiseCatch(reflectApply(streamSide(type, i) ? readerCancel : writerAbort, handles[i], [bad('Transferred stream disconnected')]), () => {});
      }
    }
    function connect(link) {
      const handles = acquire();
      let open = handles.length;
      const running = [0, 0], endedParts = [false, false];
      link.lost = () => dispose(handles);
      link.receive = ({ data: [index, serial, operation, value] }) => {
        const handle = handles[index];
        if (!handle) {
          link.send({ data: [serial, false, 'Transferred stream is closed'] });
          return;
        }
        running[index]++;
        const run = async () => {
          const readable = streamSide(type, index), terminal = operation !== 'read' && operation !== 'write';
          let ended = terminal;
          try {
            const method = readable ? operation === 'read' ? readerRead : readerCancel :
              operation === 'write' ? writerWrite : operation === 'close' ? writerClose : writerAbort;
            const result = await reflectApply(method, handle, [value]);
            ended ||= readable && !!result?.done;
            link.send({ data: [serial, true, result] });
          } catch (error) {
            ended = true;
            link.send({ data: [serial, false, String(error)] });
          } finally {
            endedParts[index] ||= ended;
            if (!--running[index] && endedParts[index]) {
              handles[index] = null;
              if (!--open) link.close();
            }
          }
        };
        promiseCatch(run(), () => link.close());
      };
    }
    check();
    return {
      __proto__: null, type, check, parts, connect,
      discard() { dispose(acquire()); },
      local() {
        let origin, target, closed = false;
        const close = () => {
          if (closed) return;
          closed = true; origin.lost?.(); target.lost?.();
        };
        origin = { send(message) { if (closed) return false; target.receive(message); return true; }, close };
        target = { send(message) { if (closed) return false; origin.receive(message); return true; }, close };
        connect(origin);
        return streamProxy(type, target);
      }
    };
  }
  function streamProxy(type, link) {
    const pending = new SafeMap();
    let lost = false, next = 0;
    link.lost = () => {
      lost = true;
      for (const operation of pending.values()) operation.reject(bad('Transferred stream disconnected'));
      pending.clear();
    };
    link.receive = ({ data: [serial, okay, result] }) => {
      const operation = pending.get(serial);
      if (!operation) return;
      pending.delete(serial);
      if (okay) operation.resolve(result);
      else operation.reject(bad(result));
    };
    function request(index, action, value) {
      if (lost) throw bad('Transferred stream disconnected');
      const operation = promise();
      const serial = ++next;
      pending.set(serial, operation);
      try {
        if (!link.send({ data: [index, serial, action, value] })) throw bad('Transferred stream disconnected');
      } catch (error) { pending.delete(serial); throw error; }
      return operation.value;
    }
    if (type !== 'readable' && type !== 'writable' && type !== 'transform') throw bad('Invalid stream transfer');
    const readable = type !== 'writable' && new ReadableStream({
      async pull(controller) {
        const { value, done } = await request(0, 'read');
        if (done) controller.close(); else controller.enqueue(value);
      },
      cancel(reason) { return request(0, 'cancel', reason); }
    }, { highWaterMark: 0 });
    const index = type === 'transform' ? 1 : 0;
    const writable = type !== 'readable' && new WritableStream({
      write(chunk) { return request(index, 'write', chunk); },
      close() { return request(index, 'close'); },
      abort(reason) { return request(index, 'abort', reason); }
    });
    return type === 'transform' ? new TransformStream(token, readable, writable) : readable || writable;
  }
  S.streamProxy = streamProxy;
  class TextEncoderStream {
    #stream;
    constructor() {
      const encoder = new (S.web.textEncoder())();
      let tail = '';
      this.#stream = new TransformStream({
        transform(chunk, controller) {
          chunk = tail + String(chunk); tail = '';
          const last = chunk.charCodeAt(chunk.length - 1);
          if (last >= 0xd800 && last <= 0xdbff) { tail = chunk.slice(-1); chunk = chunk.slice(0, -1); }
          if (chunk) controller.enqueue(encoder.encode(chunk));
        },
        flush(controller) { if (tail) controller.enqueue(encoder.encode(tail)); }
      });
    }
    get encoding() { return 'utf-8'; }
    get readable() { return this.#stream.readable; }
    get writable() { return this.#stream.writable; }
  }
  class TextDecoderStream {
    #stream; #decoder;
    constructor(label, options) {
      const decoder = this.#decoder = new (S.web.textDecoder())(label, options);
      this.#stream = new TransformStream({
        transform(chunk, controller) { const text = decoder.decode(chunk, { stream: true }); if (text) controller.enqueue(text); },
        flush(controller) { const text = decoder.decode(); if (text) controller.enqueue(text); }
      });
    }
    get encoding() { return this.#decoder.encoding; }
    get fatal() { return this.#decoder.fatal; }
    get ignoreBOM() { return this.#decoder.ignoreBOM; }
    get readable() { return this.#stream.readable; }
    get writable() { return this.#stream.writable; }
  }
  let codecs;
  function compression(format, decompress) {
    format = String(format);
    if (format !== 'gzip' && format !== 'deflate' && format !== 'deflate-raw') throw new TypeError('Invalid compression format');
    let id;
    function release() {
      if (id !== undefined) {
        if (codecs) finalizerUnregister(codecs, transformer);
        n.codecDrop(id); id = undefined;
      }
    }
    function push(chunk, finish, controller) {
      if (id === undefined) {
        id = n.codecNew(format, decompress);
        if (NativeFinalizationRegistry) {
          codecs ??= new NativeFinalizationRegistry(n.codecDrop);
          finalizerRegister(codecs, transformer, id, transformer);
        }
      }
      try {
        const output = n.codecPush(id, chunk, finish);
        if (output.byteLength) controller.enqueue(new Uint8Array(output));
      } catch (error) { release(); throw error; }
      if (finish) release();
    }
    const transformer = {
      transform(chunk, controller) {
        try {
          const bytes = S.web.buffer(chunk);
          if (bytes.byteLength) push(bytes, false, controller);
        } catch (error) { release(); throw error; }
      },
      flush(controller) { push(new ArrayBuffer(0), true, controller); },
      cancel: release
    };
    return new TransformStream(transformer);
  }
  class CompressionStream {
    #stream;
    constructor(format) { this.#stream = compression(format, false); }
    get readable() { return this.#stream.readable; }
    get writable() { return this.#stream.writable; }
  }
  class DecompressionStream {
    #stream;
    constructor(format) { this.#stream = compression(format, true); }
    get readable() { return this.#stream.readable; }
    get writable() { return this.#stream.writable; }
  }
  class ByteLengthQueuingStrategy { constructor(options) { this.highWaterMark = Number(options.highWaterMark); } size(chunk) { return chunk.byteLength; } }
  class CountQueuingStrategy { constructor(options) { this.highWaterMark = Number(options.highWaterMark); } size() { return 1; } }
  for (const ctor of [ReadableStream, ReadableStreamDefaultReader, ReadableStreamDefaultController, ReadableByteStreamController,
    WritableStream, WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream, TransformStreamDefaultController,
    TextEncoderStream, TextDecoderStream, CompressionStream, DecompressionStream, ByteLengthQueuingStrategy, CountQueuingStrategy]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { value: ctor.name, configurable: true });
    objectDefineProperty(g, ctor.name, { value: ctor, writable: true, configurable: true });
  }
})
