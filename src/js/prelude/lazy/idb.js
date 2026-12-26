(function (n, g, S) {
  'use strict';
  const {
    SafeMap, SafeSet, SafeWeakMap, arrayEvery, arrayFilter, arrayFrom, arrayIsArray, arrayMap, arrayPop,
    arrayPush, arrayShift, arraySome, arraySort, arraySplice, objectDefineProperty, objectFreeze, objectHasOwn
  } = S.primordials;
  const { Event, EventTarget, DOMException, dispatch, makeEvent, defHandler, macro } = S;
  const token = {}, dbs = new SafeWeakMap(), txs = new SafeWeakMap(), requests = new SafeWeakMap();
  const stores = new SafeWeakMap(), indexes = new SafeWeakMap(), cursors = new SafeWeakMap(), ranges = new SafeWeakMap();
  const exception = (name, message = '') => new DOMException(message, name);
  const need = (actual, count) => { if (actual < count) throw new TypeError('Not enough arguments'); };
  const guard = key => { if (key !== token) throw new TypeError('Illegal constructor'); };
  const emit = (target, name, init = {}, ctor) => dispatch(target, makeEvent(name, init, ctor));
  const clone = value => g.structuredClone(value);
  const arrayBuffer = value => value instanceof ArrayBuffer || ArrayBuffer.isView(value);
  const keyBytes = value => value instanceof ArrayBuffer ? new Uint8Array(value) : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  const rank = value => typeof value === 'number' ? 0 : value instanceof Date ? 1 : typeof value === 'string' ? 2 : arrayIsArray(value) ? 4 : 3;
  function normalizeKey(value) {
    function leaf(item) {
      if (typeof item === 'string' || typeof item === 'number' && !Number.isNaN(item)) return item === 0 ? 0 : item;
      if (item instanceof Date && !Number.isNaN(item.getTime())) return new Date(item.getTime());
      if (arrayBuffer(item)) { try { return keyBytes(item).slice().buffer; } catch (_) {} }
      throw exception('DataError', 'Invalid IndexedDB key');
    }
    if (!arrayIsArray(value)) return leaf(value);
    const result = [], pending = [{ source: value, result, i: 0 }], path = new SafeSet([value]);
    while (pending.length) {
      const current = pending[pending.length - 1];
      if (current.i >= current.source.length) { path.delete(current.source); arrayPop(pending); continue; }
      if (!objectHasOwn(current.source, current.i)) throw exception('DataError', 'Sparse array key');
      const item = current.source[current.i++];
      if (arrayIsArray(item)) {
        if (path.has(item)) throw exception('DataError', 'Cyclic array key');
        const next = [];
        path.add(item); arrayPush(current.result, next); arrayPush(pending, { source: item, result: next, i: 0 });
      } else arrayPush(current.result, leaf(item));
    }
    return result;
  }
  function cmp(a, b) {
    const pending = [];
    while (true) {
      const x = rank(a), y = rank(b);
      if (x !== y) return x < y ? -1 : 1;
      if (x === 4) arrayPush(pending, { a, b, i: 0 });
      else if (x === 3) {
        const aBytes = keyBytes(a), bBytes = keyBytes(b), end = Math.min(aBytes.length, bBytes.length);
        for (let i = 0; i < end; i++) if (aBytes[i] !== bBytes[i]) return aBytes[i] < bBytes[i] ? -1 : 1;
        if (aBytes.length !== bBytes.length) return aBytes.length < bBytes.length ? -1 : 1;
      } else {
        if (x === 1) { a = a.getTime(); b = b.getTime(); }
        if (a !== b) return a < b ? -1 : 1;
      }
      while (pending.length) {
        const current = pending[pending.length - 1];
        if (current.i < current.a.length && current.i < current.b.length) break;
        if (current.a.length !== current.b.length) return current.a.length < current.b.length ? -1 : 1;
        arrayPop(pending);
      }
      if (!pending.length) return 0;
      const current = pending[pending.length - 1]; a = current.a[current.i]; b = current.b[current.i++];
    }
  }
  function includes(range, key) {
    if (!range) return true;
    if (range.lower !== undefined) { const compare = cmp(key, range.lower); if (compare < 0 || !compare && range.lowerOpen) return false; }
    if (range.upper !== undefined) { const compare = cmp(key, range.upper); if (compare > 0 || !compare && range.upperOpen) return false; }
    return true;
  }
  function query(value, required) {
    if (ranges.has(value)) return ranges.get(value);
    if (value == null && !required) return null;
    const key = normalizeKey(value);
    return { lower: key, upper: key, lowerOpen: false, upperOpen: false };
  }
  class IDBKeyRange {
    constructor(key, range) { guard(key); ranges.set(this, range); }
    get lower() { return clone(ranges.get(this).lower); }
    get upper() { return clone(ranges.get(this).upper); }
    get lowerOpen() { return ranges.get(this).lowerOpen; }
    get upperOpen() { return ranges.get(this).upperOpen; }
    includes(key) { return includes(ranges.get(this), normalizeKey(key)); }
    static only(value) { const key = normalizeKey(value); return new IDBKeyRange(token, { lower: key, upper: key, lowerOpen: false, upperOpen: false }); }
    static lowerBound(value, open = false) { return new IDBKeyRange(token, { lower: normalizeKey(value), upper: undefined, lowerOpen: !!open, upperOpen: true }); }
    static upperBound(value, open = false) { return new IDBKeyRange(token, { lower: undefined, upper: normalizeKey(value), lowerOpen: true, upperOpen: !!open }); }
    static bound(lower, upper, lowerOpen = false, upperOpen = false) {
      lower = normalizeKey(lower); upper = normalizeKey(upper);
      const order = cmp(lower, upper);
      if (order > 0 || order === 0 && (lowerOpen || upperOpen)) throw exception('DataError', 'Invalid key range');
      return new IDBKeyRange(token, { lower, upper, lowerOpen: !!lowerOpen, upperOpen: !!upperOpen });
    }
  }
  class IDBVersionChangeEvent extends Event {
    constructor(type, init = {}) { super(type, init); this.oldVersion = Number(init.oldVersion ?? 0); this.newVersion = init.newVersion == null ? null : Number(init.newVersion); }
  }
  class IDBRequest extends EventTarget {
    constructor(key, state) { super(); guard(key); requests.set(this, state); }
    get result() { const state = requests.get(this); if (state.pending) throw exception('InvalidStateError'); return state.result; }
    get error() { const state = requests.get(this); if (state.pending) throw exception('InvalidStateError'); return state.error ?? null; }
    get source() { return requests.get(this).source ?? null; }
    get transaction() { return requests.get(this).tx?.object ?? null; }
    get readyState() { return requests.get(this).pending ? 'pending' : 'done'; }
  }
  class IDBOpenDBRequest extends IDBRequest {}
  defHandler(IDBRequest.prototype, ['success', 'error']);
  defHandler(IDBOpenDBRequest.prototype, ['blocked', 'upgradeneeded']);
  function finishRequest(object, result, error) {
    const request = requests.get(object);
    request.pending = false; request.result = result; request.error = error;
    return error ? emit(object, 'error', { bubbles: true, cancelable: true }) : emit(object, 'success');
  }
  class Names extends Array {
    item(index) { return this[Number(index) >>> 0] ?? null; }
    contains(name) { return this.includes(String(name)); }
  }
  const names = values => objectFreeze(arraySort(Names.from(values)));
  function validatePath(path) {
    if (arrayIsArray(path)) {
      const list = arrayFrom(path, String);
      if (!list.length) throw exception('SyntaxError', 'Invalid key path');
      for (const item of list) if (!pathSyntax(item)) throw exception('SyntaxError', 'Invalid key path');
      return list;
    }
    if (path !== null) { path = String(path); if (!pathSyntax(path)) throw exception('SyntaxError', 'Invalid key path'); }
    return path;
  }
  function pathSyntax(path) { return !path || arrayEvery(path.split('.'), field => /^[$_\p{ID_Start}][$_\u200c\u200d\p{ID_Continue}]*$/u.test(field)); }
  const own = (value, field) => objectHasOwn(value, field);
  function extract(value, path) {
    if (arrayIsArray(path)) return arrayMap(path, key => extract(value, key));
    if (path === '') return value;
    for (const field of path.split('.')) {
      if (typeof value === 'string' && field === 'length' || value instanceof g.Blob && (field === 'size' || field === 'type') || value instanceof g.File && (field === 'name' || field === 'lastModified')) value = value[field];
      else if (value !== null && typeof value === 'object' && own(value, field)) value = value[field];
      else return undefined;
    }
    return value;
  }
  function inject(value, path, key, test = false) {
    if (arrayIsArray(path) || !path) return false;
    const fields = path.split('.');
    for (let i = 0; i < fields.length; i++) {
      if (value === null || typeof value !== 'object') return false;
      const field = fields[i];
      if (i === fields.length - 1) { if (!test) objectDefineProperty(value, field, { __proto__: null, value: key, configurable: true, enumerable: true, writable: true }); return true; }
      if (!own(value, field)) {
        if (test) return true;
        objectDefineProperty(value, field, { __proto__: null, value: {}, configurable: true, enumerable: true, writable: true });
      }
      value = value[field];
    }
    return false;
  }
  function indexKeys(index, value) {
    const extracted = extract(value, index.keyPath);
    if (extracted === undefined) return [];
    const result = [];
    const multi = index.multiEntry && arrayIsArray(extracted);
    for (const item of multi ? extracted : [extracted]) {
      try { arrayPush(result, normalizeKey(item)); } catch (_) {}
    }
    if (multi && result.length > 1) {
      arraySort(result, cmp);
      return arrayFilter(result, (key, i) => i === 0 || cmp(key, result[i - 1]));
    }
    return result;
  }
  function sortedIndex(store, index) {
    if (index.cache?.revision === store.revision) return index.cache.rows;
    const rows = [];
    for (const record of store.rows) for (const key of indexKeys(index, record.value)) arrayPush(rows, { key, primary: record.key, value: record.value });
    arraySort(rows, (a, b) => cmp(a.key, b.key) || cmp(a.primary, b.primary));
    index.cache = { revision: store.revision, rows };
    return rows;
  }
  function lower(rows, key, open = false) {
    let a = 0, b = rows.length;
    while (a < b) {
      const i = a + Math.floor((b - a) / 2), order = cmp(rows[i].key, key);
      if (order < 0 || open && !order) a = i + 1; else b = i;
    }
    return a;
  }
  function storeCopy(store) {
    return { ...store, rows: store.rows.slice(), indexes: new SafeMap(arrayMap([...store.indexes], ([name, index]) => [name, { ...index, cache: undefined }])) };
  }
  function getStore(state) {
    const store = (state.tx.working || state.tx.record.stores).get(state.name);
    if (!store || store.id !== state.id) throw exception('InvalidStateError', 'Object store was deleted');
    return store;
  }
  function getIndex(state) {
    const index = getStore(state.store).indexes.get(state.name);
    if (!index || index.id !== state.id) throw exception('InvalidStateError', 'Index was deleted');
    return index;
  }
  function ensure(tx, write = false) {
    if (tx.finished || tx.abort || tx.commit) throw exception('TransactionInactiveError');
    if (write && tx.mode === 'readonly') throw exception('ReadOnlyError');
  }
  function upgrade(tx) { if (tx.mode !== 'versionchange' || tx.finished || tx.abort) throw exception('InvalidStateError'); }
  function pending(tx, operation) {
    arrayPush(tx.queue, operation);
    if (tx.record.active === tx) schedule(tx);
  }
  function request(tx, source, callback) {
    const request = new IDBRequest(token, { pending: true, tx, source });
    pending(tx, { request, callback });
    return request;
  }
  function schedule(tx) {
    if (tx.scheduled || tx.finished) return;
    tx.scheduled = true;
    macro(() => { tx.scheduled = false; step(tx); });
  }
  function nextTransaction(record) {
    if (record.active || !record.transactions.length) return;
    const tx = record.active = arrayShift(record.transactions);
    if (tx.mode !== 'readonly' && !tx.abort) {
      tx.working = new SafeMap(record.stores);
      for (const [name, store] of record.stores) if (tx.scope.has(name) || tx.mode === 'versionchange') tx.working.set(name, storeCopy(store));
    }
    schedule(tx);
  }
  function releaseConnection(db) {
    if (!db.close || db.transactions.size) return;
    db.record.connections.delete(db);
    scheduleFactory(db.record);
  }
  function complete(tx) {
    tx.finished = true;
    if (tx.abort) {
      while (tx.cursor < tx.queue.length) finishRequest(tx.queue[tx.cursor++].request, undefined, exception('AbortError'));
      emit(tx.object, 'abort', { bubbles: true });
      emit(tx.db.object, 'abort', { bubbles: true });
    } else {
      if (tx.working) tx.record.stores = tx.working;
      if (tx.mode === 'versionchange') tx.record.version = tx.version;
      emit(tx.object, 'complete');
    }
    tx.queue.length = 0;
    tx.db.transactions.delete(tx);
    tx.record.active = null;
    if (tx.open) {
      requests.get(tx.open).tx = null;
      macro(() => {
        if (tx.abort || tx.db.close) {
          tx.db.close = true; finishRequest(tx.open, undefined, exception('AbortError', 'Database upgrade aborted'));
        } else finishRequest(tx.open, tx.db.object);
        tx.record.factory.shift(); releaseConnection(tx.db); scheduleFactory(tx.record);
      });
    }
    releaseConnection(tx.db);
    nextTransaction(tx.record);
  }
  function step(tx) {
    if (tx.abort) { complete(tx); return; }
    if (tx.announce) {
      tx.announce = false;
      const request = requests.get(tx.open);
      request.pending = false; request.result = tx.db.object;
      emit(tx.open, 'upgradeneeded', { oldVersion: tx.record.version, newVersion: tx.version }, IDBVersionChangeEvent);
      schedule(tx); return;
    }
    if (tx.cursor === tx.queue.length) { complete(tx); return; }
    const operation = tx.queue[tx.cursor++];
    tx.queue[tx.cursor - 1] = undefined;
    let result, error;
    try { result = operation.callback(operation.request); } catch (problem) { error = problem; }
    const unhandled = finishRequest(operation.request, result, error);
    if (error) {
      const onTx = emit(tx.object, 'error', { bubbles: true, cancelable: true });
      const onDb = emit(tx.db.object, 'error', { bubbles: true, cancelable: true });
      if (unhandled && onTx && onDb && !tx.abort) { tx.abort = true; tx.error = error; }
    }
    schedule(tx);
  }
  class IDBTransaction extends EventTarget {
    constructor(key, state) { super(); guard(key); txs.set(this, state); }
    get db() { return txs.get(this).db.object; }
    get mode() { return txs.get(this).mode; }
    get durability() { return txs.get(this).durability; }
    get error() { return txs.get(this).error ?? null; }
    get objectStoreNames() { return names(txs.get(this).scope); }
    objectStore(name) {
      const tx = txs.get(this);
      if (tx.abort || tx.finished) throw exception('InvalidStateError');
      name = String(name);
      if (!tx.scope.has(name)) throw exception('NotFoundError');
      let state = tx.handles.get(name);
      if (!state) {
        const store = (tx.working || tx.record.stores).get(name);
        if (!store) throw exception('NotFoundError');
        state = { tx, name, id: store.id, indexes: new SafeMap() };
        state.object = new IDBObjectStore(token, state); tx.handles.set(name, state);
      }
      return state.object;
    }
    abort() {
      const tx = txs.get(this);
      if (tx.abort || tx.finished || tx.commit) throw exception('InvalidStateError');
      tx.abort = true;
      if (tx.record.active === tx) schedule(tx);
    }
    commit() { const tx = txs.get(this); if (tx.abort || tx.finished || tx.commit) throw exception('InvalidStateError'); tx.commit = true; }
  }
  defHandler(IDBTransaction.prototype, ['abort', 'complete', 'error']);
  function begin(db, scope, mode, durability, open, version) {
    const tx = { db, record: db.record, scope, mode, durability, open, version, queue: [], cursor: 0, handles: new SafeMap(), announce: !!open };
    tx.object = new IDBTransaction(token, tx); db.transactions.add(tx);
    arrayPush(tx.record.transactions, tx); nextTransaction(tx.record);
    return tx;
  }
  class IDBDatabase extends EventTarget {
    constructor(key, state) { super(); guard(key); dbs.set(this, state); }
    get name() { return dbs.get(this).record.name; }
    get version() { const state = dbs.get(this); return state.upgrade && !state.upgrade.finished ? state.upgrade.version : state.record.version; }
    get objectStoreNames() { const state = dbs.get(this); return names((state.upgrade && !state.upgrade.finished ? state.upgrade.working : state.record.stores).keys()); }
    createObjectStore(name, options = {}) {
      need(arguments.length, 1);
      const tx = dbs.get(this).upgrade;
      if (!tx) throw exception('InvalidStateError');
      upgrade(tx);
      name = String(name);
      const keyPath = validatePath(options.keyPath ?? null), autoIncrement = !!options.autoIncrement;
      if (tx.working.has(name)) throw exception('ConstraintError');
      if (autoIncrement && (keyPath === '' || arrayIsArray(keyPath))) throw exception('InvalidAccessError');
      tx.working.set(name, { name, id: {}, keyPath, autoIncrement, generator: 1, rows: [], revision: 0, indexes: new SafeMap() });
      tx.scope.add(name);
      return tx.object.objectStore(name);
    }
    deleteObjectStore(name) {
      need(arguments.length, 1);
      const tx = dbs.get(this).upgrade;
      if (!tx) throw exception('InvalidStateError');
      upgrade(tx); name = String(name);
      if (!tx.working.delete(name)) throw exception('NotFoundError');
      tx.scope.delete(name); tx.handles.delete(name);
    }
    transaction(storeNames, mode = 'readonly', options = {}) {
      need(arguments.length, 1);
      const db = dbs.get(this);
      if (db.close || db.upgrade && !db.upgrade.finished) throw exception('InvalidStateError');
      mode = String(mode);
      if (mode !== 'readonly' && mode !== 'readwrite') throw new TypeError('Invalid transaction mode');
      const durability = String(options.durability ?? 'default');
      if (!['default', 'strict', 'relaxed'].includes(durability)) throw new TypeError('Invalid durability');
      const scope = new SafeSet(typeof storeNames === 'string' ? [storeNames] : arrayFrom(storeNames, String));
      if (!scope.size) throw exception('InvalidAccessError');
      for (const name of scope) if (!db.record.stores.has(name)) throw exception('NotFoundError', 'No such object store: ' + name);
      return begin(db, scope, mode, durability).object;
    }
    close() { const state = dbs.get(this); state.close = true; releaseConnection(state); }
  }
  defHandler(IDBDatabase.prototype, ['abort', 'error', 'versionchange', 'close']);

  function prepareWrite(store, tx, value, supplied, cursorKey) {
    ensure(tx, true);
    if (store.keyPath !== null && supplied !== undefined && cursorKey === undefined) throw exception('DataError', 'Inline keys cannot be supplied');
    if (store.keyPath === null && supplied === undefined && !store.autoIncrement) throw exception('DataError', 'A key is required');
    const copy = clone(value);
    let key = supplied;
    if (store.keyPath !== null) {
      const derived = extract(copy, store.keyPath);
      if (derived !== undefined && !(arrayIsArray(store.keyPath) && derived.includes(undefined))) key = normalizeKey(derived);
      else if (cursorKey !== undefined || !store.autoIncrement || !inject(copy, store.keyPath, null, true)) throw exception('DataError', 'Cannot derive key');
      if (cursorKey !== undefined && cmp(key, cursorKey)) throw exception('DataError', 'Cursor update changed the primary key');
    } else if (key !== undefined) key = normalizeKey(key);
    return { copy, key };
  }
  function storeValue(store, prepared, overwrite) {
    const { copy } = prepared;
    let { key } = prepared;
    if (key === undefined) {
      if (!store.autoIncrement || store.generator > 2 ** 53) throw exception('ConstraintError', 'Key generator exhausted');
      key = store.generator;
      if (store.keyPath !== null) inject(copy, store.keyPath, key);
    }
    const i = lower(store.rows, key), exists = i < store.rows.length && cmp(store.rows[i].key, key) === 0;
    if (exists && !overwrite) throw exception('ConstraintError', 'Key already exists');
    for (const index of store.indexes.values()) if (index.unique) {
      const rows = sortedIndex(store, index);
      for (const candidate of indexKeys(index, copy)) {
        const pos = lower(rows, candidate);
        if (pos < rows.length && cmp(rows[pos].key, candidate) === 0 && cmp(rows[pos].primary, key) !== 0) throw exception('ConstraintError', 'Unique index key already exists');
      }
    }
    arraySplice(store.rows, i, exists ? 1 : 0, { key, value: copy });
    if (store.autoIncrement && typeof key === 'number' && key >= store.generator) store.generator = key >= 2 ** 53 ? Infinity : Math.floor(key) + 1;
    store.revision++;
    return clone(key);
  }
  function erase(store, range) {
    const a = range?.lower === undefined ? 0 : lower(store.rows, range.lower, range.lowerOpen);
    const b = range?.upper === undefined ? store.rows.length : lower(store.rows, range.upper, !range.upperOpen);
    if (b > a) { arraySplice(store.rows, a, b - a); store.revision++; }
  }
  const keyPathValue = path => arrayIsArray(path) ? path.slice() : path;
  class IDBObjectStore {
    constructor(key, state) { guard(key); stores.set(this, state); }
    get name() { return stores.get(this).name; }
    set name(value) {
      const state = stores.get(this), tx = state.tx, store = getStore(state);
      upgrade(tx); value = String(value);
      if (state.name === value) return;
      if (tx.working.has(value)) throw exception('ConstraintError');
      tx.working.delete(state.name); tx.scope.delete(state.name); tx.handles.delete(state.name);
      state.name = store.name = value;
      tx.working.set(value, store); tx.scope.add(value); tx.handles.set(value, state);
    }
    get keyPath() { return keyPathValue(getStore(stores.get(this)).keyPath); }
    get indexNames() { return names(getStore(stores.get(this)).indexes.keys()); }
    get transaction() { return stores.get(this).tx.object; }
    get autoIncrement() { return getStore(stores.get(this)).autoIncrement; }
    put(value, key) { need(arguments.length, 1); return put(this, value, key, true); }
    add(value, key) { need(arguments.length, 1); return put(this, value, key, false); }
    get(key) { need(arguments.length, 1); return readRecords(this, key, undefined, 'get'); }
    getKey(key) { need(arguments.length, 1); return readRecords(this, key, undefined, 'getKey'); }
    getAll(key, count) { return readRecords(this, key, count, 'getAll'); }
    getAllKeys(key, count) { return readRecords(this, key, count, 'getAllKeys'); }
    getAllRecords(options) { return readRecords(this, options ?? {}, undefined, 'getAllRecords'); }
    count(key) { return readRecords(this, key, undefined, 'count'); }
    openCursor(key, direction = 'next') { return openCursor(this, key, direction, false); }
    openKeyCursor(key, direction = 'next') { return openCursor(this, key, direction, true); }
    delete(key) {
      need(arguments.length, 1);
      const state = stores.get(this); getStore(state); ensure(state.tx, true);
      const range = query(key, true);
      return request(state.tx, this, () => erase(getStore(state), range));
    }
    clear() {
      const state = stores.get(this); getStore(state); ensure(state.tx, true);
      return request(state.tx, this, () => erase(getStore(state), null));
    }
    createIndex(name, path, options = {}) {
      need(arguments.length, 2);
      const state = stores.get(this), store = getStore(state);
      upgrade(state.tx); name = String(name);
      const keyPath = validatePath(path === null ? String(path) : path), unique = !!options.unique, multiEntry = !!options.multiEntry;
      if (multiEntry && arrayIsArray(keyPath)) throw exception('InvalidAccessError');
      if (store.indexes.has(name)) throw exception('ConstraintError');
      const index = { name, id: {}, keyPath, unique, multiEntry };
      store.indexes.set(name, index);
      if (unique) {
        const rows = sortedIndex(store, index);
        if (arraySome(rows, (entry, i) => i > 0 && cmp(rows[i - 1].key, entry.key) === 0)) { state.tx.abort = true; state.tx.error = exception('ConstraintError'); }
      }
      return this.index(name);
    }
    index(name) {
      need(arguments.length, 1);
      const state = stores.get(this), index = getStore(state).indexes.get(name = String(name));
      if (state.tx.finished) throw exception('InvalidStateError');
      if (!index) throw exception('NotFoundError');
      let handle = state.indexes.get(name);
      if (!handle) {
        handle = { name, id: index.id, store: state };
        handle.object = new IDBIndex(token, handle); state.indexes.set(name, handle);
      }
      return handle.object;
    }
    deleteIndex(name) {
      need(arguments.length, 1);
      const state = stores.get(this), store = getStore(state);
      upgrade(state.tx); name = String(name);
      if (!store.indexes.delete(name)) throw exception('NotFoundError');
      state.indexes.delete(name);
    }
  }
  function put(object, value, key, overwrite) {
    const state = stores.get(object), prepared = prepareWrite(getStore(state), state.tx, value, key);
    return request(state.tx, object, () => storeValue(getStore(state), prepared, overwrite));
  }
  class IDBIndex {
    constructor(key, state) { guard(key); indexes.set(this, state); }
    get name() { return indexes.get(this).name; }
    set name(value) {
      const state = indexes.get(this), index = getIndex(state), parent = getStore(state.store);
      upgrade(state.store.tx); value = String(value);
      if (state.name === value) return;
      if (parent.indexes.has(value)) throw exception('ConstraintError');
      parent.indexes.delete(state.name); state.store.indexes.delete(state.name);
      index.name = state.name = value; parent.indexes.set(value, index); state.store.indexes.set(value, state);
    }
    get objectStore() { return indexes.get(this).store.object; }
    get keyPath() { return keyPathValue(getIndex(indexes.get(this)).keyPath); }
    get multiEntry() { return getIndex(indexes.get(this)).multiEntry; }
    get unique() { return getIndex(indexes.get(this)).unique; }
    get(key) { need(arguments.length, 1); return readRecords(this, key, undefined, 'get'); }
    getKey(key) { need(arguments.length, 1); return readRecords(this, key, undefined, 'getKey'); }
    getAll(key, count) { return readRecords(this, key, count, 'getAll'); }
    getAllKeys(key, count) { return readRecords(this, key, count, 'getAllKeys'); }
    getAllRecords(options) { return readRecords(this, options ?? {}, undefined, 'getAllRecords'); }
    count(key) { return readRecords(this, key, undefined, 'count'); }
    openCursor(key, direction = 'next') { return openCursor(this, key, direction, false); }
    openKeyCursor(key, direction = 'next') { return openCursor(this, key, direction, true); }
  }
  function sourceOf(object) {
    const idx = indexes.get(object), store = idx ? idx.store : stores.get(object);
    getStore(store); if (idx) getIndex(idx);
    return { object, idx, store, tx: store.tx };
  }
  function rowsOf(source) { const store = getStore(source.store); return source.idx ? sortedIndex(store, getIndex(source.idx)) : store.rows; }
  function directionValue(direction) { direction = String(direction); if (!['next', 'nextunique', 'prev', 'prevunique'].includes(direction)) throw new TypeError('Invalid cursor direction'); return direction; }
  function countValue(count) {
    if (count === undefined) return Infinity;
    count = Math.trunc(Number(count));
    if (!(count >= 0 && count <= 4294967295)) throw new TypeError('Invalid count');
    return count || Infinity;
  }
  function readRecords(object, key, count, kind) {
    const source = sourceOf(object); ensure(source.tx);
    let direction = 'next';
    if (kind.startsWith('getAll') && key !== null && typeof key === 'object' && !ranges.has(key) && !arrayIsArray(key) && !(key instanceof Date) && !arrayBuffer(key)) {
      direction = directionValue(key.direction ?? 'next'); count = key.count; key = key.query;
    }
    count = countValue(count);
    const range = query(key, kind === 'get' || kind === 'getKey');
    return request(source.tx, object, () => {
      const rows = rowsOf(source);
      const a = range?.lower === undefined ? 0 : lower(rows, range.lower, range.lowerOpen);
      const b = range?.upper === undefined ? rows.length : lower(rows, range.upper, !range.upperOpen);
      if (kind === 'count') return b - a;
      if (kind === 'get' || kind === 'getKey') return a < b ? clone(kind === 'get' ? rows[a].value : rows[a].primary ?? rows[a].key) : undefined;
      const result = [], reverse = direction.startsWith('prev'), unique = direction.endsWith('unique');
      let previous;
      for (let i = reverse ? b - 1 : a; i >= a && i < b && result.length < count; i += reverse ? -1 : 1) {
        let row = rows[i];
        if (unique && previous !== undefined && cmp(previous, row.key) === 0) continue;
        previous = row.key;
        if (reverse && unique && source.idx) row = rows[lower(rows, row.key)];
        arrayPush(result, kind === 'getAll' ? clone(row.value) : kind === 'getAllKeys' ? clone(row.primary ?? row.key) : { key: clone(row.key), primaryKey: clone(row.primary ?? row.key), value: clone(row.value) });
      }
      return result;
    });
  }
  function checkCursor(state, write = false) {
    getStore(state.source.store); if (state.source.idx) getIndex(state.source.idx);
    ensure(state.source.tx, write);
    if (!state.got) throw exception('InvalidStateError', 'Cursor has no current row');
  }
  function seek(state, count, key, primary) {
    const rows = rowsOf(state.source), reverse = state.direction.startsWith('prev'), unique = state.direction.endsWith('unique');
    const a = state.range?.lower === undefined ? 0 : lower(rows, state.range.lower, state.range.lowerOpen);
    const b = state.range?.upper === undefined ? rows.length : lower(rows, state.range.upper, !state.range.upperOpen);
    const bound = key ?? state.current?.key;
    let start = reverse ? b - 1 : a;
    if (bound !== undefined) start = reverse ? Math.min(start, lower(rows, bound, true) - 1) : Math.max(start, lower(rows, bound));
    let previous = state.current?.key;
    for (let i = start; i >= a && i < b; i += reverse ? -1 : 1) {
      const row = rows[i], primaryKey = row.primary ?? row.key;
      if (state.current) {
        let order = cmp(row.key, state.current.key);
        if (!order && !unique) order = cmp(primaryKey, state.current.primary ?? state.current.key);
        if (reverse ? order >= 0 : order <= 0) continue;
      }
      if (key !== undefined && primary !== undefined && cmp(row.key, key) === 0) {
        const order = cmp(primaryKey, primary);
        if (reverse ? order > 0 : order < 0) continue;
      }
      if (unique && previous !== undefined && cmp(previous, row.key) === 0) continue;
      previous = row.key;
      if (--count) continue;
      state.current = reverse && unique && state.source.idx ? rows[lower(rows, row.key)] : row;
      state.got = true;
      state.key = clone(state.current.key); state.primary = clone(state.current.primary ?? state.current.key);
      if (!state.keysOnly) state.value = clone(state.current.value);
      return state.object;
    }
    state.current = undefined; state.got = false;
    state.key = state.primary = state.value = undefined;
    return null;
  }
  function continueCursor(state, count, key, primary) {
    state.got = false;
    const record = requests.get(state.request);
    record.pending = true; record.result = undefined; record.error = undefined;
    pending(state.source.tx, { request: state.request, callback: () => seek(state, count, key, primary) });
  }
  class IDBCursor {
    constructor(key, state) { guard(key); cursors.set(this, state); }
    get source() { return cursors.get(this).source.object; }
    get direction() { return cursors.get(this).direction; }
    get request() { return cursors.get(this).request; }
    get key() { return cursors.get(this).key; }
    get primaryKey() { return cursors.get(this).primary; }
    advance(count) {
      need(arguments.length, 1);
      count = Number(count);
      if (!Number.isFinite(count) || Math.trunc(count) <= 0 || count >= 4294967296) throw new TypeError('Invalid cursor advance count');
      const state = cursors.get(this); checkCursor(state); continueCursor(state, Math.trunc(count));
    }
    continue(key) {
      const state = cursors.get(this); checkCursor(state);
      if (key !== undefined) {
        key = normalizeKey(key);
        const order = cmp(key, state.current.key);
        if (state.direction.startsWith('prev') ? order >= 0 : order <= 0) throw exception('DataError', 'Cursor must move forward');
      }
      continueCursor(state, 1, key);
    }
    continuePrimaryKey(key, primaryKey) {
      need(arguments.length, 2);
      const state = cursors.get(this); checkCursor(state);
      if (!state.source.idx || state.direction.endsWith('unique')) throw exception('InvalidAccessError');
      key = normalizeKey(key); primaryKey = normalizeKey(primaryKey);
      const order = cmp(key, state.current.key) || cmp(primaryKey, state.current.primary);
      if (state.direction === 'prev' ? order >= 0 : order <= 0) throw exception('DataError', 'Cursor must move forward');
      continueCursor(state, 1, key, primaryKey);
    }
    update(value) {
      need(arguments.length, 1);
      const state = cursors.get(this); checkCursor(state, true);
      if (state.keysOnly) throw exception('InvalidStateError');
      const key = state.current.primary ?? state.current.key, store = state.source.store;
      const prepared = prepareWrite(getStore(store), state.source.tx, value, key, key);
      return request(state.source.tx, this, () => storeValue(getStore(store), prepared, true));
    }
    delete() {
      const state = cursors.get(this); checkCursor(state, true);
      if (state.keysOnly) throw exception('InvalidStateError');
      const range = query(state.current.primary ?? state.current.key, true);
      return request(state.source.tx, this, () => erase(getStore(state.source.store), range));
    }
  }
  class IDBCursorWithValue extends IDBCursor { get value() { return cursors.get(this).value; } }
  function openCursor(object, key, direction, keysOnly) {
    const source = sourceOf(object); ensure(source.tx);
    const state = { source, range: query(key, false), direction: directionValue(direction), keysOnly };
    state.object = keysOnly ? new IDBCursor(token, state) : new IDBCursorWithValue(token, state);
    state.request = request(source.tx, object, () => seek(state, 1));
    return state.request;
  }

  const catalogs = new SafeMap();
  function catalog(name) {
    let record = catalogs.get(name);
    if (!record) { record = { name, version: 0, stores: new SafeMap(), connections: new SafeSet(), transactions: [], factory: [] }; catalogs.set(name, record); }
    return record;
  }
  function connect(record) {
    const db = { record, transactions: new SafeSet(), close: false };
    db.object = new IDBDatabase(token, db); record.connections.add(db);
    return db;
  }
  function scheduleFactory(record) {
    if (!record.factory.length || record.scheduled) return;
    record.scheduled = true;
    macro(() => { record.scheduled = false; processFactory(record); });
  }
  function processFactory(record) {
    const operation = record.factory[0];
    if (!operation || operation.upgrading) return;
    const { request, deleting } = operation;
    const old = record.version, version = operation.version ?? (old || 1);
    if (!deleting && version < old) finishRequest(request, undefined, exception('VersionError'));
    else if (!deleting && version === old) finishRequest(request, connect(record).object);
    else {
      if (record.connections.size) {
        if (!operation.notified) {
          operation.notified = true;
          for (const connection of [...record.connections]) if (!connection.close) emit(connection.object, 'versionchange', { oldVersion: old, newVersion: deleting ? null : version }, IDBVersionChangeEvent);
        }
        if (record.connections.size) {
          if (!operation.blocked) { operation.blocked = true; emit(request, 'blocked', { oldVersion: old, newVersion: deleting ? null : version }, IDBVersionChangeEvent); }
          return;
        }
      }
      if (deleting) {
        record.version = 0; record.stores.clear();
        const state = requests.get(request); state.pending = false;
        emit(request, 'success', { oldVersion: old, newVersion: null }, IDBVersionChangeEvent);
      } else {
        const db = connect(record);
        operation.upgrading = true;
        const tx = begin(db, new SafeSet(record.stores.keys()), 'versionchange', 'default', request, version);
        db.upgrade = tx; requests.get(request).tx = tx;
        return;
      }
    }
    record.factory.shift();
    if (!record.version && !record.factory.length && !record.connections.size && catalogs.get(record.name) === record) catalogs.delete(record.name);
    scheduleFactory(record);
  }
  class IDBFactory {
    constructor(key) { guard(key); }
    open(name, version) {
      need(arguments.length, 1);
      name = String(name);
      if (version !== undefined) {
        version = Number(version);
        if (!Number.isFinite(version) || version < 1 || version > Number.MAX_SAFE_INTEGER) throw new TypeError('Invalid database version');
        version = Math.trunc(version);
      }
      const record = catalog(name), request = new IDBOpenDBRequest(token, { pending: true });
      record.factory.push({ request, version }); scheduleFactory(record);
      return request;
    }
    deleteDatabase(name) {
      need(arguments.length, 1);
      const record = catalog(String(name)), request = new IDBOpenDBRequest(token, { pending: true });
      record.factory.push({ request, deleting: true }); scheduleFactory(record);
      return request;
    }
    cmp(first, second) { need(arguments.length, 2); return cmp(normalizeKey(first), normalizeKey(second)); }
    async databases() { return arrayMap(arrayFilter([...catalogs.values()], record => record.version), ({ name, version }) => ({ name, version })); }
  }
  const top = n.win('top'), frame = top?.same ? top : n.win('parent');
  const shared = frame?.same && frame.global && frame.global !== g ? frame.global : null;
  for (const ctor of [IDBFactory, IDBDatabase, IDBTransaction, IDBObjectStore, IDBIndex, IDBRequest, IDBOpenDBRequest, IDBCursor, IDBCursorWithValue, IDBKeyRange, IDBVersionChangeEvent]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: ctor.name, configurable: true });
    objectDefineProperty(g, ctor.name, { __proto__: null, value: shared?.[ctor.name] || ctor, writable: true, configurable: true });
  }
  objectDefineProperty(g, 'indexedDB', { __proto__: null, value: shared?.indexedDB || new IDBFactory(token), configurable: true, writable: true });
})
