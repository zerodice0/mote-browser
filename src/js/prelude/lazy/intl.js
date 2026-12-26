(function (n, g, S) {
  'use strict';
  const {
    SafeMap, SafeSet, arrayEvery, arrayFilter, arrayFind, arrayFindIndex, arrayFlatMap, arrayFrom, arrayMap,
    arrayPush, arraySome, arraySort, arraySplice, arrayUnshift, functionCall, objectAssign, objectCreate,
    objectDefineProperty, objectHasOwn, regexpReplace
  } = S.primordials;
  const fallback = 'en-US';
  const langs = { iw: 'he', in: 'id', ji: 'yi', mo: 'ro', sh: 'sr-Latn' };
  const regions = { BU: 'MM', DD: 'DE', FX: 'FR', TP: 'TL', YD: 'YE', ZR: 'CD' };
  const capitalize = value => value[0].toUpperCase() + value.slice(1).toLowerCase();
  const pick = (options, key, values, defaultValue) => {
    if (options[key] === undefined) return defaultValue;
    const value = String(options[key]);
    if (!values.includes(value)) throw new RangeError('Invalid ' + key + ': ' + value);
    return value;
  };
  function integer(options, key, low, high, fallbackValue) {
    if (options[key] === undefined) return fallbackValue;
    const value = Number(options[key]);
    if (!Number.isFinite(value) || value < low || value > high) throw new RangeError('Invalid ' + key);
    return Math.floor(value);
  }
  function canonical(tag) {
    tag = String(tag);
    const fields = tag.toLowerCase().split('-');
    if (!/^(?:[a-z]{2,3}|[a-z]{5,8})$/.test(fields[0])) throw new RangeError('Invalid locale: ' + tag);
    const alias = langs[fields[0]]?.split('-'), prefix = [alias?.[0] || fields[0]];
    let i = 1;
    if (/^[a-z]{4}$/.test(fields[i] || '')) arrayPush(prefix, capitalize(fields[i++]));
    else if (alias?.[1]) arrayPush(prefix, alias[1]);
    if (/^(?:[a-z]{2}|\d{3})$/.test(fields[i] || '')) { const region = fields[i++].toUpperCase(); arrayPush(prefix, regions[region] || region); }
    const variants = new SafeSet();
    while (/^(?:[0-9a-z]{5,8}|\d[0-9a-z]{3})$/.test(fields[i] || '')) {
      if (variants.has(fields[i])) throw new RangeError('Duplicate locale variant');
      variants.add(fields[i++]);
    }
    const extensions = new SafeMap();
    while (i < fields.length) {
      const singleton = fields[i++];
      if (!/^[a-z0-9]$/.test(singleton) || extensions.has(singleton)) throw new RangeError('Invalid locale extension: ' + tag);
      const parts = [], pattern = singleton === 'x' ? /^[a-z0-9]{1,8}$/ : /^[a-z0-9]{2,8}$/;
      while (i < fields.length && pattern.test(fields[i])) arrayPush(parts, fields[i++]);
      if (!parts.length) throw new RangeError('Invalid locale extension: ' + tag);
      if (singleton === 'u') {
        const attributes = [], keywords = new SafeMap();
        let j = 0;
        while (j < parts.length && parts[j].length > 2) arrayPush(attributes, parts[j++]);
        while (j < parts.length) {
          const key = parts[j++], values = [];
          while (j < parts.length && parts[j].length > 2) arrayPush(values, parts[j++]);
          if (!keywords.has(key)) keywords.set(key, values[0] === 'true' && values.length === 1 ? [] : values);
        }
        extensions.set(singleton, arraySort([...new SafeSet(attributes)]).concat(arrayFlatMap(arraySort([...keywords.keys()]), key => [key, ...keywords.get(key)])));
      } else extensions.set(singleton, parts);
    }
    return prefix.concat(arraySort([...variants]), arrayFlatMap(arraySort([...extensions.keys()], (a, b) => a === 'x' ? 1 : b === 'x' ? -1 : a < b ? -1 : 1), key => [key, ...extensions.get(key)])).join('-');
  }
  function getCanonicalLocales(locales) {
    if (locales === undefined) return [];
    if (typeof locales === 'string' || locales instanceof Locale) return [canonical(locales)];
    if (locales === null) throw new TypeError('Invalid locale list');
    const result = new SafeSet(), list = Object(locales), length = Math.max(0, Math.min(Math.floor(Number(list.length)) || 0, Number.MAX_SAFE_INTEGER));
    for (let i = 0; i < length; i++) if (i in list) {
      if (typeof list[i] !== 'string' && (typeof list[i] !== 'object' || list[i] === null)) throw new TypeError('Invalid locale');
      result.add(canonical(list[i]));
    }
    return [...result];
  }
  const localeOf = locales => getCanonicalLocales(locales)[0] || fallback;
  const korean = locale => locale.split('-', 1)[0] === 'ko';
  const literal = value => ({ type: 'literal', value });
  const part = (type, value) => ({ type, value: String(value) });
  const flatten = parts => arrayMap(parts, item => item.value).join('');
  const pad = (value, digits = 2) => String(value).padStart(digits, '0');
  const useOptions = options => { if (options === null) throw new TypeError('Invalid options'); return options === undefined ? {} : Object(options); };
  function settings(instance, value) { objectDefineProperty(instance, '_options', { __proto__: null, value }); }

  class Locale {
    #tag; #base; #keywords = new SafeMap();
    constructor(tag, options) {
      options = useOptions(options);
      const parsed = canonical(tag).split('-');
      let base = arrayFindIndex(parsed, field => field.length === 1);
      if (base < 0) base = parsed.length;
      let name = parsed.slice(0, base);
      const rest = parsed.slice(base), privateIndex = rest.indexOf('x');
      let u = rest.indexOf('u');
      if (privateIndex >= 0 && u >= privateIndex) u = -1;
      let end = u + 1, attributes = [];
      if (u !== -1) {
        while (rest[end]?.length > 2) arrayPush(attributes, rest[end++]);
        while (rest[end]?.length === 2) {
          const key = rest[end++], values = [];
          while (rest[end]?.length > 2) arrayPush(values, rest[end++]);
          this.#keywords.set(key, values.join('-') || 'true');
        }
        arraySplice(rest, u, end - u);
      }
      const language = options.language === undefined ? name[0] : String(options.language).toLowerCase();
      if (!/^(?:[a-z]{2,3}|[a-z]{5,8})$/.test(language)) throw new RangeError('Invalid language');
      let i = 1, script = /^[A-Z][a-z]{3}$/.test(name[i] || '') ? name[i++] : undefined, region = /^(?:[A-Z]{2}|\d{3})$/.test(name[i] || '') ? name[i++] : undefined;
      if (options.script !== undefined) {
        script = String(options.script);
        if (!/^[a-z]{4}$/i.test(script)) throw new RangeError('Invalid script');
        script = capitalize(script);
      }
      if (options.region !== undefined) {
        region = String(options.region).toUpperCase();
        if (!/^(?:[A-Z]{2}|\d{3})$/.test(region)) throw new RangeError('Invalid region');
      }
      this.#base = canonical(arrayFilter([language, script, region, ...name.slice(i)], Boolean).join('-'));
      for (const [option, key] of [['calendar', 'ca'], ['collation', 'co'], ['hourCycle', 'hc'], ['caseFirst', 'kf'], ['numberingSystem', 'nu'], ['numeric', 'kn']]) {
        if (options[option] === undefined) continue;
        const value = option === 'numeric' ? String(!!options[option]) : String(options[option]).toLowerCase();
        const valid = option === 'hourCycle' ? /^(?:h11|h12|h23|h24)$/ : option === 'caseFirst' ? /^(?:upper|lower|false)$/ : /^[0-9a-z]{3,8}(?:-[0-9a-z]{3,8})*$/;
        if (!valid.test(value)) throw new RangeError('Invalid ' + option);
        this.#keywords.set(key, value);
      }
      const unicode = [...attributes, ...arrayFlatMap([...this.#keywords], ([key, value]) => value === 'true' ? [key] : [key, value])];
      this.#tag = canonical([this.#base, ...(unicode.length ? ['u', ...unicode] : []), ...rest].join('-'));
    }
    get baseName() { return this.#base; }
    get language() { return this.#base.split('-', 1)[0]; }
    get script() { return arrayFind(this.#base.split('-'), field => /^[A-Z][a-z]{3}$/.test(field)); }
    get region() { return arrayFind(this.#base.split('-'), field => /^(?:[A-Z]{2}|\d{3})$/.test(field)); }
    get calendar() { return this.#keywords.get('ca'); }
    get caseFirst() { return this.#keywords.get('kf'); }
    get collation() { return this.#keywords.get('co'); }
    get hourCycle() { return this.#keywords.get('hc'); }
    get numberingSystem() { return this.#keywords.get('nu'); }
    get numeric() { return this.#keywords.get('kn') === 'true'; }
    maximize() { const ko = this.language === 'ko'; return new Locale(this.#tag, { script: this.script || (ko ? 'Kore' : 'Latn'), region: this.region || (ko ? 'KR' : 'US') }); }
    minimize() {
      const ko = this.language === 'ko', region = ko ? 'KR' : 'US', script = ko ? 'Kore' : 'Latn';
      const base = arrayFilter(this.#base.split('-'), field => field !== region && field !== script);
      return new Locale(base.join('-') + this.#tag.slice(this.#base.length));
    }
    toString() { return this.#tag; }
  }

  const currencySigns = { USD: '$', KRW: '₩', EUR: '€', GBP: '£', JPY: '¥', CNY: 'CN¥', CAD: 'CA$', AUD: 'A$', INR: '₹', RUB: '₽', VND: '₫', BRL: 'R$', THB: '฿', TWD: 'NT$' };
  const currencyNames = {
    USD: ['US dollar', 'US dollars', '미국 달러'], KRW: ['South Korean won', 'South Korean won', '대한민국 원'],
    EUR: ['euro', 'euros', '유로'], GBP: ['British pound', 'British pounds', '영국 파운드'], JPY: ['Japanese yen', 'Japanese yen', '일본 엔'],
    CNY: ['Chinese yuan', 'Chinese yuan', '중국 위안화'], CAD: ['Canadian dollar', 'Canadian dollars', '캐나다 달러'],
    AUD: ['Australian dollar', 'Australian dollars', '호주 달러'], INR: ['Indian rupee', 'Indian rupees', '인도 루피']
  };
  const units = {
    'acre': ['ac', 'acre', 'ac'], 'bit': ['bit', 'bit', '비트'], 'byte': ['byte', 'byte', '바이트'],
    'celsius': ['°C', 'degree Celsius', '°C'], 'fahrenheit': ['°F', 'degree Fahrenheit', '°F'],
    'centimeter': ['cm', 'centimeter', 'cm'], 'millimeter': ['mm', 'millimeter', 'mm'], 'meter': ['m', 'meter', 'm'],
    'kilometer': ['km', 'kilometer', 'km'], 'mile': ['mi', 'mile', 'mi'], 'yard': ['yd', 'yard', 'yd'], 'foot': ['ft', 'foot', 'ft'], 'inch': ['in', 'inch', 'in'],
    'second': ['sec', 'second', '초'], 'millisecond': ['ms', 'millisecond', '밀리초'], 'minute': ['min', 'minute', '분'], 'hour': ['hr', 'hour', '시간'],
    'day': ['day', 'day', '일'], 'week': ['wk', 'week', '주'], 'month': ['mth', 'month', '개월'], 'year': ['yr', 'year', '년'],
    'gram': ['g', 'gram', 'g'], 'kilogram': ['kg', 'kilogram', 'kg'], 'ounce': ['oz', 'ounce', 'oz'], 'pound': ['lb', 'pound', 'lb'],
    'liter': ['L', 'liter', 'L'], 'milliliter': ['mL', 'milliliter', 'mL'], 'gallon': ['gal', 'gallon', 'gal'],
    'kilobyte': ['kB', 'kilobyte', 'kB'], 'megabyte': ['MB', 'megabyte', 'MB'], 'gigabyte': ['GB', 'gigabyte', 'GB'], 'terabyte': ['TB', 'terabyte', 'TB'],
    'percent': ['%', 'percent', '%'], 'degree': ['deg', 'degree', '도']
  };
  function currencyDigits(code) {
    if (/^(?:BIF|CLP|DJF|GNF|ISK|JPY|KMF|KRW|PYG|RWF|UGX|UYI|VND|VUV|XAF|XOF|XPF)$/.test(code)) return 0;
    if (/^(?:BHD|IQD|JOD|KWD|LYD|OMR|TND)$/.test(code)) return 3;
    return code === 'CLF' || code === 'UYW' ? 4 : 2;
  }
  function pluralUnit(value) { return value === 'foot' ? 'feet' : value === 'inch' ? 'inches' : value + 's'; }
  function unitText(unit, display, one, ko) {
    const [top, bottom] = unit.split('-per-'), a = units[top], b = bottom && units[bottom];
    if (ko) return a[2] + (b ? '/' + b[2] : '');
    if (display === 'long') {
      const base = a[1];
      const numerator = one || top === 'percent' ? base : top === 'celsius' || top === 'fahrenheit' ? base.replace('degree', 'degrees') : pluralUnit(base);
      return numerator + (b ? ' per ' + b[1] : '');
    }
    return a[0] + (b ? '/' + b[0] : '');
  }
  function expandExponent(value) {
    const i = value.indexOf('e');
    if (i < 0) return value;
    const exponent = Number(value.slice(i + 1)), digits = value.slice(0, i).replace('.', ''), shift = 1 + exponent;
    if (shift <= 0) return '0.' + '0'.repeat(-shift) + digits;
    if (shift >= digits.length) return digits + '0'.repeat(shift - digits.length);
    return digits.slice(0, shift) + '.' + digits.slice(shift);
  }
  function fractionOptions(options, minDefault, maxDefault) {
    const min = integer(options, 'minimumFractionDigits', 0, 100, minDefault);
    const max = integer(options, 'maximumFractionDigits', 0, 100, Math.max(min, maxDefault));
    const minimumFractionDigits = options.minimumFractionDigits === undefined ? Math.min(min, max) : min;
    if (minimumFractionDigits > max) throw new RangeError('Invalid fraction digits');
    return { minimumFractionDigits, maximumFractionDigits: max };
  }
  function decimalRound(value, max, min) {
    const string = expandExponent(String(value)), i = string.indexOf('.');
    if (i < 0) return [string, '0'.repeat(min)];
    let integer = string.slice(0, i), fraction = string.slice(i + 1);
    if (fraction.length > max && fraction.charCodeAt(max) >= 53) {
      const combined = (BigInt(integer + fraction.slice(0, max)) + 1n).toString().padStart(max + 1, '0');
      integer = max ? combined.slice(0, -max) : combined;
      fraction = max ? combined.slice(-max) : '';
    } else fraction = fraction.slice(0, max);
    return [integer, fraction.replace(/0+$/, '').padEnd(min, '0')];
  }
  function numberParts(value, options) {
    value = typeof value === 'bigint' ? value : Number(value);
    const big = typeof value === 'bigint', sign = value < 0 || Object.is(value, -0);
    const abs = big ? value < 0 ? -value : value : Math.abs(value), ko = korean(options.locale);
    const fixed = options.minimumFractionDigits !== undefined;
    let scaled = options.style === 'percent' ? big ? abs * 100n : abs * 100 : abs;
    let exponent = 0, compact = '', fraction = '', digits = '', series = [], max = options.maximumFractionDigits, min = options.minimumFractionDigits;
    if (options.notation === 'compact' && scaled >= (ko ? 10000 : 1000) && Number.isFinite(Number(scaled))) {
      const step = ko ? 4 : 3, exponents = ko ? ['', '만', '억', '조', '경'] : options.compactDisplay === 'long' ? ['', 'thousand', 'million', 'billion', 'trillion'] : ['', 'K', 'M', 'B', 'T'];
      let index = Math.min(exponents.length - 1, Math.floor(Math.log10(Number(scaled)) / step));
      if (!index) index = 1;
      exponent = index * step; scaled = Number(scaled) / 10 ** exponent;
      compact = exponents[index];
      if (!fixed) { min = 0; max = scaled < 10 ? 1 : 0; }
    } else if (options.notation === 'compact' && !fixed) {
      min = 0; max = scaled < 10 ? 1 : 0;
    } else if ((options.notation === 'scientific' || options.notation === 'engineering') && scaled && Number.isFinite(Number(scaled))) {
      exponent = Math.floor(Math.log10(Number(scaled)));
      if (options.notation === 'engineering') exponent = Math.floor(exponent / 3) * 3;
      scaled = Number(scaled) / 10 ** exponent;
    }
    const isNaNValue = Number.isNaN(scaled), finite = big && typeof scaled === 'bigint' || Number.isFinite(scaled);
    if (isNaNValue) arrayPush(series, part('nan', 'NaN'));
    else if (!finite) arrayPush(series, part('infinity', '∞'));
    else {
      if (options.maximumSignificantDigits !== undefined && typeof scaled !== 'bigint' && scaled !== 0) {
        const order = Math.floor(Math.log10(scaled));
        if (order >= options.maximumSignificantDigits) scaled = Number(scaled.toPrecision(options.maximumSignificantDigits));
        max = Math.max(0, options.maximumSignificantDigits - 1 - order);
        min = Math.max(0, options.minimumSignificantDigits - 1 - order);
      }
      [digits, fraction] = decimalRound(scaled, max ?? 0, min ?? 0);
      digits = digits.padStart(options.minimumIntegerDigits, '0');
      const groups = options.useGrouping && digits.length > (options.useGrouping === 'min2' ? 4 : 3) ? digits.match(/\d{1,3}(?=(?:\d{3})*$)/g) : [digits];
      arrayPush(series, part('integer', groups[0]));
      for (let i = 1; i < groups.length; i++) arrayPush(series, part('group', ','), part('integer', groups[i]));
      if (fraction) arrayPush(series, part('decimal', '.'), part('fraction', fraction));
    }
    const zero = finite && /^0*$/.test(digits) && /^0*$/.test(fraction);
    const one = finite && Number(digits) === 1 && /^0*$/.test(fraction);
    const signDisplay = options.signDisplay;
    const minus = sign && signDisplay !== 'never' && !(zero && (signDisplay === 'negative' || signDisplay === 'exceptZero'));
    const plus = !sign && (signDisplay === 'always' || signDisplay === 'exceptZero' && !zero && !isNaNValue);
    const accounting = minus && options.style === 'currency' && options.currencySign === 'accounting';
    if (accounting) arrayUnshift(series, literal('('));
    else if (minus || plus) arrayUnshift(series, part(minus ? 'minusSign' : 'plusSign', minus ? '-' : '+'));
    if (compact) {
      if (!ko && options.compactDisplay === 'long') arrayPush(series, literal(' '));
      arrayPush(series, part('compact', compact));
    } else if (finite && (options.notation === 'scientific' || options.notation === 'engineering')) {
      arrayPush(series, part('exponentSeparator', 'E'));
      if (exponent < 0) arrayPush(series, part('exponentMinusSign', '-'));
      arrayPush(series, part('exponentInteger', Math.abs(exponent)));
    }
    if (options.style === 'percent') arrayPush(series, part('percentSign', '%'));
    if (options.style === 'currency') {
      const currency = options.currency;
      if (options.currencyDisplay === 'name') arrayPush(series, literal(' '), part('currency', currencyNames[currency]?.[ko ? 2 : one ? 0 : 1] || currency));
      else {
        let symbol = options.currencyDisplay === 'code' ? currency : currencySigns[currency] || currency;
        if (options.currencyDisplay === 'narrowSymbol') symbol = symbol.replace(/^(?:CA|CN|NT|A|R)(?=[$¥])/, '');
        const prefix = [part('currency', symbol)];
        if (symbol === currency) arrayPush(prefix, literal('\u00a0'));
        arraySplice(series, minus || plus ? 1 : 0, 0, ...prefix);
      }
    }
    if (options.style === 'unit') {
      const unit = unitText(options.unit, options.unitDisplay, one, ko);
      if (options.unitDisplay !== 'narrow' && !ko || ko && !/^[가-힣%]/.test(unit) && options.unitDisplay === 'long') arrayPush(series, literal(' '));
      arrayPush(series, part('unit', unit));
    }
    if (accounting) arrayPush(series, literal(')'));
    return series;
  }
  class NumberFormat {
    #format;
    constructor(locales, options) {
      options = useOptions(options);
      const locale = localeOf(locales), style = pick(options, 'style', ['decimal', 'percent', 'currency', 'unit'], 'decimal');
      const notation = pick(options, 'notation', ['standard', 'scientific', 'engineering', 'compact'], 'standard');
      const out = { locale, numberingSystem: 'latn', style };
      let min = 0, max = style === 'percent' ? 0 : 3;
      if (options.currency !== undefined && !/^[a-z]{3}$/i.test(options.currency)) throw new RangeError('Invalid currency');
      if (style === 'currency') {
        if (options.currency === undefined) throw new TypeError('Missing currency');
        out.currency = String(options.currency).toUpperCase();
        out.currencyDisplay = pick(options, 'currencyDisplay', ['code', 'symbol', 'narrowSymbol', 'name'], 'symbol');
        out.currencySign = pick(options, 'currencySign', ['standard', 'accounting'], 'standard');
        min = max = currencyDigits(out.currency);
      }
      if (style === 'unit') {
        if (options.unit === undefined) throw new TypeError('Missing unit');
        const unit = String(options.unit), ids = unit.split('-per-');
        if (ids.length > 2 || !arrayEvery(ids, id => objectHasOwn(units, id))) throw new RangeError('Invalid unit');
        out.unit = unit; out.unitDisplay = pick(options, 'unitDisplay', ['short', 'long', 'narrow'], 'short');
      }
      out.minimumIntegerDigits = integer(options, 'minimumIntegerDigits', 1, 21, 1);
      if (options.minimumSignificantDigits !== undefined || options.maximumSignificantDigits !== undefined) {
        out.minimumSignificantDigits = integer(options, 'minimumSignificantDigits', 1, 21, 1);
        out.maximumSignificantDigits = integer(options, 'maximumSignificantDigits', out.minimumSignificantDigits, 21, 21);
      } else if (notation !== 'compact' || options.minimumFractionDigits !== undefined || options.maximumFractionDigits !== undefined) objectAssign(out, fractionOptions(options, min, max));
      out.useGrouping = options.useGrouping === undefined ? notation === 'compact' ? 'min2' : 'auto' : options.useGrouping === false ? false : options.useGrouping === true ? 'always' : ['always', 'auto', 'min2'].includes(options.useGrouping) ? options.useGrouping : 'auto';
      out.notation = notation;
      if (notation === 'compact') out.compactDisplay = pick(options, 'compactDisplay', ['short', 'long'], 'short');
      out.signDisplay = pick(options, 'signDisplay', ['auto', 'always', 'never', 'exceptZero', 'negative'], 'auto');
      settings(this, out);
    }
    get format() { return this.#format || (this.#format = value => flatten(this.formatToParts(value))); }
    formatToParts(value) { return numberParts(value, this._options); }
    formatRange(start, end) { return this.format(start) + (korean(this._options.locale) ? '~' : '–') + this.format(end); }
    resolvedOptions() { return { ...this._options }; }
  }

  const enMonths = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  const koMonths = ['1월', '2월', '3월', '4월', '5월', '6월', '7월', '8월', '9월', '10월', '11월', '12월'];
  const weekdays = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  const koWeekdays = ['일', '월', '화', '수', '목', '금', '토'];
  const dateFields = ['weekday', 'era', 'year', 'month', 'day'];
  const timeFields = ['dayPeriod', 'hour', 'minute', 'second', 'fractionalSecondDigits', 'timeZoneName'];
  function localZoneName(date, long) {
    const zone = -date.getTimezoneOffset();
    if (!zone) return long ? 'Greenwich Mean Time' : 'GMT';
    return 'GMT' + (zone < 0 ? '-' : '+') + (long ? pad(Math.floor(Math.abs(zone) / 60)) : Math.floor(Math.abs(zone) / 60)) + (zone % 60 || long ? ':' + pad(Math.abs(zone) % 60) : '');
  }
  function dateSettings(locales, options) {
    options = useOptions(options);
    const locale = localeOf(locales), ko = korean(locale);
    const requested = options.timeZone === undefined ? '' : String(options.timeZone);
    const timeZone = /^(?:UTC|Etc\/UTC|Etc\/GMT|GMT|Etc\/UCT|UCT|Universal|Zulu)$/i.test(requested) ? 'UTC' : 'local';
    const resolved = { locale, calendar: 'gregory', numberingSystem: 'latn', timeZone };
    const sizes = ['long', 'short', 'narrow'], numeric = ['numeric', '2-digit'];
    const dateStyle = pick(options, 'dateStyle', ['full', 'long', 'medium', 'short']);
    const timeStyle = pick(options, 'timeStyle', ['full', 'long', 'medium', 'short']);
    let weekday = pick(options, 'weekday', sizes), era = pick(options, 'era', sizes), year = pick(options, 'year', numeric), month = pick(options, 'month', [...numeric, ...sizes]), day = pick(options, 'day', numeric);
    let hour = pick(options, 'hour', numeric), minute = pick(options, 'minute', numeric), second = pick(options, 'second', numeric), dayPeriod = pick(options, 'dayPeriod', sizes);
    let fractionalSecondDigits = integer(options, 'fractionalSecondDigits', 1, 3);
    let timeZoneName = pick(options, 'timeZoneName', ['short', 'long', 'shortOffset', 'longOffset', 'shortGeneric', 'longGeneric']);
    if (dateStyle || timeStyle) {
      if (arraySome([weekday, era, year, month, day, hour, minute, second, dayPeriod, fractionalSecondDigits, timeZoneName], value => value !== undefined)) throw new TypeError('Cannot mix style and date fields');
      if (dateStyle) {
        resolved.dateStyle = dateStyle;
        year = dateStyle === 'short' && !ko ? '2-digit' : 'numeric';
        month = dateStyle === 'short' ? 'numeric' : dateStyle === 'medium' && ko ? 'numeric' : dateStyle === 'medium' ? 'short' : 'long';
        day = 'numeric';
        if (dateStyle === 'full') weekday = 'long';
      }
      if (timeStyle) {
        resolved.timeStyle = timeStyle;
        hour = 'numeric'; minute = '2-digit';
        if (timeStyle !== 'short') second = '2-digit';
        if (timeStyle === 'full' || timeStyle === 'long') timeZoneName = timeStyle === 'full' ? 'long' : 'short';
      }
    } else if (arrayEvery([weekday, era, year, month, day, hour, minute, second, dayPeriod, fractionalSecondDigits, timeZoneName], value => value === undefined)) year = month = day = 'numeric';
    const hourCycleOption = pick(options, 'hourCycle', ['h11', 'h12', 'h23', 'h24']);
    const en24 = /^en-(?:GB|IE|AU|NZ|ZA)(?:-|$)/i.test(locale) && !/^en-AU(?:-|$)/i.test(locale);
    const hourCycle = options.hour12 === undefined ? hourCycleOption || new Locale(locale).hourCycle || (en24 ? 'h23' : 'h12') : options.hour12 ? 'h12' : 'h23';
    if (hour !== undefined) { resolved.hourCycle = hourCycle; resolved.hour12 = hourCycle === 'h11' || hourCycle === 'h12'; }
    const fields = { weekday, era, year, month, day, hour, minute, second, dayPeriod, fractionalSecondDigits, timeZoneName };
    if (!dateStyle && !timeStyle) for (const key of [...dateFields, ...timeFields]) if (fields[key] !== undefined) resolved[key] = fields[key];
    return { resolved, fields, ko, en24 };
  }
  const printNumeric = (value, style) => style === '2-digit' ? pad(value) : String(value);
  function dateParts(input, config) {
    const date = new Date(input === undefined ? Date.now() : Number(input)), { resolved, fields: fs, ko, en24 } = config;
    if (!Number.isFinite(date.getTime())) throw new RangeError('Invalid time value');
    const utc = resolved.timeZone === 'UTC';
    const get = unit => date['get' + (utc ? 'UTC' : '') + unit]();
    let year = get('FullYear'), month = get('Month'), day = get('Date'), weekday = get('Day'), hour = get('Hours');
    const bc = year <= 0;
    if (bc) year = 1 - year;
    const out = [], calendar = [], time = [];
    const y = fs.year && part('year', printNumeric(fs.year === '2-digit' ? year % 100 : year, fs.year));
    const longMonth = fs.month && !['numeric', '2-digit'].includes(fs.month);
    const m = fs.month && part('month', longMonth ? ko ? fs.month === 'narrow' ? String(month + 1) : koMonths[month] : fs.month === 'long' ? enMonths[month] : enMonths[month].slice(0, fs.month === 'narrow' ? 1 : 3) : printNumeric(month + 1, fs.month));
    const d = fs.day && part('day', printNumeric(day, fs.day));
    const w = fs.weekday && part('weekday', ko ? koWeekdays[weekday] + (fs.weekday === 'long' ? '요일' : '') : fs.weekday === 'long' ? weekdays[weekday] : weekdays[weekday].slice(0, fs.weekday === 'narrow' ? 1 : 3));
    const era = fs.era && part('era', ko ? bc ? '기원전' : '서기' : fs.era === 'long' ? bc ? 'Before Christ' : 'Anno Domini' : fs.era === 'narrow' ? bc ? 'B' : 'A' : bc ? 'BC' : 'AD');
    if (ko) {
      if (era) arrayPush(calendar, era, literal(' '));
      if (longMonth || resolved.dateStyle === 'full' || resolved.dateStyle === 'long') {
        if (y) arrayPush(calendar, y, literal('년'));
        if (m) { if (calendar.length && calendar[calendar.length - 1].value !== ' ') arrayPush(calendar, literal(' ')); arrayPush(calendar, m); if (!longMonth) arrayPush(calendar, literal('월')); }
        if (d) { if (calendar.length) arrayPush(calendar, literal(' ')); arrayPush(calendar, d, literal('일')); }
      } else {
        for (const item of [y, m, d]) if (item) { if (calendar.length && calendar[calendar.length - 1].value !== ' ') arrayPush(calendar, literal(' ')); arrayPush(calendar, item, literal('.')); }
      }
      if (w) { if (calendar.length) arrayPush(calendar, literal(fs.weekday === 'short' ? ' (' : ' ')); arrayPush(calendar, w); if (calendar.length > 1 && fs.weekday === 'short') arrayPush(calendar, literal(')')); }
    } else {
      if (w) arrayPush(calendar, w);
      const components = arrayFilter((en24 ? [d, m, y] : [m, d, y]), Boolean);
      if (components.length && w) arrayPush(calendar, literal(', '));
      for (let i = 0; i < components.length; i++) {
        if (i) arrayPush(calendar, literal(longMonth ? components[i].type === 'year' && !en24 && d ? ', ' : ' ' : '/'));
        arrayPush(calendar, components[i]);
      }
      if (era) { if (calendar.length) arrayPush(calendar, literal(' ')); arrayPush(calendar, era); }
    }
    const period = part('dayPeriod', ko ? hour < 12 ? '오전' : '오후' : fs.dayPeriod ? hour === 12 && !get('Minutes') ? 'noon' : hour < 12 ? 'in the morning' : hour < 18 ? 'in the afternoon' : 'in the evening' : hour < 12 ? 'AM' : 'PM');
    const hasPeriod = fs.dayPeriod || fs.hour && resolved.hour12;
    if (ko && hasPeriod) { arrayPush(time, period); if (fs.hour || fs.minute || fs.second) arrayPush(time, literal(' ')); }
    if (fs.hour) {
      if (resolved.hour12) hour = hour % 12 || (resolved.hourCycle === 'h11' ? 0 : 12);
      else if (resolved.hourCycle === 'h24' && hour === 0) hour = 24;
      arrayPush(time, part('hour', printNumeric(hour, fs.hour === '2-digit' || !ko && resolved.hourCycle === 'h23' ? '2-digit' : 'numeric')));
      if (ko && !fs.minute && !fs.second) arrayPush(time, literal('시'));
    }
    for (const [field, value] of [['minute', get('Minutes')], ['second', get('Seconds')]]) if (fs[field]) {
      if (time.length && time[time.length - 1].type !== 'literal') arrayPush(time, literal(':'));
      arrayPush(time, part(field, printNumeric(value, fs.hour || field === 'second' && fs.minute ? '2-digit' : fs[field])));
    }
    if (fs.fractionalSecondDigits) {
      if (time.length) arrayPush(time, literal('.'));
      arrayPush(time, part('fractionalSecond', pad(get('Milliseconds'), 3).slice(0, fs.fractionalSecondDigits)));
    }
    if (!ko && hasPeriod) { if (time.length) arrayPush(time, literal(' ')); arrayPush(time, period); }
    if (fs.timeZoneName) {
      if (time.length) arrayPush(time, literal(' '));
      const long = fs.timeZoneName.startsWith('long');
      arrayPush(time, part('timeZoneName', utc ? fs.timeZoneName.endsWith('Offset') ? 'GMT' : long ? ko ? '협정 세계시' : 'Coordinated Universal Time' : 'UTC' : localZoneName(date, long)));
    }
    arrayPush(out, ...calendar);
    if (calendar.length && time.length) arrayPush(out, literal(resolved.dateStyle && resolved.timeStyle && !ko && ['long', 'full'].includes(resolved.dateStyle) ? ' at ' : ko ? ' ' : ', '));
    arrayPush(out, ...time);
    return out;
  }
  class DateTimeFormat {
    #format; #settings;
    constructor(locales, options) { this.#settings = dateSettings(locales, options); }
    get format() { return this.#format || (this.#format = value => flatten(this.formatToParts(value)).replace(/ /g, ' ')); }
    formatToParts(value) { return dateParts(value, this.#settings); }
    formatRange(start, end) { if (Number(start) > Number(end)) throw new RangeError('Invalid date range'); const first = this.format(start), second = this.format(end); return first === second ? first : first + ' – ' + second; }
    resolvedOptions() { return { ...this.#settings.resolved }; }
  }

  class PluralRules {
    constructor(locales, options) {
      options = useOptions(options);
      const locale = localeOf(locales), type = pick(options, 'type', ['cardinal', 'ordinal'], 'cardinal');
      settings(this, { locale, type, minimumIntegerDigits: integer(options, 'minimumIntegerDigits', 1, 21, 1), ...fractionOptions(options, 0, 3) });
    }
    select(value) {
      const options = this._options;
      value = Math.abs(Number(value));
      if (korean(options.locale) || !Number.isFinite(value)) return 'other';
      const [digits, fraction] = decimalRound(value, options.maximumFractionDigits, options.minimumFractionDigits);
      const int = Number(digits);
      if (fraction) return 'other';
      if (options.type === 'cardinal') return int === 1 ? 'one' : 'other';
      const last = int % 10, two = int % 100;
      return last === 1 && two !== 11 ? 'one' : last === 2 && two !== 12 ? 'two' : last === 3 && two !== 13 ? 'few' : 'other';
    }
    selectRange(start, end) { Number(start); Number(end); return 'other'; }
    resolvedOptions() { const options = this._options; return { ...options, pluralCategories: korean(options.locale) ? ['other'] : options.type === 'ordinal' ? ['few', 'one', 'two', 'other'] : ['one', 'other'] }; }
  }
  const relativeNames = { year: '년', quarter: '분기', month: '개월', week: '주', day: '일', hour: '시간', minute: '분', second: '초' };
  const relativeShort = { year: 'yr.', quarter: 'qtr.', month: 'mo.', week: 'wk.', day: 'day', hour: 'hr.', minute: 'min.', second: 'sec.' };
  const relativeNarrow = { year: 'y', quarter: 'q', month: 'mo', week: 'w', day: 'd', hour: 'h', minute: 'm', second: 's' };
  const dayOffsets = { '-2': '그저께', '-1': '어제', 0: '오늘', 1: '내일', 2: '모레' };
  class RelativeTimeFormat {
    constructor(locales, options) {
      options = useOptions(options);
      const locale = localeOf(locales), numeric = pick(options, 'numeric', ['always', 'auto'], 'always'), style = pick(options, 'style', ['long', 'short', 'narrow'], 'long');
      settings(this, { locale, style, numeric, numberingSystem: 'latn' });
    }
    format(value, unit) { return flatten(this.formatToParts(value, unit)); }
    formatToParts(value, unit) {
      const { locale, style, numeric } = this._options, ko = korean(locale);
      value = Number(value); unit = String(unit).replace(/s$/, '');
      if (!Number.isFinite(value) || !objectHasOwn(relativeNames, unit)) throw new RangeError('Invalid relative time');
      if (numeric === 'auto') {
        if (unit === 'day') { const label = ko ? dayOffsets[value] : ({ '-1': 'yesterday', 0: 'today', 1: 'tomorrow' })[value]; if (label) return [literal(label)]; }
        if (value === 0 && unit === 'second') return [literal(ko ? '지금' : 'now')];
        if (Math.abs(value) <= 1 && Math.trunc(value) === value && ['week', 'month', 'quarter', 'year'].includes(unit)) {
          if (!ko) return [literal((value < 0 ? 'last ' : value > 0 ? 'next ' : 'this ') + unit)];
          const labels = { week: ['지난주', '이번 주', '다음 주'], month: ['지난달', '이번 달', '다음 달'], quarter: ['지난 분기', '이번 분기', '다음 분기'], year: ['작년', '올해', '내년'] };
          return [literal(labels[unit][value + 1])];
        }
      }
      const past = value < 0 || Object.is(value, -0), abs = Math.abs(value);
      const number = arrayMap(new NumberFormat(locale).formatToParts(abs), part => ({ ...part, unit }));
      if (ko) return [...number, literal(relativeNames[unit] + (past ? ' 전' : ' 후'))];
      const label = style === 'narrow' ? relativeNarrow[unit] : style === 'short' ? relativeShort[unit] : unit;
      const plural = style !== 'narrow' && abs !== 1 && (style === 'long' || unit === 'day');
      const suffix = (style === 'narrow' && unit !== 'day' ? '' : ' ') + label + (plural ? 's' : '');
      return past ? [...number, literal(suffix + ' ago')] : [literal('in '), ...number, literal(suffix)];
    }
    resolvedOptions() { return { ...this._options }; }
  }
  class ListFormat {
    constructor(locales, options) {
      options = useOptions(options);
      settings(this, { locale: localeOf(locales), type: pick(options, 'type', ['conjunction', 'disjunction', 'unit'], 'conjunction'), style: pick(options, 'style', ['long', 'short', 'narrow'], 'long') });
    }
    format(list) { return flatten(this.formatToParts(list)); }
    formatToParts(list) {
      const values = list === undefined ? [] : arrayFrom(list), { locale, type, style } = this._options, ko = korean(locale);
      if (arraySome(values, value => typeof value !== 'string')) throw new TypeError('List elements must be strings');
      const parts = [];
      for (let i = 0; i < values.length; i++) {
        if (i) {
          let sep = ', ';
          if (type === 'unit') { if (style === 'narrow' || ko) sep = ' '; }
          else if (type === 'conjunction' && style === 'narrow' && !ko) sep = ', ';
          else if (i === values.length - 1) {
            const word = type === 'disjunction' ? ko ? '또는' : 'or' : ko ? '및' : style === 'short' ? '&' : 'and';
            sep = (!ko && i > 1 ? ', ' : ' ') + word + ' ';
          }
          arrayPush(parts, literal(sep));
        }
        arrayPush(parts, part('element', values[i]));
      }
      return parts;
    }
    resolvedOptions() { return { ...this._options }; }
  }
  function compareLex(a, b, numeric) {
    if (!numeric) return a === b ? 0 : a < b ? -1 : 1;
    const chunks = a.match(/\d+|\D+/g) || [], rest = b.match(/\d+|\D+/g) || [];
    for (let i = 0; i < Math.min(chunks.length, rest.length); i++) {
      let x = chunks[i], y = rest[i];
      if (/^\d/.test(x) && /^\d/.test(y)) {
        x = x.replace(/^0+(?=\d)/, ''); y = y.replace(/^0+(?=\d)/, '');
        if (x.length !== y.length) return x.length < y.length ? -1 : 1;
      }
      if (x !== y) return x < y ? -1 : 1;
    }
    return Math.sign(chunks.length - rest.length);
  }
  class Collator {
    #compare;
    constructor(locales, options) {
      options = useOptions(options);
      const locale = localeOf(locales), tag = new Locale(locale);
      settings(this, { locale, usage: pick(options, 'usage', ['sort', 'search'], 'sort'), sensitivity: pick(options, 'sensitivity', ['base', 'accent', 'case', 'variant'], 'variant'),
        ignorePunctuation: !!options.ignorePunctuation, collation: 'default', numeric: options.numeric === undefined ? tag.numeric : !!options.numeric,
        caseFirst: pick(options, 'caseFirst', ['upper', 'lower', 'false'], tag.caseFirst || 'false') });
    }
    get compare() { return this.#compare || (this.#compare = (a, b) => {
      const { numeric, ignorePunctuation, sensitivity, caseFirst, locale } = this._options;
      a = String(a).normalize('NFC'); b = String(b).normalize('NFC');
      if (ignorePunctuation) { a = a.replace(/\p{P}/gu, ''); b = b.replace(/\p{P}/gu, ''); }
      const base = value => value.toLowerCase().normalize('NFD').replace(/\p{M}/gu, '').normalize('NFC');
      const x = base(a), y = base(b);
      let order = compareLex(x, y, numeric);
      if (order && korean(locale)) {
        const hangulA = /^[\u1100-\u11ff\uac00-\ud7af]/.test(x), hangulB = /^[\u1100-\u11ff\uac00-\ud7af]/.test(y);
        if (hangulA !== hangulB) order = hangulA ? -1 : 1;
      }
      if (order || sensitivity === 'base') return order;
      if (sensitivity === 'accent' || sensitivity === 'variant') { order = compareLex(a.toLowerCase(), b.toLowerCase(), numeric); if (order || sensitivity === 'accent') return order; }
      if (a === b) return 0;
      for (let i = 0; i < Math.min(a.length, b.length); i++) {
        if (a[i] === b[i]) continue;
        if (a[i].toLowerCase() === b[i].toLowerCase()) return (a[i] === a[i].toUpperCase()) === (caseFirst === 'upper') ? -1 : 1;
      }
      return sensitivity === 'case' ? 0 : compareLex(a, b, numeric);
    }); }
    resolvedOptions() { return { ...this._options }; }
  }
  const displayRegions = { US: ['United States', '미국'], KR: ['South Korea', '대한민국'], KP: ['North Korea', '조선민주주의인민공화국'], GB: ['United Kingdom', '영국'], CN: ['China', '중국'], JP: ['Japan', '일본'], CA: ['Canada', '캐나다'], DE: ['Germany', '독일'], FR: ['France', '프랑스'], IN: ['India', '인도'], AU: ['Australia', '오스트레일리아'], RU: ['Russia', '러시아'], TW: ['Taiwan', '대만'], EU: ['European Union', '유럽 연합'], '001': ['world', '세계'] };
  const displayLanguages = { en: ['English', '영어'], ko: ['Korean', '한국어'], ja: ['Japanese', '일본어'], zh: ['Chinese', '중국어'], de: ['German', '독일어'], fr: ['French', '프랑스어'], es: ['Spanish', '스페인어'], it: ['Italian', '이탈리아어'], ar: ['Arabic', '아랍어'], ru: ['Russian', '러시아어'], hi: ['Hindi', '힌디어'], he: ['Hebrew', '히브리어'], pt: ['Portuguese', '포르투갈어'], vi: ['Vietnamese', '베트남어'] };
  const displayScripts = { Latn: ['Latin', '라틴 문자'], Kore: ['Korean', '한국 문자'], Hang: ['Hangul', '한글'], Hani: ['Han', '한자'], Hans: ['Simplified', '간체'], Hant: ['Traditional', '번체'], Cyrl: ['Cyrillic', '키릴 문자'], Arab: ['Arabic', '아랍 문자'], Jpan: ['Japanese', '일본 문자'] };
  const displayCalendars = { gregory: ['Gregorian Calendar', '그레고리력'], iso8601: ['ISO-8601 Calendar', 'ISO-8601 달력'], buddhist: ['Buddhist Calendar', '불교력'], japanese: ['Japanese Calendar', '일본력'], chinese: ['Chinese Calendar', '중국력'], hebrew: ['Hebrew Calendar', '히브리력'] };
  const displayFields = { year: ['year', '년'], quarter: ['quarter', '분기'], month: ['month', '월'], weekOfYear: ['week', '주'], day: ['day', '일'], dayOfYear: ['day of year', '연중 일'], weekday: ['day of the week', '요일'], dayPeriod: ['AM/PM', '오전/오후'], hour: ['hour', '시'], minute: ['minute', '분'], second: ['second', '초'], timeZoneName: ['time zone', '시간대'], era: ['era', '연호'] };
  class DisplayNames {
    constructor(locales, options) {
      options = useOptions(options);
      const type = pick(options, 'type', ['language', 'region', 'script', 'currency', 'calendar', 'dateTimeField']);
      if (type === undefined) throw new TypeError('Missing display name type');
      settings(this, { locale: localeOf(locales), style: pick(options, 'style', ['long', 'short', 'narrow'], 'long'), type,
        fallback: pick(options, 'fallback', ['code', 'none'], 'code'), ...(type === 'language' ? { languageDisplay: pick(options, 'languageDisplay', ['dialect', 'standard'], 'dialect') } : {}) });
    }
    of(code) {
      const { type, locale, fallback, languageDisplay } = this._options, index = korean(locale) ? 1 : 0;
      code = String(code);
      let value;
      if (type === 'region') {
        if (!/^(?:[a-z]{2}|\d{3})$/i.test(code)) throw new RangeError('Invalid region');
        code = code.toUpperCase(); value = displayRegions[code]?.[index];
      } else if (type === 'language') {
        const tag = new Locale(code); code = tag.baseName;
        const base = displayLanguages[tag.language]?.[index], region = displayRegions[tag.region]?.[index], script = displayScripts[tag.script]?.[index];
        if (base) {
          if (languageDisplay === 'dialect' && tag.language === 'en' && tag.region === 'US') value = index ? '미국 영어' : 'American English';
          else if (languageDisplay === 'dialect' && tag.language === 'en' && tag.region === 'GB') value = index ? '영국 영어' : 'British English';
          else if (languageDisplay === 'dialect' && tag.language === 'zh' && tag.script) value = index ? '중국어(' + (script || tag.script) + ')' : (script || tag.script) + ' Chinese';
          else value = base + (region || script ? ' (' + arrayFilter([script, region], Boolean).join(', ') + ')' : '');
        }
      } else if (type === 'script') {
        if (!/^[a-z]{4}$/i.test(code)) throw new RangeError('Invalid script');
        code = capitalize(code); value = displayScripts[code]?.[index];
      } else if (type === 'currency') {
        if (!/^[a-z]{3}$/i.test(code)) throw new RangeError('Invalid currency');
        code = code.toUpperCase(); value = currencyNames[code]?.[index ? 2 : 0];
        if (value && !index) value = regexpReplace(/\b[a-z]/g, value, c => c.toUpperCase());
      } else if (type === 'calendar') {
        if (!/^[a-z0-9]{3,8}(?:-[a-z0-9]{3,8})*$/i.test(code)) throw new RangeError('Invalid calendar');
        code = code.toLowerCase(); value = displayCalendars[code]?.[index];
      } else {
        if (!objectHasOwn(displayFields, code)) throw new RangeError('Invalid date/time field');
        value = displayFields[code][index];
      }
      return value ?? (fallback === 'code' ? code : undefined);
    }
    resolvedOptions() { return { ...this._options }; }
  }

  const cjk = /[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af\uf900-\ufaff\u{20000}-\u{323af}]/u;
  const mark = /[\p{Mark}\u{1F3FB}-\u{1F3FF}\u{E0020}-\u{E007F}]/u;
  const word = /[\p{Letter}\p{Number}\p{Mark}_]/u;
  const regional = /[\u{1F1E6}-\u{1F1FF}]/u;
  function hangulKind(cp) {
    if (/[\u1100-\u115f\ua960-\ua97c]/u.test(cp)) return 'L';
    if (/[\u1160-\u11a7\ud7b0-\ud7c6]/u.test(cp)) return 'V';
    if (/[\u11a8-\u11ff\ud7cb-\ud7fb]/u.test(cp)) return 'T';
    const point = cp.charCodeAt(0);
    return point >= 0xac00 && point <= 0xd7a3 ? (point - 0xac00) % 28 ? 'T' : 'V' : '';
  }
  function* segments(input, granularity) {
    let i = 0;
    const cp = index => index < input.length ? String.fromCodePoint(input.codePointAt(index)) : '';
    while (i < input.length) {
      const index = i, start = cp(i);
      i += start.length;
      let wordLike = false;
      if (granularity === 'grapheme') {
        if (start === '\r' && cp(i) === '\n') i++;
        else if (regional.test(start) && regional.test(cp(i))) i += cp(i).length;
        else {
          let syllable = hangulKind(start);
          while (i < input.length) {
            const next = cp(i), kind = hangulKind(next);
            if (mark.test(next)) i += next.length;
            else if (next === '\u200d') { i += next.length; i += cp(i).length; }
            else if (kind && (syllable === 'L' && kind !== 'T' || syllable === 'V' && kind !== 'L' || syllable === 'T' && kind === 'T')) { i += next.length; syllable = kind; }
            else break;
          }
        }
      } else if (granularity === 'word') {
        if (word.test(start)) {
          wordLike = true;
          if (!cjk.test(start)) while (i < input.length) {
            const next = cp(i);
            if (word.test(next) && !cjk.test(next)) i += next.length;
            else if ((next === "'" || next === '’') && word.test(cp(i + next.length))) i += next.length;
            else break;
          }
        } else if (/\s/.test(start)) while (i < input.length && /\s/.test(cp(i))) i += cp(i).length;
      } else {
        while (i < input.length && !/[.!?。！？]/.test(input[i - 1])) i += cp(i).length;
        while (i < input.length && /\s/.test(input[i])) i++;
      }
      const record = { segment: input.slice(index, i), index, input };
      if (granularity === 'word') record.isWordLike = wordLike;
      yield record;
    }
  }
  class Segments {
    #input; #granularity;
    constructor(input, granularity) { this.#input = input; this.#granularity = granularity; }
    [Symbol.iterator]() { return segments(this.#input, this.#granularity); }
    containing(index = 0) {
      index = Math.trunc(Number(index)) || 0;
      if (index < 0 || index >= this.#input.length) return undefined;
      for (const record of this) if (index < record.index + record.segment.length) return record;
    }
  }
  class Segmenter {
    constructor(locales, options) { options = useOptions(options); settings(this, { locale: localeOf(locales), granularity: pick(options, 'granularity', ['grapheme', 'word', 'sentence'], 'grapheme') }); }
    segment(value) { return new Segments(String(value), this._options.granularity); }
    resolvedOptions() { return { ...this._options }; }
  }

  function supportedLocalesOf(locales, options) {
    options = useOptions(options); pick(options, 'localeMatcher', ['lookup', 'best fit'], 'best fit');
    return getCanonicalLocales(locales);
  }
  function callable(ctor) {
    const wrapper = function (...args) { return new ctor(...args); };
    objectDefineProperty(wrapper, 'name', { __proto__: null, value: ctor.name });
    wrapper.prototype = ctor.prototype;
    objectDefineProperty(ctor.prototype, 'constructor', { __proto__: null, value: wrapper, configurable: true, writable: true });
    return wrapper;
  }
  const Intl = { getCanonicalLocales, Locale };
  for (const ctor of [DateTimeFormat, NumberFormat, PluralRules, RelativeTimeFormat, ListFormat, Collator, DisplayNames, Segmenter, Locale]) {
    objectDefineProperty(ctor.prototype, Symbol.toStringTag, { __proto__: null, value: 'Intl.' + ctor.name, configurable: true });
    if (ctor !== Locale) {
      const exposed = ctor === DateTimeFormat || ctor === NumberFormat || ctor === Collator ? callable(ctor) : ctor;
      objectDefineProperty(exposed, 'supportedLocalesOf', { __proto__: null, value: supportedLocalesOf, configurable: true, writable: true });
      objectDefineProperty(Intl, ctor.name, { __proto__: null, value: exposed, configurable: true, writable: true });
    }
  }
  objectDefineProperty(Intl, Symbol.toStringTag, { __proto__: null, value: 'Intl', configurable: true });
  const method = (proto, name, value) => objectDefineProperty(proto, name, { __proto__: null, value, writable: true, configurable: true });
  const dateLocale = (self, locales, options, mode) => {
    const date = functionCall(Date.prototype.getTime, self);
    if (!Number.isFinite(date)) return 'Invalid Date';
    options = useOptions(options);
    const fields = mode === 'date' ? dateFields : mode === 'time' ? timeFields : dateFields.concat(timeFields);
    if (!options.dateStyle && !options.timeStyle && !arraySome(fields, key => options[key] !== undefined)) {
      const defaults = mode === 'date' ? { year: 'numeric', month: 'numeric', day: 'numeric' } : mode === 'time' ? { hour: 'numeric', minute: 'numeric', second: 'numeric' } : { year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric' };
      options = objectAssign(objectCreate(options), defaults);
    }
    if (mode === 'date' && options.timeStyle !== undefined || mode === 'time' && options.dateStyle !== undefined) throw new TypeError('Invalid date/time style');
    return new DateTimeFormat(locales, options).format(date);
  };
  method(Number.prototype, 'toLocaleString', function (locales, options) { return new NumberFormat(locales, options).format(functionCall(Number.prototype.valueOf, this)); });
  method(Date.prototype, 'toLocaleString', function (locales, options) { return dateLocale(this, locales, options, 'both'); });
  method(Date.prototype, 'toLocaleDateString', function (locales, options) { return dateLocale(this, locales, options, 'date'); });
  method(Date.prototype, 'toLocaleTimeString', function (locales, options) { return dateLocale(this, locales, options, 'time'); });
  method(String.prototype, 'localeCompare', function (other, locales, options) { if (this == null) throw new TypeError('Invalid string receiver'); return new Collator(locales, options).compare(this, other); });
  objectDefineProperty(g, 'Intl', { __proto__: null, value: Intl, configurable: true, writable: true });
})
