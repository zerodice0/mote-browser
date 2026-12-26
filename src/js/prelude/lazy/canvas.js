(function (n, g, S) {
  'use strict';
  const {
    SafeWeakMap, SafeWeakSet, arrayEvery, arrayFrom, arrayMap, arrayPop, arrayPush, arraySome, functionCall,
    objectAssign, objectDefineProperties, objectDefineProperty, objectGetOwnPropertyDescriptor, objectKeys
  } = S.primordials;
  const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGBgAAAABQABpfZFQAAAAABJRU5ErkJggg==';
  const dataURL = 'data:image/png;base64,' + png;
  const token = {}, contexts = new SafeWeakMap(), transferred = new SafeWeakSet();
  const fail = (name, message = '') => new S.DOMException(message, name);
  const boundedDimension = value => Number(value) >>> 0;
  const finite = values => arrayEvery(values, Number.isFinite);
  const identity = () => [1, 0, 0, 1, 0, 0];
  const initial = {
    fillStyle: '#000000', strokeStyle: '#000000', filter: 'none', font: '10px sans-serif', fontKerning: 'auto',
    fontStretch: 'normal', fontVariantCaps: 'normal', letterSpacing: '0px', wordSpacing: '0px', textRendering: 'auto',
    direction: 'inherit', textAlign: 'start', textBaseline: 'alphabetic', globalAlpha: 1, globalCompositeOperation: 'source-over',
    imageSmoothingEnabled: true, imageSmoothingQuality: 'low', lineCap: 'butt', lineJoin: 'miter', lineWidth: 1,
    lineDashOffset: 0, miterLimit: 10, shadowBlur: 0, shadowColor: 'rgba(0, 0, 0, 0)', shadowOffsetX: 0, shadowOffsetY: 0
  };
  function pixelArray(width, height) {
    if (width * height > 16777216) throw new RangeError('ImageData is too large');
    return new Uint8ClampedArray(width * height * 4);
  }
  class ImageData {
    #data; #width; #height; #colorSpace;
    constructor(data, width, height, options) {
      if (data instanceof Uint8ClampedArray) {
        width = boundedDimension(width);
        if (height && typeof height === 'object') { options = height; height = undefined; }
        if (!width || !data.length || data.length % (width * 4)) throw fail('IndexSizeError');
        const rows = data.length / (width * 4);
        if (height !== undefined && boundedDimension(height) !== rows) throw fail('IndexSizeError');
        this.#data = data; this.#width = width; this.#height = rows;
      } else {
        this.#width = boundedDimension(data); this.#height = boundedDimension(width); options = height;
        if (!this.#width || !this.#height) throw fail('IndexSizeError');
        this.#data = pixelArray(this.#width, this.#height);
      }
      this.#colorSpace = options?.colorSpace === 'display-p3' ? 'display-p3' : 'srgb';
    }
    get data() { return this.#data; }
    get width() { return this.#width; }
    get height() { return this.#height; }
    get colorSpace() { return this.#colorSpace; }
  }
  class CanvasGradient {
    constructor(key) { if (key !== token) throw new TypeError('Illegal constructor'); }
    addColorStop(offset, color) {
      offset = Number(offset);
      if (!(offset >= 0 && offset <= 1)) throw fail('IndexSizeError');
      if (!String(color).trim() || /[;{}]/.test(color)) throw fail('SyntaxError');
    }
  }
  class CanvasPattern {
    constructor(key) { if (key !== token) throw new TypeError('Illegal constructor'); }
    setTransform(matrix) { matrixValues(matrix); }
  }
  class Path2D {
    constructor(path) { if (path !== undefined && !(path instanceof Path2D)) String(path); }
    addPath(path, transform) { if (!(path instanceof Path2D)) throw new TypeError('Expected Path2D'); matrixValues(transform); }
  }
  const drawing = {
    // The engine does not paint pixels or retain geometry.
    closePath() {}, moveTo() {}, lineTo() {}, bezierCurveTo() {}, quadraticCurveTo() {}, rect() {}, roundRect() {},
    arcTo(x1, y1, x2, y2, radius) { if (radius < 0) throw fail('IndexSizeError'); },
    arc(x, y, radius) { if (radius < 0) throw fail('IndexSizeError'); },
    ellipse(x, y, radiusX, radiusY) { if (radiusX < 0 || radiusY < 0) throw fail('IndexSizeError'); }
  };
  objectDefineProperties(Path2D.prototype, Object.getOwnPropertyDescriptors(drawing));
  const matrixValues = (matrix = {}) => arrayMap([matrix.a ?? matrix.m11 ?? 1, matrix.b ?? matrix.m12 ?? 0,
    matrix.c ?? matrix.m21 ?? 0, matrix.d ?? matrix.m22 ?? 1, matrix.e ?? matrix.m41 ?? 0, matrix.f ?? matrix.m42 ?? 0], Number);
  class CanvasRenderingContext2D {
    #canvas; #options; #stack = []; #matrix = identity(); #dash = [];
    constructor(key, canvas, options) {
      if (key !== token) throw new TypeError('Illegal constructor');
      this.#canvas = canvas;
      this.#options = { alpha: options?.alpha !== false, colorSpace: options?.colorSpace === 'display-p3' ? 'display-p3' : 'srgb', desynchronized: !!options?.desynchronized, willReadFrequently: !!options?.willReadFrequently };
      objectAssign(this, initial);
    }
    get canvas() { return this.#canvas; }
    getContextAttributes() { return { ...this.#options }; }
    isContextLost() { return false; }
    reset() { objectAssign(this, initial); this.#stack.length = 0; this.#matrix = identity(); this.#dash = []; }
    save() {
      const values = {};
      for (const key of objectKeys(initial)) values[key] = this[key];
      arrayPush(this.#stack, { values, matrix: this.#matrix.slice(), dash: this.#dash.slice() });
    }
    restore() {
      const state = arrayPop(this.#stack);
      if (state) { objectAssign(this, state.values); this.#matrix = state.matrix; this.#dash = state.dash; }
    }
    getTransform() {
      if (typeof g.DOMMatrix === 'function') return new g.DOMMatrix(this.#matrix);
      const [a, b, c, d, e, f] = this.#matrix;
      return { a, b, c, d, e, f, m11: a, m12: b, m21: c, m22: d, m41: e, m42: f, is2D: true, isIdentity: a === 1 && b === 0 && c === 0 && d === 1 && e === 0 && f === 0 };
    }
    resetTransform() { this.#matrix = identity(); }
    setTransform(...args) { const values = args.length < 2 ? matrixValues(args[0]) : arrayMap(args.slice(0, 6), Number); if (values.length === 6 && finite(values)) this.#matrix = values; }
    transform(a, b, c, d, e, f) {
      const next = arrayMap([a, b, c, d, e, f], Number);
      if (!finite(next)) return;
      [a, b, c, d, e, f] = next;
      const [A, B, C, D, E, F] = this.#matrix;
      this.#matrix = [A * a + C * b, B * a + D * b, A * c + C * d, B * c + D * d, A * e + C * f + E, B * e + D * f + F];
    }
    translate(x, y) { this.transform(1, 0, 0, 1, x, y); }
    scale(x, y) { this.transform(x, 0, 0, y, 0, 0); }
    rotate(angle) { const c = Math.cos(angle), s = Math.sin(angle); this.transform(c, s, -s, c, 0, 0); }
    setLineDash(values) { values = arrayFrom(values, Number); if (finite(values) && !arraySome(values, value => value < 0)) this.#dash = values.length % 2 ? values.concat(values) : values; }
    getLineDash() { return this.#dash.slice(); }
    createLinearGradient(x0, y0, x1, y1) { if (!finite(arrayMap([x0, y0, x1, y1], Number))) throw fail('NotSupportedError'); return new CanvasGradient(token); }
    createRadialGradient(x0, y0, r0, x1, y1, r1) {
      if (!finite(arrayMap([x0, y0, r0, x1, y1, r1], Number))) throw fail('NotSupportedError');
      if (r0 < 0 || r1 < 0) throw fail('IndexSizeError');
      return new CanvasGradient(token);
    }
    createConicGradient(angle, x, y) { if (!finite(arrayMap([angle, x, y], Number))) throw fail('NotSupportedError'); return new CanvasGradient(token); }
    createPattern(image, repetition) {
      if (repetition != null && !['', 'repeat', 'repeat-x', 'repeat-y', 'no-repeat'].includes(String(repetition))) throw fail('SyntaxError');
      return image == null ? null : new CanvasPattern(token);
    }
    createImageData(width, height, options) {
      if (width instanceof ImageData) return new ImageData(width.width, width.height, { colorSpace: width.colorSpace });
      return new ImageData(Math.abs(Math.trunc(width)), Math.abs(Math.trunc(height)), options);
    }
    getImageData(x, y, width, height, options) { return this.createImageData(width, height, options); }
    measureText(value) {
      let count = 0;
      for (const unused of String(value)) count++;
      const size = Number(/(?:^|\s)([\d.]+)px(?:\s|\/|$)/.exec(this.font)?.[1]) || 10;
      const width = count * size * 0.6 + Math.max(0, count - 1) * (parseFloat(this.letterSpacing) || 0);
      return { width, actualBoundingBoxLeft: 0, actualBoundingBoxRight: width,
        actualBoundingBoxAscent: size * 0.8, actualBoundingBoxDescent: size * 0.2, fontBoundingBoxAscent: size * 0.8,
        fontBoundingBoxDescent: size * 0.2, emHeightAscent: size * 0.8, emHeightDescent: size * 0.2,
        hangingBaseline: size * 0.64, alphabeticBaseline: 0, ideographicBaseline: -size * 0.2 };
    }
    clearRect() {} fillRect() {} strokeRect() {} beginPath() {} fill() {} stroke() {} clip() {}
    fillText() {} strokeText() {} drawImage() {} putImageData() {} drawFocusIfNeeded() {} scrollPathIntoView() {}
    isPointInPath() { return false; }
    isPointInStroke() { return false; }
  }
  objectDefineProperties(CanvasRenderingContext2D.prototype, Object.getOwnPropertyDescriptors(drawing));
  class OffscreenCanvasRenderingContext2D extends CanvasRenderingContext2D {}
  function context(canvas, type, options, ctor) {
    if (String(type) !== '2d') return null;
    if (transferred.has(canvas)) throw fail('InvalidStateError', 'Canvas control was transferred');
    let result = contexts.get(canvas);
    if (!result) { result = new ctor(token, canvas, options); contexts.set(canvas, result); }
    return result;
  }
  const resetContext = canvas => contexts.get(canvas)?.reset();
  const blob = () => new g.Blob([n.b64d(png)], { type: 'image/png' });
  class OffscreenCanvas extends S.EventTarget {
    #width; #height;
    constructor(width, height) { super(); this.#width = boundedDimension(width); this.#height = boundedDimension(height); }
    get width() { return this.#width; }
    set width(value) { this.#width = boundedDimension(value); resetContext(this); }
    get height() { return this.#height; }
    set height(value) { this.#height = boundedDimension(value); resetContext(this); }
    getContext(type, options) { return context(this, type, options, OffscreenCanvasRenderingContext2D); }
    async convertToBlob() { if (!this.#width || !this.#height) throw fail('IndexSizeError'); return blob(); }
    transferToImageBitmap() { if (!contexts.has(this)) throw fail('InvalidStateError'); resetContext(this); return { width: this.#width, height: this.#height, close() { this.width = this.height = 0; } }; }
  }
  S.defHandler(OffscreenCanvas.prototype, ['contextlost', 'contextrestored']);
  if (g.HTMLCanvasElement) {
    const proto = g.HTMLCanvasElement.prototype;
    for (const name of ['width', 'height']) {
      const descriptor = objectGetOwnPropertyDescriptor(proto, name);
      if (descriptor?.set) objectDefineProperty(proto, name, { __proto__: null,
        ...descriptor, set(value) { functionCall(descriptor.set, this, boundedDimension(value)); resetContext(this); }
      });
    }
    objectDefineProperties(proto, Object.getOwnPropertyDescriptors({
      getContext(type, options) { return context(this, type, options, CanvasRenderingContext2D); },
      toDataURL() { return this.width && this.height ? dataURL : 'data:,'; },
      toBlob(callback) {
        if (typeof callback !== 'function') throw new TypeError('Expected a callback');
        const result = this.width && this.height ? blob() : null;
        S.macro(() => callback(result));
      },
      transferControlToOffscreen() {
        if (contexts.has(this) || transferred.has(this)) throw fail('InvalidStateError');
        transferred.add(this); return new OffscreenCanvas(this.width, this.height);
      }
    }));
  }
  for (const ctor of [CanvasRenderingContext2D, OffscreenCanvasRenderingContext2D, CanvasGradient, CanvasPattern, Path2D, OffscreenCanvas, ImageData]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: ctor.name, configurable: true });
    objectDefineProperty(g, ctor.name, { __proto__: null, value: ctor, writable: true, configurable: true });
  }
})
