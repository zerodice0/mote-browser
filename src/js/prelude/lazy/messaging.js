(function (n, g, S) {
  'use strict';
  const { EventTarget, DOMException, defHandler, macro, H } = S;
  const { fail, emit, text, transferList, loadStreams, own, view, isBuffer, File, Blob, arrayBufferSlice, arrayBufferTransfer } = S.web;
  const {
    NativeMap, NativeSet, SafeMap, SafeSet, arrayIsArray, arrayPush, arrayShift, mapEntries, mapSet,
    objectDefineProperty, objectGetOwnPropertyDescriptor, objectKeys, objectTag, reflectApply, setAdd, setValues
  } = S.primordials;
  function cloneGraph(value, replacements, reuseBuffers = false) {
    const seen = new SafeMap(), jobs = [];
    function clone(source) {
      if (source === null || typeof source !== 'object') {
        if (typeof source === 'symbol' || typeof source === 'function') throw fail('DataCloneError', 'Value is not cloneable');
        return source;
      }
      if (replacements?.has(source)) return replacements.get(source);
      if (seen.has(source)) return seen.get(source);
      let target;
      if (isBuffer(source)) target = reuseBuffers ? source : reflectApply(arrayBufferSlice, source, [0]);
      else if (ArrayBuffer.isView(source)) {
        const copied = clone(source.buffer);
        target = source instanceof DataView ? new DataView(copied, source.byteOffset, source.byteLength) : new g[objectTag(source).slice(8, -1)](copied, source.byteOffset, source.length);
      } else if (source instanceof Date) target = new Date(source.getTime());
      else if (source instanceof RegExp) target = new RegExp(source.source, source.flags);
      else if (source instanceof File) target = new File([source], source.name, { type: source.type, lastModified: source.lastModified });
      else if (source instanceof Blob) target = new Blob([source], { type: source.type });
      else if (source instanceof NativeMap) { target = new NativeMap(); arrayPush(jobs, [source, target, 1]); }
      else if (source instanceof NativeSet) { target = new NativeSet(); arrayPush(jobs, [source, target, 2]); }
      else if (source instanceof DOMException || source instanceof Error) {
        const name = String(source.name), ctor = /^(?:Eval|Range|Reference|Syntax|Type|URI)Error$/.test(name) ? g[name] : Error;
        target = source instanceof DOMException ? fail(name, source.message) : new ctor(source.message);
        arrayPush(jobs, [source, target, 3]);
      } else if (arrayIsArray(source)) { target = new Array(source.length); arrayPush(jobs, [source, target, 0]); }
      else if (objectTag(source) === '[object Object]' && !(source instanceof EventTarget) && !(g.Node && source instanceof g.Node)) { target = {}; arrayPush(jobs, [source, target, 0]); }
      else throw fail('DataCloneError', 'Value is not cloneable');
      seen.set(source, target);
      return target;
    }
    const output = clone(value);
    for (let i = 0; i < jobs.length; i++) {
      const [source, dest, kind] = jobs[i];
      if (kind === 1) for (const [key, val] of mapEntries(source)) mapSet(dest, clone(key), clone(val));
      else if (kind === 2) for (const val of setValues(source)) setAdd(dest, clone(val));
      else if (kind === 3) {
        if (own(source, 'cause')) objectDefineProperty(dest, 'cause', { __proto__: null, value: clone(source.cause), writable: true, configurable: true });
        if (typeof source.stack === 'string') objectDefineProperty(dest, 'stack', { __proto__: null, value: source.stack, writable: true, configurable: true });
      } else for (const key of objectKeys(source)) objectDefineProperty(dest, key, { __proto__: null, value: clone(source[key]), writable: true, enumerable: true, configurable: true });
    }
    return output;
  }
  let nextTransfer = 0;
  function transferId() {
    if (nextTransfer >= 0x7fffffff) throw fail('QuotaExceededError', 'Transfer identifiers exhausted');
    return ++nextTransfer;
  }
  function preparePost(value, list, local = false) {
    const replacements = new SafeMap(), descriptors = [], markers = [], buffers = [], ids = [];
    let streamParts;
    for (const item of list) {
      if (replacements.has(item)) throw fail('DataCloneError', 'Duplicate transfer');
      if (isBuffer(item)) {
        let copy;
        try { copy = local ? reflectApply(arrayBufferSlice, item, [0]) : (view(item), item); }
        catch (_) { throw fail('DataCloneError', 'ArrayBuffer is detached'); }
        arrayPush(buffers, item);
        replacements.set(item, copy);
        continue;
      }
      const descriptor = S.portTransfer?.(item) ?? S.streamTransfer?.(item);
      if (!descriptor) throw fail('DataCloneError', 'Unsupported transfer list');
      if (descriptor.parts) {
        streamParts ??= new SafeSet();
        for (const part of descriptor.parts) {
          if (streamParts.has(part)) throw fail('DataCloneError', 'Duplicate stream transfer');
          streamParts.add(part);
        }
      }
      const marker = {};
      arrayPush(descriptors, descriptor); arrayPush(markers, marker);
      if (!local) arrayPush(ids, transferId());
      replacements.set(item, marker);
    }
    const cloned = cloneGraph(value, replacements, !local);
    for (let i = 0; i < descriptors.length; i++) descriptors[i].check();
    for (let i = 0; i < buffers.length; i++) {
      try { view(buffers[i]); }
      catch (_) { throw fail('DataCloneError', 'ArrayBuffer is detached'); }
    }
    const types = [];
    for (let i = 0; i < ids.length; i++) types[i] = descriptors[i].wireType ?? descriptors[i].type;
    const data = ids.length ? [cloned, markers, types] : cloned;
    return { data, ids, commit(accepted) {
      for (let i = 0; i < buffers.length; i++) reflectApply(arrayBufferTransfer, buffers[i], [0]);
      if (local) {
        if (!descriptors.length) return { data, ports: [], transfers: [] };
        const received = new SafeMap(), ports = [], transfers = [];
        for (let i = 0; i < descriptors.length; i++) {
          const descriptor = descriptors[i], moved = descriptor.local();
          received.set(markers[i], moved); arrayPush(transfers, moved);
          if (descriptor.type === 'port') arrayPush(ports, moved);
        }
        return { data: cloneGraph(data, received, true), ports, transfers };
      }
      if (descriptors.length) {
        const relay = S.relays;
        for (let i = 0; i < descriptors.length; i++) relay.offer(ids[i], descriptors[i], accepted);
      }
    } };
  }
  function receivePost(decoded, ids, sourceFrame) {
    if (!ids?.length) return { data: decoded, ports: [] };
    const relay = S.relays, [data, markers, types] = decoded;
    const replacements = new SafeMap(), ports = [], transfers = [];
    for (let i = 0; i < ids.length; i++) {
      const type = types[i], item = relay.receive(type, ids[i], sourceFrame, transferId());
      replacements.set(markers[i], item); arrayPush(transfers, item);
      if (type === 'port' || typeof type === 'object') arrayPush(ports, item);
    }
    return { data: cloneGraph(data, replacements, true), ports, transfers };
  }
  function structuredClone(value, options = {}) {
    const transfer = transferList(options);
    return transfer.length ? preparePost(value, transfer, true).commit(true).data : cloneGraph(value);
  }
  S.messageTransfer = { preparePost, receivePost, structuredClone };
  const portKey = {};
  const routes = new SafeMap();
  function route(id, frame, remote, outbound) {
    let queued = [], closed = false;
    const link = {
      receive: null, lost: null, reclaim: null,
      previous() { return ['port', remote, id]; },
      matches(source, token) { return frame === source && remote === token && !closed; },
      send(message) {
        if (closed) return false;
        if (remote === undefined) { arrayPush(queued, message); return true; }
        const transfer = message.transfers ?? [];
        if (!transfer.length) return n.portRelay(frame, remote, outbound, message.data);
        const pending = preparePost(message.data, transfer);
        const accepted = n.portRelay(frame, remote, outbound, pending.data, pending.ids);
        pending.commit(accepted);
        return accepted;
      },
      adopt(source, token) {
        frame = source; remote = token;
        const pending = queued; queued = null;
        if (closed) { n.portRelay(frame, remote, 'close', null); routes.delete(id); }
        else for (const message of pending) link.send(message);
      },
      close() {
        if (closed) return;
        closed = true; queued = [];
        if (remote !== undefined) { n.portRelay(frame, remote, 'close', null); routes.delete(id); }
      },
      disconnect() {
        closed = true; queued = [];
        routes.delete(id);
        link.lost?.();
      }
    };
    routes.set(id, link);
    return link;
  }
  H.port = (id, kind, wire, source, ids) => {
    const link = routes.get(id);
    if (!link) return;
    if (kind === 'adopt') link.adopt(source, wire);
    else if (kind === 'close') link.disconnect();
    else link.receive?.(receivePost(n.messageValue(wire), ids, source));
  };
  S.relays = {
    offer(id, descriptor, accepted) {
      if (accepted) descriptor.connect(route(id, undefined, undefined, 'deliver'));
      else descriptor.discard();
    },
    receive(type, id, source, local) {
      const link = route(local, source, id, 'send');
      const prior = typeof type === 'object' ? routes.get(type[1]) : null;
      if (prior?.reclaim && prior.matches(source, type[2])) {
        // Keep the original endpoint; the new relay only drains the former proxy's queue.
        const state = prior.reclaim();
        link.receive = message => state.accept(message);
        if (!n.portRelay(source, id, 'adopt', local)) link.disconnect();
        prior.close();
        return new MessagePort(portKey, state);
      }
      const value = type === 'port' || typeof type === 'object' ? remotePort(link) : loadStreams()(type, link);
      if (!n.portRelay(source, id, 'adopt', local)) link.disconnect();
      return value;
    }
  };
  function endpoint() {
    const state = {
      owner: null, peer: null, incoming: null, upstream: null,
      closed: false, started: false, scheduled: false, queue: [],
      send(message) {
        if (state.closed) return false;
        if (state.upstream) return state.upstream.send(message);
        if (!state.peer || state.peer.closed) return false;
        state.peer.accept(message); return true;
      },
      accept(message) {
        if (state.closed) return;
        if (state.incoming) state.incoming.send(message);
        else { arrayPush(state.queue, message); schedulePort(state); }
      },
      close() {
        if (state.closed) return;
        state.closed = true; state.queue.length = 0;
        if (state.peer) { state.peer.peer = null; state.peer = null; }
        state.upstream?.close(); state.incoming?.close();
      }
    };
    return state;
  }
  function schedulePort(state) {
    if (!state.started || !state.owner || state.scheduled || !state.queue.length) return;
    state.scheduled = true;
    macro(() => {
      state.scheduled = false;
      if (state.closed || !state.started || !state.owner || !state.queue.length) return;
      const { data, ports } = arrayShift(state.queue);
      emit(state.owner, 'message', { data, origin: '', ports });
      schedulePort(state);
    });
  }
  function remotePort(link) {
    const state = endpoint();
    state.upstream = link;
    link.receive = message => state.accept(message);
    link.lost = () => state.close();
    return new MessagePort(portKey, state);
  }
  let startPort;
  class MessagePort extends EventTarget {
    #state;
    constructor(key, state) {
      super();
      if (key !== portKey) throw new TypeError('Illegal constructor');
      this.#state = state; state.owner = this;
    }
    postMessage(value, options) {
      if (!arguments.length) throw new TypeError('A message is required');
      const state = this.#state, list = transferList(options);
      for (const port of list) if (port === this || port === state?.peer?.owner) throw fail('DataCloneError', 'Cannot transfer this port through itself');
      const message = preparePost(value, list, true).commit(true);
      state?.send(message);
    }
    start() { startPort(this); }
    close() { this.#state?.close(); }
    static {
      startPort = port => {
        const state = port.#state;
        if (state && !state.closed) { state.started = true; schedulePort(state); }
      };
      S.portTransfer = port => {
        if (port === null || typeof port !== 'object' || !(#state in port)) return null;
        const state = port.#state;
        function check() { if (!state || port.#state !== state) throw fail('DataCloneError', 'MessagePort is detached'); }
        function detach() { check(); port.#state = null; state.owner = null; state.started = false; }
        check();
        return {
          __proto__: null, type: 'port', wireType: state.upstream?.previous() ?? 'port', check,
          local() { detach(); return new MessagePort(portKey, state); },
          discard() { detach(); state.close(); },
          connect(link) {
            detach();
            state.incoming = link;
            link.receive = message => state.send(message);
            link.lost = () => state.close();
            link.reclaim = () => { state.incoming = null; link.lost = null; return state; };
            const queued = state.queue; state.queue = [];
            for (const message of queued) link.send(message);
            if (state.closed) link.close();
          }
        };
      };
    }
  }
  defHandler(MessagePort.prototype, ['message', 'messageerror']);
  const messageHandler = objectGetOwnPropertyDescriptor(MessagePort.prototype, 'onmessage');
  objectDefineProperty(MessagePort.prototype, 'onmessage', { ...messageHandler, set(handler) { reflectApply(messageHandler.set, this, [handler]); startPort(this); } });
  class MessageChannel {
    #one; #two;
    constructor() {
      const a = endpoint(), b = endpoint();
      a.peer = b; b.peer = a;
      this.#one = new MessagePort(portKey, a); this.#two = new MessagePort(portKey, b);
    }
    get port1() { return this.#one; }
    get port2() { return this.#two; }
  }
  const channels = new SafeMap();
  class BroadcastChannel extends EventTarget {
    #name; #closed = false; #origin;
    constructor(name) {
      super(); this.#name = text(name); this.#origin = n.origin();
      const top = n.win?.('top'), frame = top?.same ? top : n.win?.('parent');
      const other = frame?.same && frame.global && frame.global !== g ? frame.global.BroadcastChannel : null;
      if (other && other !== BroadcastChannel) return new other(this.#name);
      let members = channels.get(this.#name);
      if (!members) channels.set(this.#name, members = new SafeSet());
      members.add(this);
    }
    get name() { return this.#name; }
    close() {
      if (this.#closed) return;
      this.#closed = true;
      const members = channels.get(this.#name);
      members.delete(this);
      if (!members.size) channels.delete(this.#name);
    }
    postMessage(value) {
      if (this.#closed) throw fail('InvalidStateError');
      const data = structuredClone(value);
      for (const connection of channels.get(this.#name)) {
        if (connection === this) continue;
        const copy = structuredClone(data);
        macro(() => { if (!connection.#closed) emit(connection, 'message', { data: copy, origin: this.#origin }); });
      }
    }
  }
  defHandler(BroadcastChannel.prototype, ['message', 'messageerror']);
  for (const value of [MessageChannel, MessagePort, BroadcastChannel]) {
    objectDefineProperty(value.prototype, Symbol.toStringTag, { __proto__: null, value: value.name, configurable: true });
    objectDefineProperty(g, value.name, { __proto__: null, value, writable: true, configurable: true });
  }
})
