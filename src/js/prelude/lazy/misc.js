(function (n, g, S) {
  'use strict';
  const {
    NativeFinalizationRegistry,NativePromise,NativeProxy,NativeWeakRef,SafeMap,SafeSet,
    SafeWeakMap,arrayEvery,arrayFilter,arrayFind,arrayFrom,arrayIsArray,
    arrayMap,arrayPush,arraySome,arraySort,functionCall,objectAssign,
    objectDefineProperties,objectDefineProperty,objectEntries,objectFreeze,objectKeys,
    promiseAll,promiseCatch,promiseReject,promiseResolve,promiseThen,reflectGet,
    reflectHas,reflectOwnKeys,reflectSet,registryRegister,weakDeref
  } = S.primordials;
  const {makeDocument, markInertScripts, requireNode, nextTree} = S.domUtilities;
  const token = {};
  const fail = (name, text) => { throw new S.DOMException(text, name); };
  const mimeTypes = new SafeSet(['text/html', 'text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml']);
  class DOMParser {
    parseFromString(text, type) {
      type = String(type);
      if (!mimeTypes.has(type)) throw new TypeError('Unsupported parser MIME type');
      const id = n.parseDoc(String(text), type);
      if (!id) fail('SyntaxError', 'Unable to parse the document');
      const doc = makeDocument(id, type, n.loc());
      markInertScripts(id);
      return doc;
    }
  }
  class XMLSerializer {
    serializeToString(node) {
      if (node instanceof g.Attr) {
        return node.name + '="' + node.value.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;') + '"';
      }
      return n.xml(requireNode(node));
    }
  }
  const NodeFilter = function () { throw new TypeError('Illegal constructor'); };
  objectAssign(NodeFilter, {FILTER_ACCEPT:1, FILTER_REJECT:2, FILTER_SKIP:3, SHOW_ALL:0xffffffff,
    SHOW_ELEMENT:1, SHOW_ATTRIBUTE:2, SHOW_TEXT:4, SHOW_CDATA_SECTION:8, SHOW_ENTITY_REFERENCE:16, SHOW_ENTITY:32,
    SHOW_PROCESSING_INSTRUCTION:64, SHOW_COMMENT:128, SHOW_DOCUMENT:256, SHOW_DOCUMENT_TYPE:512, SHOW_DOCUMENT_FRAGMENT:1024, SHOW_NOTATION:2048});
  const data = new SafeWeakMap();
  function traversal(root, show, filter) {
    requireNode(root);
    return {root, whatToShow:Number(show) >>> 0, filter, filtering:false, current:root, before:true};
  }
  function accept(d, candidate) {
    if (!(d.whatToShow & (1 << (candidate.nodeType - 1)))) return NodeFilter.FILTER_SKIP;
    if (!d.filter) return NodeFilter.FILTER_ACCEPT;
    if (d.filtering) fail('InvalidStateError', 'The filter is already active');
    d.filtering = true;
    try { return Number(typeof d.filter === 'function' ? d.filter(candidate) : d.filter.acceptNode(candidate)) & 65535; }
    finally { d.filtering = false; }
  }
  function previousTree(node, root) {
    if (node === root) return null;
    let candidate = node.previousSibling;
    if (!candidate) return node.parentNode;
    while (candidate.lastChild) candidate = candidate.lastChild;
    return candidate;
  }
  function childWalk(d, forward, siblings) {
    const edge = forward ? 'firstChild' : 'lastChild', side = forward ? 'nextSibling' : 'previousSibling';
    let origin = d.current;
    let node = siblings ? origin === d.root ? null : origin[side] : origin[edge];
    while (true) {
      if (!node) {
        const parent = origin.parentNode;
        if (!siblings || origin === d.root || !parent || parent === d.root || accept(d, parent) === 1) return null;
        origin = parent;
        node = origin[side];
        continue;
      }
      const result = accept(d, node);
      if (result === 1) return d.current = node;
      if (result === 3 && node[edge]) { node = node[edge]; continue; }
      while (!node[side] && node.parentNode && node.parentNode !== origin && node.parentNode !== origin.parentNode) node = node.parentNode;
      node = node[side];
    }
  }
  class TreeWalker {
    constructor(key, root, show, filter) {
      if (key !== token) throw new TypeError('Illegal constructor');
      data.set(this, traversal(root, show, filter));
    }
    get root() { return data.get(this).root; }
    get whatToShow() { return data.get(this).whatToShow; }
    get filter() { return data.get(this).filter; }
    get currentNode() { return data.get(this).current; }
    set currentNode(node) { requireNode(node); data.get(this).current = node; }
    parentNode() {
      const d = data.get(this);
      for (let node = d.current; node && node !== d.root;) {
        node = node.parentNode;
        if (node && accept(d, node) === 1) return d.current = node;
      }
      return null;
    }
    firstChild() { return childWalk(data.get(this), true, false); }
    lastChild() { return childWalk(data.get(this), false, false); }
    previousSibling() { return childWalk(data.get(this), false, true); }
    nextSibling() { return childWalk(data.get(this), true, true); }
    nextNode() {
      const d = data.get(this);
      for (let node = nextTree(d.current, d.root); node;) {
        const result = accept(d, node);
        if (result === 1) return d.current = node;
        node = nextTree(node, d.root, result === 2);
      }
      return null;
    }
    previousNode() {
      const d = data.get(this), pending = [];
      let node = d.current;
      while (node && node !== d.root) {
        if (node.previousSibling) {
          node = node.previousSibling;
          arrayPush(pending, node);
          let last = null;
          while (pending.length) {
            const candidate = pending.pop(), status = accept(d, candidate);
            if (status === 1) last = candidate;
            if (status !== 2) for (let child = candidate.lastChild; child; child = child.previousSibling) arrayPush(pending, child);
          }
          if (last) return d.current = last;
        } else {
          node = node.parentNode;
          if (node && accept(d, node) === 1) return d.current = node;
        }
      }
      return null;
    }
  }
  class NodeIterator {
    constructor(key, root, show, filter) {
      if (key !== token) throw new TypeError('Illegal constructor');
      data.set(this, traversal(root, show, filter));
    }
    get root() { return data.get(this).root; }
    get whatToShow() { return data.get(this).whatToShow; }
    get filter() { return data.get(this).filter; }
    get referenceNode() { return data.get(this).current; }
    get pointerBeforeReferenceNode() { return data.get(this).before; }
    nextNode() {
      const d = data.get(this);
      for (let node = d.before ? d.current : nextTree(d.current,d.root); node; node = nextTree(node,d.root)) {
        if (accept(d, node) === 1) { d.before = false; return d.current = node; }
      }
      return null;
    }
    previousNode() {
      const d = data.get(this);
      for (let node = d.before ? previousTree(d.current,d.root) : d.current; node; node = previousTree(node,d.root)) {
        if (accept(d, node) === 1) { d.before = true; return d.current = node; }
      }
      return null;
    }
    detach() {}
  }
  const faceData = new SafeWeakMap(), fontSets = new SafeWeakMap(), documents = new SafeWeakMap();
  const unicodeSpace = /[ \t\r\n\f]+/g;
  const unquote = value => /^(["']).*\1$/s.test(value) ? value.slice(1,-1) : value;
  const familyKey = value => unquote(String(value).trim()).replace(unicodeSpace,' ').toLowerCase();
  const descriptors = {style:'normal', weight:'normal', stretch:'normal', unicodeRange:'U+0-10FFFF', variant:'normal',
    featureSettings:'normal', variationSettings:'normal', display:'auto', ascentOverride:'normal', descentOverride:'normal',
    lineGapOverride:'normal', sizeAdjust:'100%'};
  const descriptorNames = objectKeys(descriptors), cssDescriptors = {__proto__:null};
  for (let i = 0; i < descriptorNames.length; i++) {
    const name = descriptorNames[i];
    cssDescriptors[name.replace(/[A-Z]/g,c => '-' + c.toLowerCase())] = name;
  }
  function fontSource(value) {
    if (value instanceof ArrayBuffer || ArrayBuffer.isView(value)) return 'binary';
    const text = String(value).trim();
    return /^(?:(?:url|local)\s*\(|none$)/i.test(text) ? 'css' : null;
  }
  class FontFace {
    constructor(family, source, options = {}) {
      if (arguments.length < 2) throw new TypeError('FontFace requires a family and source');
      family = String(family).trim();
      const descriptorValues = {...descriptors};
      for (const name of objectKeys(descriptors)) if (options?.[name] !== undefined) descriptorValues[name] = String(options[name]).trim();
      const kind = fontSource(source);
      const data = {family,status:'unloaded',values:descriptorValues,sets:new SafeSet()};
      data.loaded = new NativePromise((resolve,reject) => { data.resolve = resolve; data.reject = reject; });
      faceData.set(this,data);
      if (!family || !kind) {
        data.status = 'error';
        data.reject(new S.DOMException('Invalid font family or source','SyntaxError'));
      } else if (kind === 'binary') this.load();
    }
    get family() { return faceData.get(this).family; }
    set family(value) {
      const family = String(value).trim();
      if (!family) fail('SyntaxError','Invalid font family');
      faceData.get(this).family = family;
    }
    get status() { return faceData.get(this).status; }
    get loaded() { return faceData.get(this).loaded; }
    load() {
      const data = faceData.get(this);
      if (data.status === 'unloaded') {
        data.status = 'loading';
        for (const set of data.sets) trackFont(set,this);
        g.queueMicrotask(() => {
          // A headless document has no font rasterizer or font resource requests.
          data.status = 'loaded';
          data.resolve(this);
        });
      }
      return data.loaded;
    }
  }
  for (let i = 0; i < descriptorNames.length; i++) {
    const name = descriptorNames[i];
    objectDefineProperty(FontFace.prototype,name,{
      get() { return faceData.get(this).values[name]; },
      set(value) { faceData.get(this).values[name] = String(value).trim(); },
      configurable:true, enumerable:true
    });
  }
  class FontFaceSetLoadEvent extends S.Event {
    constructor(type, init = {}) {
      super(type,init);
      objectDefineProperty(this,'fontfaces',{value:objectFreeze(arrayFrom(init?.fontfaces ?? [])),enumerable:true});
    }
  }
  function trackFont(set,face) {
    const d = fontSets.get(set);
    if (d.loading.has(face)) return;
    if (!d.loading.size) {
      d.ready = new NativePromise(resolve => { d.resolve = resolve; });
      d.finished.length = d.failed.length = 0;
      if (!d.startPending) {
        d.startPending = true;
        S.macro(() => {
          d.startPending = false;
          S.dispatch(set,new FontFaceSetLoadEvent('loading'));
        });
      }
    }
    d.loading.add(face);
    const finish = (success) => {
      if (!d.loading.delete(face)) return;
      arrayPush(success ? d.finished : d.failed, face);
      if (d.loading.size) return;
      d.resolve(set);
      const loaded = d.finished.splice(0), failed = d.failed.splice(0);
      S.macro(() => {
        S.dispatch(set,new FontFaceSetLoadEvent('loadingdone',{fontfaces:loaded}));
        if (failed.length) S.dispatch(set,new FontFaceSetLoadEvent('loadingerror',{fontfaces:failed}));
      });
    };
    promiseThen(face.loaded, () => finish(true), () => finish(false));
  }
  function fontFamilies(font) {
    const value = String(font).trim();
    const size = /(?:^|\s)(?:0|[+-]?(?:\d+\.?\d*|\.\d+)(?:px|pt|pc|cm|mm|q|in|em|rem|ex|rex|ch|rch|cap|rcap|ic|ric|lh|rlh|vw|vh|vi|vb|vmin|vmax|svw|svh|lvw|lvh|dvw|dvh|%)|xx-small|x-small|small|medium|large|x-large|xx-large|xxx-large|smaller|larger)(?=\s|\/|$)/i.exec(value);
    if (!size) fail('SyntaxError','Expected a CSS font shorthand');
    const families = value.slice(size.index + size[0].length).trim().replace(/^\/\s*[^\s]+\s*/,'');
    const parts = arrayMap(S.domUtilities.splitCSS(families,','), familyKey);
    if (!parts.length || arraySome(parts, part => !part)) fail('SyntaxError','Expected a font family');
    return parts;
  }
  function supportsFontText(face,text) {
    if (!text.length) return false;
    const ranges = [];
    for (const part of face.unicodeRange.split(',')) {
      const range = /^\s*u\+([0-9a-f?]{1,6})(?:-([0-9a-f]{1,6}))?\s*$/i.exec(part);
      if (!range) continue;
      const lo = parseInt(range[1].replace(/\?/g,'0'),16);
      const hi = parseInt(range[2] ?? range[1].replace(/\?/g,'f'),16);
      arrayPush(ranges, [lo,hi]);
    }
    if (!ranges.length) return true;
    for (const c of text) {
      const cp = c.codePointAt(0);
      if (arraySome(ranges, ([lo,hi]) => cp >= lo && cp <= hi)) return true;
    }
    return false;
  }
  function cssFaces(set) {
    const d = fontSets.get(set), next = new SafeMap();
    for (const sheet of d.doc.styleSheets) {
      if (sheet.disabled) continue;
      const rules = S.domUtilities.sheetRules(sheet), pending = [rules[Symbol.iterator]()];
      while (pending.length) {
        const current = pending[pending.length - 1].next();
        if (current.done) { pending.pop(); continue; }
        const rule = current.value.trim(), brace = rule.indexOf('{');
        if (brace < 0) continue;
        const head = rule.slice(0,brace).trim(), body = rule.slice(brace+1,rule.lastIndexOf('}'));
        if (head.toLowerCase() === '@font-face') {
          let face = d.css.get(rule);
          if (!face) {
            let family, source;
            const values = {};
            for (const part of S.domUtilities.splitCSS(body,';')) {
              const colon = part.indexOf(':');
              if (colon < 0) continue;
              const key = part.slice(0,colon).trim().toLowerCase(), value = part.slice(colon+1).trim();
              if (key === 'font-family') family = unquote(value);
              else if (key === 'src') source = value;
              else {
                const name = cssDescriptors[key.startsWith('font-') ? key.slice(5) : key];
                if (name) values[name] = value;
              }
            }
            if (!family || !source || !fontSource(source)) continue;
            face = new FontFace(family,source,values);
            faceData.get(face).sets.add(set);
          }
          next.set(rule,face);
        } else if (/^@(?:media|supports|layer)\b/i.test(head) &&
          (!/^@media\b/i.test(head) || n.media(head.slice(6).trim()))) {
          arrayPush(pending, S.domUtilities.splitCSS(body,'}')[Symbol.iterator]());
        }
      }
    }
    for (const [rule,face] of d.css) if (!next.has(rule)) faceData.get(face).sets.delete(set);
    d.css = next;
    return next.values();
  }
  class FontFaceSet extends S.EventTarget {
    constructor(key, doc) {
      super();
      if (key !== token) throw new TypeError('Illegal constructor');
      fontSets.set(this,{doc,faces:new SafeSet(),css:new SafeMap(),loading:new SafeSet(),finished:[],failed:[],ready:promiseResolve(this)});
    }
    get ready() { return fontSets.get(this).ready; }
    get status() { return fontSets.get(this).loading.size ? 'loading' : 'loaded'; }
    get size() { const d = fontSets.get(this); cssFaces(this); return d.css.size + d.faces.size; }
    add(face) {
      const data = faceData.get(face);
      if (!data) throw new TypeError('Expected a FontFace');
      const d = fontSets.get(this);
      for (const css of cssFaces(this)) if (css === face) fail('InvalidModificationError','The font is connected to CSS');
      d.faces.add(face); data.sets.add(this);
      if (data.status === 'loading') trackFont(this,face);
      return this;
    }
    delete(face) {
      if (!fontSets.get(this).faces.delete(face)) return false;
      faceData.get(face).sets.delete(this);
      return true;
    }
    clear() { for (const face of fontSets.get(this).faces) this.delete(face); }
    has(face) {
      if (fontSets.get(this).faces.has(face)) return true;
      for (const css of cssFaces(this)) if (css === face) return true;
      return false;
    }
    *values() { yield* cssFaces(this); yield* fontSets.get(this).faces; }
    keys() { return this.values(); }
    *entries() { for (const face of this.values()) yield [face,face]; }
    [Symbol.iterator]() { return this.values(); }
    forEach(callback, thisArg) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      for (const face of this.values()) functionCall(callback, thisArg, face, face, this);
    }
    check(font,text = ' ') { return arrayEvery(matchingFonts(this,font,text), face => face.status === 'loaded'); }
    load(font,text = ' ') {
      try { return promiseAll(arrayMap(matchingFonts(this,font,text), face => face.load())); }
      catch (error) { return promiseReject(error); }
    }
  }
  function matchingFonts(set,font,text) {
    const names = new SafeSet(fontFamilies(font));
    const matches = [];
    text = String(text);
    for (const face of set) if (names.has(familyKey(face.family)) && supportsFontText(face,text)) arrayPush(matches, face);
    return matches;
  }
  S.defHandler(FontFaceSet.prototype,'loading loadingdone loadingerror');
  function fonts(doc) {
    let set = documents.get(doc);
    if (!set) { set = new FontFaceSet(token,doc); documents.set(doc,set); }
    return set;
  }

  const trackLists = new SafeWeakMap(), cueLists = new SafeWeakMap(), mediaTracks = new SafeWeakMap(), elementTracks = new SafeWeakMap();
  const textTracks = new SafeWeakMap(), cues = new SafeWeakMap(), ranges = new SafeWeakMap();
  const textKinds = ['subtitles','captions','descriptions','chapters','metadata'];
  const index = key => typeof key === 'string' && /^(?:0|[1-9][0-9]*)$/.test(key) && +key < 4294967295 ? +key : -1;
  function entries(target, get, data, info) {
    const proxy = new NativeProxy(target,{
      get(obj,key,receiver) { const i = index(key); return i < 0 ? reflectGet(obj,key,receiver) : get()[i]; },
      has(obj,key) { const i = index(key); return i < 0 ? reflectHas(obj,key) : i < get().length; },
      getOwnPropertyDescriptor(obj,key) {
        const i = index(key);
        if (i < 0) return Reflect.getOwnPropertyDescriptor(obj,key);
        const values = get();
        return i < values.length ? {value:values[i],writable:false,enumerable:true,configurable:true} : undefined;
      },
      ownKeys(obj) { return reflectOwnKeys(obj).concat(arrayMap(get(), (_,i) => String(i))); },
      set(obj,key,value,receiver) { return index(key) < 0 && reflectSet(obj,key,value,receiver); },
      preventExtensions() { return false; }
    });
    data.set(target,info); data.set(proxy,info);
    return proxy;
  }
  class TrackEvent extends S.Event {
    constructor(type,init = {}) {
      super(type,init);
      objectDefineProperty(this,'track',{value:init?.track ?? null,enumerable:true});
    }
  }
  class TrackList extends S.EventTarget {
    constructor(key) { super(); if (key !== token) throw new TypeError('Illegal constructor'); }
    get length() { return trackLists.get(this).read().length; }
    getTrackById(id) { id = String(id); return arrayFind(trackLists.get(this).read(), track => track.id === id) ?? null; }
    [Symbol.iterator]() { return trackLists.get(this).read()[Symbol.iterator](); }
  }
  S.defHandler(TrackList.prototype,'change addtrack removetrack');
  class AudioTrackList extends TrackList {}
  class VideoTrackList extends TrackList {}
  class TextTrackList extends TrackList {}
  class TextTrackCueList {
    constructor(key) { if (key !== token) throw new TypeError('Illegal constructor'); }
    get length() { return cueLists.get(this).length; }
    getCueById(id) { id = String(id); return arrayFind(cueLists.get(this), cue => cue.id === id) ?? null; }
    [Symbol.iterator]() { return cueLists.get(this)[Symbol.iterator](); }
  }
  function trackListFor(kind,read) {
    const cls = kind === 'text' ? TextTrackList : kind === 'audio' ? AudioTrackList : VideoTrackList;
    return entries(new cls(token),read,trackLists,{read});
  }
  function cueListFor(list) {
    return entries(new TextTrackCueList(token),() => list,cueLists,list);
  }
  function fixCueOrder(list) { arraySort(list, (a,b) => a.startTime - b.startTime || b.endTime - a.endTime); }
  class TextTrackCue extends S.EventTarget {
    constructor(key) {
      super(); if (key !== token) throw new TypeError('Illegal constructor');
      cues.set(this,{track:null,id:'',pauseOnExit:false,startTime:0,endTime:0});
    }
    get track() { return cues.get(this).track; }
    get id() { return cues.get(this).id; }
    set id(value) { cues.get(this).id = String(value); }
    get startTime() { return cues.get(this).startTime; }
    set startTime(value) { setCueTime(this,'startTime',value); }
    get endTime() { return cues.get(this).endTime; }
    set endTime(value) { setCueTime(this,'endTime',value); }
    get pauseOnExit() { return cues.get(this).pauseOnExit; }
    set pauseOnExit(value) { cues.get(this).pauseOnExit = !!value; }
  }
  function setCueTime(cue,field,value) {
    value = Number(value);
    if (!Number.isFinite(value)) throw new TypeError('Cue time must be finite');
    const d = cues.get(cue);
    d[field] = value;
    if (d.track) {
      const t = textTracks.get(d.track);
      fixCueOrder(t.cues);
      updateActive(d.track,t);
    }
  }
  S.defHandler(TextTrackCue.prototype,'enter exit');
  class VTTCue extends TextTrackCue {
    constructor(start,end,text) {
      super(token);
      if (arguments.length < 3) throw new TypeError('VTTCue requires a start, end, and text');
      this.startTime = start; this.endTime = end; this.text = String(text);
      this.region = null; this.vertical = ''; this.snapToLines = true; this.line = 'auto'; this.lineAlign = 'start';
      this.position = 'auto'; this.positionAlign = 'auto'; this.size = 100; this.align = 'center';
    }
    getCueAsHTML() {
      const doc = cues.get(this).track && textTracks.get(cues.get(this).track).media?.ownerDocument || g.document;
      const fragment = doc.createDocumentFragment(), stack = [[fragment,'']];
      const source = String(this.text);
      for (const part of source.match(/<[^>]*>|[^<]+|</g) || []) {
        const [parent,currentTag] = stack[stack.length-1];
        const m = /^<(\/?)(b|i|u|ruby|rt|c|v|lang)(?:\.([^ >]+))?(?:\s+([^>]*))?>$/.exec(part);
        if (m) {
          const kind = m[2];
          if (m[1]) { if (currentTag === kind) stack.pop(); continue; }
          if (kind === 'rt' && currentTag !== 'ruby') continue;
          const node = doc.createElement(kind === 'c' || kind === 'v' || kind === 'lang' ? 'span' : kind);
          if (m[3]) node.className = m[3].replace(/\./g,' ');
          if (kind === 'v' && m[4]) node.title = m[4];
          if (kind === 'lang' && m[4]) node.lang = m[4];
          parent.appendChild(node);
          arrayPush(stack, [node,kind]);
        } else if (!part.startsWith('<') || part === '<') {
          parent.appendChild(doc.createTextNode(part.replace(/&(amp|lt|gt|lrm|rlm|nbsp);/g,(_,name) =>
            ({amp:'&',lt:'<',gt:'>',lrm:'\u200e',rlm:'\u200f',nbsp:'\u00a0'})[name])));
        }
      }
      return fragment;
    }
  }
  class VTTRegion {
    constructor() {
      this.id = ''; this.width = 100; this.lines = 3; this.regionAnchorX = 0; this.regionAnchorY = 100;
      this.viewportAnchorX = 0; this.viewportAnchorY = 100; this.scroll = '';
    }
  }
  class TextTrack extends S.EventTarget {
    constructor(key,attrs) {
      super(); if (key !== token) throw new TypeError('Illegal constructor');
      textTracks.set(this,{...attrs,cues:[],active:[],mode:'disabled'});
    }
    get kind() { const d = textTracks.get(this); return d.element?.kind ?? d.kind; }
    get label() { const d = textTracks.get(this); return d.element?.label ?? d.label; }
    get language() { const d = textTracks.get(this); return d.element?.srclang ?? d.language; }
    get id() { return textTracks.get(this).element?.id ?? ''; }
    get inBandMetadataTrackDispatchType() { return ''; }
    get mode() { return textTracks.get(this).mode; }
    set mode(value) {
      value = String(value);
      if (value !== 'disabled' && value !== 'hidden' && value !== 'showing') throw new TypeError('Invalid text track mode');
      const d = textTracks.get(this);
      if (d.mode === value) return;
      d.mode = value;
      if (value !== 'disabled' && d.element) loadTrack(d.element,this);
      updateActive(this,d);
      const list = d.media && mediaTracks.get(d.media)?.text;
      if (list) S.macro(() => S.dispatch(list,new S.Event('change')));
    }
    get cues() {
      const d = textTracks.get(this);
      return d.mode === 'disabled' ? null : d.cueList ??= cueListFor(d.cues);
    }
    get activeCues() {
      const d = textTracks.get(this);
      if (d.mode === 'disabled') return null;
      updateActive(this,d);
      return d.activeList ??= cueListFor(d.active);
    }
    addCue(cue) {
      const c = cues.get(cue);
      if (!c) throw new TypeError('Expected a TextTrackCue');
      if (c.track === this) return;
      if (c.track) c.track.removeCue(cue);
      const d = textTracks.get(this);
      c.track = this; arrayPush(d.cues, cue);
      fixCueOrder(d.cues); updateActive(this,d);
    }
    removeCue(cue) {
      const c = cues.get(cue);
      if (!c || c.track !== this) fail('NotFoundError','The cue does not belong to this text track');
      const d = textTracks.get(this);
      c.track = null; d.cues.splice(d.cues.indexOf(cue),1);
      updateActive(this,d);
    }
  }
  S.defHandler(TextTrack.prototype,'cuechange');
  function updateActive(track,d) {
    let next = [];
    if (d.mode !== 'disabled' && d.media && d.cues.length) {
      const time = d.media.currentTime;
      next = arrayFilter(d.cues, cue => cue.startTime <= time && time < cue.endTime);
    }
    if (next.length === d.active.length && arrayEvery(next, (cue,i) => cue === d.active[i])) return;
    const before = d.active.slice();
    d.active.length = 0;
    for (const cue of next) arrayPush(d.active, cue);
    S.macro(() => {
      for (const cue of before) if (!next.includes(cue)) S.dispatch(cue,new S.Event('exit'));
      for (const cue of next) if (!before.includes(cue)) S.dispatch(cue,new S.Event('enter'));
      S.dispatch(track,new S.Event('cuechange'));
      if (d.element) S.dispatch(d.element,new S.Event('cuechange'));
    });
  }
  function trackFor(element) {
    let d = elementTracks.get(element);
    if (!d) {
      const media = element.parentElement;
      const track = new TextTrack(token,{element,media:media instanceof g.HTMLMediaElement ? media : null});
      d = {track,state:0};
      elementTracks.set(element,d);
      if (element.default && media instanceof g.HTMLMediaElement) track.mode = element.kind === 'metadata' ? 'hidden' : 'showing';
    }
    return d.track;
  }
  function parseTime(text) {
    const m = /^(?:(\d+):)?([0-5]\d):([0-5]\d)\.(\d{3})$/.exec(text);
    return m ? (+m[1] || 0) * 3600 + +m[2] * 60 + +m[3] + +m[4] / 1000 : NaN;
  }
  function parseVTT(source) {
    const lines = String(source).replace(/^\uFEFF/,'').split(/\r\n|\r|\n/);
    if (!/^WEBVTT(?:[ \t]|$)/.test(lines[0])) fail('SyntaxError','Expected a WebVTT file');
    const result = [];
    let i = 1;
    while (i < lines.length && lines[i].trim()) i++;
    while (i < lines.length) {
      while (i < lines.length && !lines[i].trim()) i++;
      const from = i;
      while (i < lines.length && lines[i].trim()) i++;
      if (i === from || /^(?:NOTE(?:[ \t]|$)|STYLE$|REGION$)/.test(lines[from])) continue;
      const timing = lines[from].includes('-->') ? from : from+1;
      const m = /^\s*(\S+)\s+-->\s+(\S+)(.*)$/.exec(lines[timing] ?? '');
      if (!m || timing >= i) continue;
      const start = parseTime(m[1]), end = parseTime(m[2]);
      if (!Number.isFinite(start) || !Number.isFinite(end) || start >= end) continue;
      const cue = new VTTCue(start,end,lines.slice(timing+1,i).join('\n'));
      if (timing !== from) cue.id = lines[from];
      for (const setting of m[3].trim().split(unicodeSpace)) {
        const at = setting.indexOf(':');
        if (at < 0) continue;
        const key = setting.slice(0,at), value = setting.slice(at+1), percent = parseFloat(value);
        if (key === 'vertical' && (value === 'rl' || value === 'lr')) cue.vertical = value;
        if (key === 'align' && /^(start|center|end|left|right)$/.test(value)) cue.align = value;
        if (key === 'size' && value.endsWith('%') && percent >= 0 && percent <= 100) cue.size = percent;
        if (key === 'position' && /%($|,)/.test(value) && percent >= 0 && percent <= 100) {
          cue.position = percent; if (value.includes(',')) cue.positionAlign = value.split(',')[1];
        }
        if (key === 'line' && Number.isFinite(percent)) {
          cue.line = percent; cue.snapToLines = !/%($|,)/.test(value);
          if (value.includes(',')) cue.lineAlign = value.split(',')[1];
        }
      }
      arrayPush(result, cue);
    }
    return result;
  }
  function loadTrack(element,track) {
    const d = elementTracks.get(element), t = textTracks.get(track), url = element.src;
    if (!t.media || !url || d.src === url || t.mode === 'disabled') return;
    d.src = url; d.state = 1;
    const request = {};
    d.request = request;
    for (const cue of t.cues) cues.get(cue).track = null;
    t.cues.length = 0; updateActive(track,t);
    const requestFailed = () => {
      if (d.request !== request) return;
      d.state = 3; S.dispatch(element,new S.Event('error'));
    };
    promiseCatch(promiseThen(promiseThen(promiseThen(promiseResolve(), () => g.fetch(url,{credentials:t.media.crossOrigin === 'use-credentials' ? 'include' : 'same-origin',
      mode:t.media.crossOrigin === null ? 'same-origin' : 'cors'})), response => {
      if (!response.ok) throw new S.DOMException('Failed to load text track','NetworkError');
      return response.text();
    }), source => {
      if (d.request !== request) return;
      const parsed = parseVTT(source);
      for (const cue of parsed) { cues.get(cue).track = track; arrayPush(t.cues, cue); }
      fixCueOrder(t.cues); updateActive(track,t);
      d.state = 2; S.dispatch(element,new S.Event('load'));
    }), requestFailed);
  }
  function tracksFor(media) {
    let d = mediaTracks.get(media);
    if (!d) {
      d = {items:[],added:[],initialized:false};
      mediaTracks.set(media,d);
    }
    return d;
  }
  function syncTextTracks(media,d) {
    const nodes = n.els(S.unwrap(media)), current = [];
    for (const id of nodes) if (n.name(id) === 'track') {
      const track = trackFor(S.wrap(id)), data = textTracks.get(track);
      if (data.media !== media) {
        data.media = media;
        if (data.element.default && data.mode === 'disabled') track.mode = track.kind === 'metadata' ? 'hidden' : 'showing';
      }
      if (data.mode !== 'disabled') loadTrack(data.element,track);
      arrayPush(current, track);
    }
    for (const track of d.added) arrayPush(current, track);
    if (d.items.length === current.length && arrayEvery(d.items, (track,i) => current[i] === track)) return d.items;
    const before = d.items;
    d.items = current;
    if (d.initialized) {
      for (const track of before) if (!current.includes(track)) {
        const data = textTracks.get(track);
        if (data.media === media) data.media = null;
        S.macro(() => S.dispatch(d.text,new TrackEvent('removetrack',{track})));
      }
      for (const track of current) if (!before.includes(track)) S.macro(() => S.dispatch(d.text,new TrackEvent('addtrack',{track})));
    }
    return d.items;
  }
  class TimeRanges {
    constructor(key,values) {
      if (key !== token) throw new TypeError('Illegal constructor');
      ranges.set(this,values);
    }
    get length() { return ranges.get(this).length; }
    start(index) { return rangeTime(this,index,0); }
    end(index) { return rangeTime(this,index,1); }
  }
  function rangeTime(target,index,edge) {
    const range = ranges.get(target)[Number(index) >>> 0];
    if (!range) fail('IndexSizeError','The time range index is out of bounds');
    return range[edge];
  }
  const empty = objectFreeze([]);
  function tracks(media,kind) {
    const d = tracksFor(media);
    if (d[kind]) return d[kind];
    if (kind !== 'text') return d[kind] = trackListFor(kind,() => empty);
    d.text = trackListFor(kind,() => syncTextTracks(media,d));
    syncTextTracks(media,d); d.initialized = true;
    return d.text;
  }
  function addTextTrack(media,kind,label,language) {
    kind = String(kind);
    if (!textKinds.includes(kind)) throw new TypeError('Invalid text track kind');
    const track = new TextTrack(token,{media,kind,label:String(label),language:String(language)});
    textTracks.get(track).mode = 'hidden';
    const d = tracksFor(media);
    tracks(media,'text');
    arrayPush(d.added, track); syncTextTracks(media,d);
    return track;
  }
  S.media = {track:trackFor, tracks, addTextTrack, readyState(element) { return elementTracks.get(element)?.state ?? 0; },
    timeRanges(values) { return new TimeRanges(token,values); },
    changed(media) { const d = mediaTracks.get(media); if (d?.text) syncTextTracks(media,d); },
    timeChanged(media) {
      const d = mediaTracks.get(media);
      if (d?.text) for (const track of d.items) updateActive(track,textTracks.get(track));
    },
    sourceChanged(element) {
      const d = elementTracks.get(element);
      if (!d) return;
      d.src = undefined; d.request = null; d.state = 0;
      const track = d.track, t = textTracks.get(track);
      for (const cue of t.cues) cues.get(cue).track = null;
      t.cues.length = 0; updateActive(track,t);
      if (t.mode !== 'disabled') loadTrack(element,track);
    }
  };
  const effectData = new SafeWeakMap(), animationData = new SafeWeakMap(), timelineData = new SafeWeakMap();
  const docTimelines = new SafeWeakMap(), liveAnimations = new SafeSet();
  const animationRegistry = new NativeFinalizationRegistry(ref => liveAnimations.delete(ref));
  const initialTiming = objectFreeze({delay:0,endDelay:0,fill:'auto',iterationStart:0,iterations:1,duration:'auto',direction:'normal',easing:'linear'});
  const timingModes = {fill:['auto','none','forwards','backwards','both'],direction:['normal','reverse','alternate','alternate-reverse']};
  function timingOf(options, old = initialTiming) {
    const timing = {...old};
    if (typeof options === 'number') options = {duration:options};
    for (const key of objectKeys(initialTiming)) if (options?.[key] !== undefined) {
      const value = options[key];
      if (timingModes[key]) {
        timing[key] = String(value);
        if (!timingModes[key].includes(timing[key])) throw new TypeError('Invalid animation ' + key);
      } else if (key === 'easing' || (key === 'duration' && value === 'auto')) timing[key] = String(value);
      else {
        const numeric = Number(value);
        if (Number.isNaN(numeric) || !Number.isFinite(numeric) && key !== 'iterations' && key !== 'duration' ||
            numeric < 0 && key !== 'delay' && key !== 'endDelay') throw new TypeError('Invalid animation ' + key);
        timing[key] = numeric;
      }
    }
    return timing;
  }
  function span(timing) {
    const duration = timing.duration === 'auto' ? 0 : timing.duration;
    const activeDuration = duration && timing.iterations ? duration * timing.iterations : 0;
    return {duration,activeDuration,endTime:Math.max(0,timing.delay + activeDuration + timing.endDelay)};
  }
  class AnimationEffect {
    constructor(key, timing) {
      if (key !== token) throw new TypeError('Illegal constructor');
      effectData.set(this,{timing});
    }
    getTiming() { return {...effectData.get(this).timing}; }
    updateTiming(options) {
      const d = effectData.get(this);
      d.timing = timingOf(options,d.timing);
      if (d.animation) scheduleAnimation(d.animation,animationData.get(d.animation));
    }
    getComputedTiming() {
      const d = effectData.get(this), timing = d.timing, bounds = span(timing);
      const localTime = d.animation?.currentTime ?? null;
      let progress = null, currentIteration = null;
      const fill = timing.fill === 'auto' ? 'none' : timing.fill;
      if (localTime !== null) {
        const local = localTime - timing.delay;
        if (local >= 0 && local < bounds.activeDuration || local < 0 && (fill === 'backwards' || fill === 'both') ||
            local >= bounds.activeDuration && (fill === 'forwards' || fill === 'both')) {
          const overall = timing.iterationStart + (bounds.duration ? Math.max(0,Math.min(bounds.activeDuration,local)) / bounds.duration : timing.iterations);
          progress = overall % 1 || (overall && local >= bounds.activeDuration ? 1 : 0);
          currentIteration = Math.floor(overall) - (progress === 1 ? 1 : 0);
          const reverse = timing.direction === 'reverse' || timing.direction === 'alternate' && currentIteration % 2 === 1 ||
            timing.direction === 'alternate-reverse' && currentIteration % 2 === 0;
          if (reverse) progress = 1 - progress;
        }
      }
      return {...timing,...bounds,fill,localTime,progress,currentIteration};
    }
  }
  function keyframeList(input) {
    if (input == null) return [];
    let frames;
    if (typeof input[Symbol.iterator] === 'function') frames = arrayFrom(input,frame => ({...frame}));
    else {
      frames = [];
      for (const key of objectKeys(input)) {
        const values = arrayIsArray(input[key]) ? input[key] : [input[key]];
        if (key === 'offset' || key === 'easing' || key === 'composite') continue;
        for (let i = 0; i < values.length; i++) {
          const offset = values.length === 1 ? 1 : i / (values.length - 1);
          let frame = arrayFind(frames, entry => entry.offset === offset);
          if (!frame) { frame = {offset}; arrayPush(frames, frame); }
          frame[key] = values[i];
        }
      }
      arraySort(frames, (a,b) => a.offset - b.offset);
      for (let i = 0; i < frames.length; i++) for (const key of ['offset','easing','composite']) {
        const value = input[key];
        if (value !== undefined && (arrayIsArray(value) ? value[i] !== undefined : key !== 'offset')) frames[i][key] = arrayIsArray(value) ? value[i] : value;
      }
    }
    let previous = -Infinity;
    for (let i = 0; i < frames.length; i++) {
      const frame = frames[i], offset = frame.offset == null ? null : Number(frame.offset);
      if (offset !== null && (!(offset >= 0 && offset <= 1) || offset < previous)) throw new TypeError('Invalid keyframe offset');
      if (offset !== null) previous = offset;
      frame.offset = offset;
      frame.easing = String(frame.easing ?? 'linear');
      frame.composite = String(frame.composite ?? 'auto');
      for (const key of objectKeys(frame)) if (key !== 'offset' && key !== 'easing' && key !== 'composite') frame[key] = String(frame[key]);
    }
    if (frames.length) {
      let left = 0;
      frames[0].computedOffset = frames[0].offset ?? (frames.length === 1 ? 1 : 0);
      for (let i = 1; i < frames.length; i++) {
        const offset = frames[i].offset ?? (i === frames.length - 1 ? 1 : null);
        if (offset === null) continue;
        const from = frames[left].computedOffset;
        for (let j = left+1; j <= i; j++) frames[j].computedOffset = from + (offset-from) * (j-left) / (i-left);
        left = i;
      }
    }
    return frames;
  }
  class KeyframeEffect extends AnimationEffect {
    constructor(target, keyframes = null, options = {}) {
      if (target instanceof KeyframeEffect) {
        const source = effectData.get(target);
        super(token,{...source.timing});
        objectAssign(effectData.get(this),{target:source.target,frames:source.frames.slice(),composite:source.composite,pseudoElement:source.pseudoElement});
      } else {
        super(token,timingOf(options));
        this.target = target ?? null;
        this.composite = options?.composite ?? 'replace';
        this.pseudoElement = options?.pseudoElement ?? null;
        this.setKeyframes(keyframes);
      }
    }
    get target() { return effectData.get(this).target; }
    set target(target) {
      if (target !== null && !(target instanceof g.Element)) throw new TypeError('Expected an animation target Element');
      effectData.get(this).target = target;
    }
    get composite() { return effectData.get(this).composite; }
    set composite(value) {
      value = String(value);
      if (!['replace','add','accumulate'].includes(value)) throw new TypeError('Invalid keyframe composite operation');
      effectData.get(this).composite = value;
    }
    get pseudoElement() { return effectData.get(this).pseudoElement; }
    set pseudoElement(value) { effectData.get(this).pseudoElement = value == null ? null : String(value); }
    getKeyframes() { return arrayMap(effectData.get(this).frames, frame => ({...frame})); }
    setKeyframes(input) { effectData.get(this).frames = keyframeList(input); }
  }
  class AnimationTimeline {
    constructor(key) { if (key !== token) throw new TypeError('Illegal constructor'); }
    get currentTime() { return null; }
    get duration() { return null; }
  }
  class DocumentTimeline extends AnimationTimeline {
    constructor(options = {}) { super(token); timelineData.set(this,Number(options?.originTime ?? 0)); }
    get currentTime() { return n.now() - timelineData.get(this); }
  }
  function documentTimeline(doc) {
    let timeline = docTimelines.get(doc);
    if (!timeline) { timeline = new DocumentTimeline(); docTimelines.set(doc,timeline); }
    return timeline;
  }
  class AnimationPlaybackEvent extends S.Event {
    constructor(type,init = {}) {
      super(type,init);
      objectDefineProperties(this,{
        currentTime:{value:init?.currentTime ?? null,enumerable:true},
        timelineTime:{value:init?.timelineTime ?? null,enumerable:true}
      });
    }
  }
  const timeOf = d => d.hold ?? (d.start === null || d.timeline?.currentTime == null ? null : (d.timeline.currentTime - d.start) * d.rate);
  const endOf = d => d.effect ? span(effectData.get(d.effect).timing).endTime : 0;
  function cancelTimer(d) {
    if (d.timer !== null) { S.cancel(d.timer); d.timer = null; }
  }
  function emitAnimation(animation,d,type,time) {
    const timelineTime = d.timeline?.currentTime ?? null;
    S.macro(() => S.dispatch(animation,new AnimationPlaybackEvent(type,{currentTime:time,timelineTime})));
  }
  function finishAnimation(animation,d,terminal) {
    const first = d.state !== 'finished';
    cancelTimer(d);
    d.hold = terminal; d.state = 'finished';
    d.completion?.resolve(animation);
    if (first) emitAnimation(animation,d,'finish',terminal);
  }
  function scheduleAnimation(animation,d) {
    cancelTimer(d);
    if (d.state !== 'running' || d.rate === 0) return;
    const time = timeOf(d), terminal = d.rate > 0 ? endOf(d) : 0;
    if (time === null || !Number.isFinite(terminal)) return;
    const remaining = (terminal - time) / d.rate;
    if (remaining <= 0) { finishAnimation(animation,d,terminal); return; }
    d.timer = S.after(Math.min(Math.ceil(remaining),2147483647),() => { d.timer = null; scheduleAnimation(animation,d); });
  }
  function startClock(d,time) {
    const timeline = d.timeline?.currentTime;
    if (timeline == null || d.rate === 0) { d.hold = time; d.start = null; }
    else { d.start = timeline - time/d.rate; d.hold = null; }
  }
  class Animation extends S.EventTarget {
    constructor(effect = null, timeline = documentTimeline(g.document)) {
      super();
      if (timeline !== null && !(timeline instanceof AnimationTimeline)) throw new TypeError('Expected an AnimationTimeline');
      animationData.set(this,{effect:null,timeline,state:'idle',start:null,hold:null,rate:1,timer:null,completion:null,id:''});
      this.effect = effect;
      const ref = new NativeWeakRef(this);
      liveAnimations.add(ref); registryRegister(animationRegistry,this,ref);
    }
    get id() { return animationData.get(this).id; }
    set id(value) { animationData.get(this).id = String(value); }
    get effect() { return animationData.get(this).effect; }
    set effect(value) {
      const d = animationData.get(this);
      if (value !== null && !effectData.has(value)) throw new TypeError('Expected an AnimationEffect');
      if (d.effect) effectData.get(d.effect).animation = null;
      if (value) {
        const info = effectData.get(value);
        if (info.animation && info.animation !== this) info.animation.effect = null;
        info.animation = this;
      }
      d.effect = value; scheduleAnimation(this,d);
    }
    get timeline() { return animationData.get(this).timeline; }
    set timeline(value) {
      if (value !== null && !(value instanceof AnimationTimeline)) throw new TypeError('Expected an AnimationTimeline');
      const d = animationData.get(this), time = timeOf(d);
      d.timeline = value;
      if (time !== null) startClock(d,time);
      scheduleAnimation(this,d);
    }
    get playState() { return animationData.get(this).state; }
    get pending() { return false; }
    get replaceState() { return animationData.get(this).replaceState ?? 'active'; }
    get startTime() { return animationData.get(this).start; }
    set startTime(value) {
      const d = animationData.get(this), time = timeOf(d);
      if (value == null) { d.start = null; d.hold = time; if (time !== null) d.state = 'paused'; }
      else { d.start = Number(value); d.hold = null; d.state = 'running'; }
      scheduleAnimation(this,d);
    }
    get currentTime() { return timeOf(animationData.get(this)); }
    set currentTime(value) {
      if (value == null) {
        if (this.currentTime !== null) throw new TypeError('Cannot clear a resolved animation time');
        return;
      }
      value = Number(value);
      if (!Number.isFinite(value)) throw new TypeError('Animation time must be finite');
      const d = animationData.get(this);
      if (d.state === 'running') startClock(d,value);
      else {
        if (d.state === 'finished' && value !== d.hold) d.completion = null;
        d.hold = value; d.state = 'paused';
      }
      scheduleAnimation(this,d);
    }
    get playbackRate() { return animationData.get(this).rate; }
    set playbackRate(value) {
      value = Number(value);
      if (!Number.isFinite(value)) throw new TypeError('Animation playback rate must be finite');
      const d = animationData.get(this), time = timeOf(d);
      d.rate = value;
      if (d.state === 'running' && time !== null) startClock(d,time);
      scheduleAnimation(this,d);
    }
    updatePlaybackRate(value) { this.playbackRate = value; }
    get ready() { const d = animationData.get(this); return d.ready ??= promiseResolve(this); }
    get finished() {
      const d = animationData.get(this);
      if (!d.completion) {
        const completion = {};
        completion.promise = new NativePromise((resolve,reject) => { completion.resolve = resolve; completion.reject = reject; });
        d.completion = completion;
        if (d.state === 'finished') completion.resolve(this);
      }
      return d.completion.promise;
    }
    play() {
      const d = animationData.get(this);
      if (d.state === 'running') return;
      let time = timeOf(d);
      const end = endOf(d);
      if (d.rate < 0 && (time === null || time <= 0 || time > end)) {
        if (!Number.isFinite(end)) fail('InvalidStateError','Cannot reverse an infinite animation');
        time = end;
      } else if (time === null || d.rate >= 0 && (time < 0 || time >= end)) time = 0;
      if (d.state === 'finished') d.completion = null;
      d.state = 'running'; startClock(d,time);
      scheduleAnimation(this,d);
    }
    pause() {
      const d = animationData.get(this);
      if (d.state === 'paused') return;
      if (d.state === 'finished') d.completion = null;
      d.hold = timeOf(d) ?? (d.rate < 0 ? endOf(d) : 0);
      d.state = 'paused'; d.start = null; cancelTimer(d);
    }
    reverse() { this.playbackRate = this.playbackRate ? -this.playbackRate : -1; this.play(); }
    finish() {
      const d = animationData.get(this), terminal = d.rate >= 0 ? endOf(d) : 0;
      if (!d.rate || !Number.isFinite(terminal)) fail('InvalidStateError','This animation cannot finish');
      finishAnimation(this,d,terminal);
    }
    cancel() {
      const d = animationData.get(this);
      if (d.state === 'idle') return;
      cancelTimer(d);
      if (d.state !== 'finished') d.completion?.reject(new S.DOMException('Animation canceled','AbortError'));
      d.state = 'idle'; d.start = d.hold = d.completion = null;
      emitAnimation(this,d,'cancel',null);
    }
    persist() { animationData.get(this).replaceState = 'persisted'; }
    commitStyles() {
      const effect = this.effect, target = effect?.target;
      if (!target || !target.style) fail('InvalidStateError','Animation has no style target');
      const timing = effect.getComputedTiming(), frames = effectData.get(effect).frames;
      if (!frames.length || timing.progress === null && this.currentTime === null) return;
      const progress = timing.progress ?? (this.currentTime >= timing.endTime ? 1 : 0);
      let frame = frames[0];
      for (const next of frames) { if (next.computedOffset > progress) break; frame = next; }
      for (const [key,value] of objectEntries(frame)) if (!['offset','computedOffset','easing','composite'].includes(key)) target.style[key] = value;
    }
  }
  S.defHandler(Animation.prototype,'finish cancel remove');
  function animate(el,keyframes,options) {
    const effect = new KeyframeEffect(el,keyframes,options);
    const animation = new Animation(effect,documentTimeline(el.ownerDocument));
    animation.id = options?.id ?? '';
    animation.play();
    return animation;
  }
  function animations(root, subtree) {
    const result = [];
    for (const ref of liveAnimations) {
      const animation = weakDeref(ref);
      const target = animation?.effect?.target;
      if (!target || animation.playState === 'idle') continue;
      if (animation.playState === 'finished' && animation.effect.getComputedTiming().progress === null) continue;
      if (target === root || subtree && (root === target.ownerDocument && target.isConnected || root.contains(target))) arrayPush(result, animation);
    }
    return result;
  }
  objectAssign(S.domUtilities,{fonts,documentTimeline,animate,animations});
  const interfaces = {DOMParser, XMLSerializer, NodeFilter, TreeWalker, NodeIterator, FontFace, FontFaceSet, FontFaceSetLoadEvent,
    TrackEvent, AudioTrackList, VideoTrackList, TextTrackList, TextTrack, TextTrackCueList, TextTrackCue, VTTCue, VTTRegion, TimeRanges,
    AnimationTimeline, DocumentTimeline, AnimationEffect, Animation, AnimationPlaybackEvent, KeyframeEffect};
  const interfaceEntries = objectEntries(interfaces);
  for (let i = 0; i < interfaceEntries.length; i++) {
    const entry = interfaceEntries[i], name = entry[0], C = entry[1];
    objectDefineProperty(C.prototype, Symbol.toStringTag, {value:name, configurable:true});
    objectDefineProperty(g, name, {value:C, configurable:true, writable:true});
  }
  S.domUtilities.createTreeWalker = (root, show, filter) => new TreeWalker(token, root, show, filter);
  S.domUtilities.createNodeIterator = (root, show, filter) => new NodeIterator(token, root, show, filter);
})
