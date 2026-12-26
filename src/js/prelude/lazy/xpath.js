(function (n, g, S) {
  'use strict';
  const {
    NativeFinalizationRegistry,NativeWeakRef,SafeMap,SafeSet,SafeWeakMap,arrayFrom,
    arrayIsArray,arrayMap,arrayPush,arrayReduce,arraySome,arraySort,
    objectCreate,objectDefineProperty,registryRegister,weakDeref
  } = S.primordials;
  const HTML = 'http://www.w3.org/1999/xhtml';
  const XML = 'http://www.w3.org/XML/1998/namespace';
  const XMLNS = 'http://www.w3.org/2000/xmlns/';
  const MAX_DEPTH = 96;
  const hidden = {};
  const fail = (name, message) => { throw new S.DOMException(message, name); };
  const syntax = message => fail('SyntaxError', message);
  const space = /[ \t\r\n]/;
  const spaces = /[ \t\r\n]+/g;
  const strip = s => s.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, '');
  const axisNames = new SafeSet(['ancestor','ancestor-or-self','attribute','child','descendant','descendant-or-self',
    'following','following-sibling','namespace','parent','preceding','preceding-sibling','self']);
  const nodeTests = new SafeSet(['node','text','comment','processing-instruction']);
  const operators = new SafeMap([['or',1],['and',2],['=',3],['!=',3],['<',4],['<=',4],['>',4],['>=',4],
    ['+',5],['-',5],['*',6],['div',6],['mod',6]]);
  const qnamePart = /[\p{L}\p{Nl}_][\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}.\-\u00B7]*/uy;
  const decimal = /(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)/y;
  function lex(input) {
    const tokens = [];
    for (let i = 0; i < input.length;) {
      const c = input[i];
      if (space.test(c)) { i++; continue; }
      if (tokens.length === 32768) syntax('XPath has too many tokens');
      const start = i;
      if (c === '"' || c === "'") {
        const end = input.indexOf(c, i + 1);
        if (end === -1) syntax('Unterminated XPath string at ' + i);
        arrayPush(tokens, {kind:'string', value:input.slice(i + 1,end), start});
        i = end + 1;
        continue;
      }
      decimal.lastIndex = i;
      const number = decimal.exec(input);
      if (number) { arrayPush(tokens, {kind:'number', value:Number(number[0]), start}); i = decimal.lastIndex; continue; }
      qnamePart.lastIndex = i;
      const name = qnamePart.exec(input);
      if (name) { arrayPush(tokens, {kind:'name', value:name[0], start}); i = qnamePart.lastIndex; continue; }
      const pair = input.slice(i,i + 2);
      if (pair === '//' || pair === '..' || pair === '::' || pair === '!=' || pair === '<=' || pair === '>=') {
        arrayPush(tokens, {kind:'token', value:pair, start}); i += 2;
      } else if ('/@.:[](),|+-*=<>$'.includes(c)) {
        arrayPush(tokens, {kind:'token', value:c, start}); i++;
      } else syntax('Unexpected XPath character at ' + i);
    }
    arrayPush(tokens, {kind:'end', value:'', start:input.length});
    return tokens;
  }
  const nodeTest = {type:'node'};
  const selfStep = {axis:'self', test:nodeTest, predicates:[]};
  const descOrSelf = {axis:'descendant-or-self', test:nodeTest, predicates:[]};
  function parse(input, resolver) {
    const tokens = lex(input), namespaces = new SafeMap();
    let i = 0, depth = 0;
    const peek = offset => tokens[i + (offset || 0)] || tokens[tokens.length - 1];
    const at = val => peek().value === val && (peek().kind === 'token' || peek().kind === 'name');
    const take = val => { if (at(val)) { i++; return true; } return false; };
    const error = message => syntax(message + ' at XPath offset ' + peek().start);
    const expect = val => { if (!take(val)) error('Expected ' + val); };
    const name = () => { if (peek().kind !== 'name') error('Expected a name'); return tokens[i++].value; };
    function ns(prefix) {
      if (namespaces.has(prefix)) return namespaces.get(prefix);
      const value = prefix === 'xml' ? XML : resolver == null ? null : typeof resolver === 'function' ? resolver(prefix) : resolver.lookupNamespaceURI(prefix);
      if (value == null || value === '') fail('NamespaceError', 'Unresolved XPath prefix: ' + prefix);
      const uri = String(value);
      namespaces.set(prefix,uri);
      return uri;
    }
    function nested(fn) {
      if (++depth > MAX_DEPTH) syntax('XPath expression is too deeply nested');
      try { return fn(); } finally { depth--; }
    }
    function expression() { return nested(() => binary(1)); }
    function binary(min) {
      let left = unary();
      while (peek().kind === 'token' || peek().kind === 'name') {
        const op = peek().value, precedence = operators.get(op);
        if (!precedence || precedence < min) break;
        i++;
        left = {kind:'binary', op, left, right:binary(precedence + 1)};
      }
      return left;
    }
    function unary() {
      if (take('-')) return {kind:'negate', child:nested(unary)};
      let left = path();
      while (take('|')) left = {kind:'union', left, right:path()};
      return left;
    }
    function beginsStep() {
      if (at('.') || at('..') || at('*') || at('@')) return true;
      if (peek().kind !== 'name') return false;
      return peek(1).value !== '(' || nodeTests.has(peek().value);
    }
    function predicates() {
      const result = [];
      while (take('[')) { arrayPush(result, expression()); expect(']'); }
      return result;
    }
    function step() {
      if (take('.')) return {...selfStep,predicates:predicates()};
      if (take('..')) return {axis:'parent',test:nodeTest,predicates:predicates()};
      let axis = 'child';
      if (take('@')) axis = 'attribute';
      else if (peek().kind === 'name' && peek(1).value === '::') {
        axis = name(); i++;
        if (!axisNames.has(axis)) error('Unknown XPath axis ' + axis);
      }
      let test;
      if (take('*')) test = {type:'name',local:'*',uri:null,anyNamespace:true};
      else {
        const first = name();
        if (take('(')) {
          if (!nodeTests.has(first)) error('Unknown node test ' + first);
          let target = null;
          if (first === 'processing-instruction' && peek().kind === 'string') target = tokens[i++].value;
          expect(')');
          test = {type:first,target};
        } else if (take(':')) {
          const uri = ns(first), local = take('*') ? '*' : name();
          test = {type:'name',uri,local,anyNamespace:false};
        } else test = {type:'name',local:first,uri:null,anyNamespace:false};
      }
      return {axis,test,predicates:predicates()};
    }
    function primary() {
      const t = peek();
      if (t.kind === 'string' || t.kind === 'number') { i++; return {kind:'literal',value:t.value}; }
      if (take('(')) { const x = expression(); expect(')'); return x; }
      if (take('$')) error('XPath DOM expressions cannot use variable bindings');
      if (t.kind !== 'name') error('Expected an expression');
      const fn = name();
      expect('(');
      const args = [];
      if (!take(')')) { do { arrayPush(args, expression()); } while (take(',')); expect(')'); }
      const signature = builtins.get(fn);
      if (!signature) error('Unknown XPath function ' + fn);
      if (args.length < signature.min || args.length > signature.max) error('Wrong number of arguments for ' + fn);
      return {kind:'call',name:fn,fn:signature.implementation,args};
    }
    function path() {
      let steps = [], base = null;
      if (take('/')) {
        base = 'root';
        if (!beginsStep()) return {kind:'path',base,steps};
        arrayPush(steps, step());
      } else if (take('//')) {
        base = 'root'; arrayPush(steps, descOrSelf, step());
      } else if (beginsStep()) arrayPush(steps, step());
      else {
        base = primary();
        const filters = predicates();
        if (filters.length) base = {kind:'filter',base,predicates:filters};
        if (!at('/') && !at('//')) return base;
      }
      while (at('/') || at('//')) {
        if (take('//')) arrayPush(steps, descOrSelf); else i++;
        arrayPush(steps, step());
      }
      const fast = attributePrefixPlan(steps);
      if (!fast) {
        const compact = [];
        for (let i = 0; i < steps.length; i++) {
          const a = steps[i], b = steps[i + 1];
          if (a.axis === 'descendant-or-self' && a.test.type === 'node' && !a.predicates.length && b?.axis === 'child' && !b.predicates.length) {
            arrayPush(compact, {...b,axis:'descendant'}); i++;
          } else arrayPush(compact, a);
        }
        steps = compact;
      }
      return {kind:'path',base,steps,fast};
    }
    const tree = expression();
    if (peek().kind !== 'end') error('Unexpected token ' + peek().value);
    return tree;
  }
  function universalStep(step, axis, type) {
    return step?.axis === axis && step.test.type === type && (type !== 'name' || step.test.anyNamespace) && !step.predicates.length;
  }
  function attributePrefixPlan(steps) {
    const offset = universalStep(steps[0], 'self','node') ? 1 : 0;
    if (steps.length !== offset + 2 || !universalStep(steps[offset], 'descendant-or-self','node')) return null;
    const last = steps[offset + 1], test = last.predicates[0];
    if (last.axis !== 'child' || !last.test.anyNamespace || last.predicates.length !== 1 || test.kind !== 'path' || test.base !== null || test.steps.length !== 1) return null;
    const attr = test.steps[0];
    if (attr.axis !== 'attribute' || !attr.test.anyNamespace || attr.predicates.length !== 1) return null;
    const prefixes = [], pending = [attr.predicates[0]];
    while (pending.length) {
      const node = pending.pop();
      if (node.kind === 'binary' && node.op === 'or') { arrayPush(pending, node.right, node.left); continue; }
      if (node.kind !== 'call' || node.name !== 'starts-with' || node.args.length !== 2 ||
          node.args[0].kind !== 'call' || node.args[0].name !== 'name' || node.args[0].args.length ||
          node.args[1].kind !== 'literal' || typeof node.args[1].value !== 'string') return null;
      arrayPush(prefixes, node.args[1].value);
    }
    return prefixes;
  }

  function attrRef(owner, uri, prefix, local, value, ref) { return {owner, uri, prefix, local, value, ref, kind:2}; }
  const numeric = node => typeof node === 'number';
  const type = node => numeric(node) ? n.type(node) : node.kind;
  const parent = node => numeric(node) ? n.par(node) : node.owner;
  const xpathRoot = node => numeric(node) ? n.root(node) || node : node.owner ? n.root(node.owner) || node.owner : node;
  function contextNode(node) {
    const id = S.unwrap(node);
    if (id) {
      if (n.type(id) === 10) fail('NotSupportedError', 'DocumentType is not an XPath context node');
      return textHead(id);
    }
    if (node instanceof g.Attr) return attrRef(S.unwrap(node.ownerElement), node.namespaceURI, node.prefix, node.localName, node.value, node);
    const namespace = namespaceData.get(node);
    if (namespace) return namespace;
    throw new TypeError('Expected an XPath context node');
  }
  const textType = t => t === 3 || t === 4;
  function textHead(id) {
    if (textType(n.type(id))) {
      for (let sibling = n.ps(id); sibling && textType(n.type(sibling)); sibling = n.ps(sibling)) id = sibling;
    }
    return id;
  }
  function isXPathNode(id) {
    const t = n.type(id);
    if (!t || t === 10) return false;
    if (!textType(t)) return true;
    const prev = n.ps(id);
    return !prev || !textType(n.type(prev));
  }
  function stringValue(node) {
    if (!numeric(node)) return node.value;
    const t = n.type(node);
    if (textType(t)) {
      let text = n.data(node);
      for (let id = n.nx(node); id && textType(n.type(id)); id = n.nx(id)) text += n.data(id);
      return text;
    }
    if (t === 7 || t === 8) return n.data(node);
    if (t === 1 || t === 11) return n.tc(node);
    if (t === 9) {
      let text = '';
      for (const child of n.kids(node)) {
        const kind = n.type(child);
        if (kind === 1) text += n.tc(child);
        else if (textType(kind)) text += n.data(child);
      }
      return text;
    }
    return '';
  }
  function localName(node) {
    if (!numeric(node)) return node.local;
    const t = n.type(node);
    return t === 1 || t === 7 ? n.name(node) : '';
  }
  function qualifiedName(node) {
    if (!numeric(node)) return node.prefix ? node.prefix + ':' + node.local : node.local;
    const name = localName(node), prefix = name && n.prefix(node);
    return prefix ? prefix + ':' + name : name;
  }
  const namespaceURI = node => numeric(node) ? n.ns(node) || '' : node.uri || '';
  function sameNode(a,b) {
    return a === b || !numeric(a) && !numeric(b) && a.kind === b.kind && a.owner === b.owner &&
      (a.owner ? a.local === b.local && a.uri === b.uri : a.ref === b.ref);
  }
  function compareNodes(a,b) {
    if (sameNode(a,b)) return 0;
    const aid = numeric(a) ? a : a.owner;
    const bid = numeric(b) ? b : b.owner;
    if (aid !== bid) return !aid || !bid ? Math.sign(aid - bid) : n.cmp(aid,bid);
    if (numeric(a)) return -1;
    if (numeric(b)) return 1;
    if (a.kind !== b.kind) return a.kind === 13 ? -1 : 1;
    return (a.order ?? -1) - (b.order ?? -1) || (a.local < b.local ? -1 : a.local > b.local ? 1 : a.uri < b.uri ? -1 : 1);
  }
  function ordered(nodes) {
    if (nodes.length < 2) return nodes;
    arraySort(nodes, compareNodes);
    let keep = 1;
    for (let i = 1; i < nodes.length; i++) if (!sameNode(nodes[i],nodes[keep-1])) nodes[keep++] = nodes[i];
    nodes.length = keep;
    return nodes;
  }
  function nodeSet(value) {
    if (!arrayIsArray(value)) throw new TypeError('An XPath node-set is required');
    return value;
  }
  function* attributes(id) {
    if (!numeric(id) || n.type(id) !== 1) return;
    const attrs = n.attrs(id);
    for (let i = 0; i < attrs.length; i += 4) if (attrs[i] !== XMLNS) {
      const attr = attrRef(id, attrs[i], attrs[i+1], attrs[i+2], attrs[i+3]);
      attr.order = i;
      yield attr;
    }
  }
  function* namespaces(id) {
    if (!numeric(id) || n.type(id) !== 1) return;
    const seen = new SafeSet(['xml','xmlns']);
    let order = 0;
    for (let p = id; p && n.type(p) === 1; p = n.par(p)) {
      const attrs = n.attrs(p);
      for (let i = 0; i < attrs.length; i += 4) if (attrs[i] === XMLNS) {
        const prefix = attrs[i+1] ? attrs[i+2] : '';
        if (!seen.has(prefix)) {
          seen.add(prefix);
          if (attrs[i+3]) yield {kind:13,owner:id,local:prefix,prefix:null,uri:null,value:attrs[i+3],order:order++};
        }
      }
      const uri = n.ns(p), prefix = n.prefix(p) || '';
      if (uri && !seen.has(prefix)) {
        seen.add(prefix);
        yield {kind:13,owner:id,local:prefix,prefix:null,uri:null,value:uri,order:order++};
      }
    }
    yield {kind:13,owner:id,local:'xml',prefix:null,uri:null,value:XML,order};
  }
  function afterSubtree(node, root) {
    for (; node && node !== root; node = n.par(node)) {
      const sibling = n.nx(node);
      if (sibling) return sibling;
    }
    return 0;
  }
  const nextTree = (node, root) => n.fc(node) || afterSubtree(node,root);
  function* axisNodes(node, axis, test) {
    let id;
    const raw = numeric(node);
    switch (axis) {
      case 'self': yield node; return;
      case 'parent': id = parent(node); if (id) yield id; return;
      case 'attribute': yield* attributes(node); return;
      case 'namespace': yield* namespaces(node); return;
      case 'ancestor-or-self': yield node;
      case 'ancestor':
        for (let p = parent(node); p; p = n.par(p)) yield p;
        return;
      case 'descendant-or-self': yield node;
      case 'descendant':
        if (!raw) return;
        if (test.type === 'name') yield* n.byTag(node,'*');
        else for (let id = n.fc(node); id; id = nextTree(id,node)) if (isXPathNode(id)) yield id;
        return;
      case 'child':
        if (raw) {
          const children = test.type === 'name' ? n.els(node) : n.kids(node);
          for (const id of children) if (test.type === 'name' || isXPathNode(id)) yield id;
        }
        return;
      case 'following-sibling':
      case 'preceding-sibling':
        if (raw) {
          const step = axis === 'following-sibling' ? n.nx : n.ps;
          for (let id = step(node); id; id = step(id)) if (isXPathNode(id)) yield id;
        }
        return;
      case 'following': {
        const root = xpathRoot(node);
        id = raw ? afterSubtree(node,root) : node.owner ? nextTree(node.owner,root) : 0;
        for (; id; id = nextTree(id,root)) if (isXPathNode(id)) yield id;
        return;
      }
      case 'preceding': {
        let cursor = raw ? node : node.owner;
        const ancestors = new SafeSet();
        for (let p = cursor ? n.par(cursor) : 0; p; p = n.par(p)) ancestors.add(p);
        while (cursor) {
          let p = n.ps(cursor);
          if (p) {
            for (let child = n.lc(p); child; child = n.lc(p)) p = child;
          } else p = n.par(cursor);
          if (p && !ancestors.has(p) && isXPathNode(p)) yield p;
          cursor = p;
        }
      }
    }
  }
  function matches(node, step, html) {
    const test = step.test;
    if (test.type === 'node') return true;
    const t = type(node);
    if (test.type === 'text') return textType(t);
    if (test.type === 'comment') return t === 8;
    if (test.type === 'processing-instruction') return t === 7 && (test.target === null || localName(node) === test.target);
    const principal = step.axis === 'attribute' ? 2 : step.axis === 'namespace' ? 13 : 1;
    if (t !== principal) return false;
    if (test.anyNamespace) return true;
    const uri = namespaceURI(node);
    const htmlName = html && (t === 1 && uri === HTML || t === 2 && !uri && node.owner && n.ns(node.owner) === HTML);
    if (test.uri !== null ? uri !== test.uri : uri && !(htmlName && t === 1)) return false;
    if (test.local === '*') return true;
    const local = localName(node);
    return htmlName ? local.toLowerCase() === test.local.toLowerCase() : local === test.local;
  }
  function prefixDescendants(roots, prefixes) {
    const selected = [];
    for (const root of roots) {
      if (!numeric(root)) continue;
      for (const id of n.byTag(root,'*')) {
        const attrs = n.attrs(id);
        find: for (let i = 0; i < attrs.length; i += 4) {
          if (attrs[i] === XMLNS) continue;
          const key = attrs[i+1] ? attrs[i+1] + ':' + attrs[i+2] : attrs[i+2];
          for (const prefix of prefixes) if (key.startsWith(prefix)) { arrayPush(selected, id); break find; }
        }
      }
    }
    return roots.length < 2 ? selected : ordered(selected);
  }
  function filter(nodes, predicates, ctx, depth) {
    for (const predicate of predicates) {
      const result = [], size = nodes.length;
      for (let i = 0; i < size; i++) {
        const value = evaluateNode(predicate,{node:nodes[i],position:i+1,size,html:ctx.html},depth+1);
        if (typeof value === 'number' ? value === i + 1 : boolean(value)) arrayPush(result, nodes[i]);
      }
      nodes = result;
    }
    return nodes;
  }
  const reverseAxes = new SafeSet(['ancestor','ancestor-or-self','preceding','preceding-sibling']);
  function evaluatePath(ast,ctx,depth) {
    let nodes = ast.base === null ? [ctx.node] : ast.base === 'root' ? [xpathRoot(ctx.node)] : nodeSet(evaluateNode(ast.base,ctx,depth+1));
    if (ast.fast) return prefixDescendants(nodes,ast.fast);
    for (const step of ast.steps) {
      const result = [];
      for (const context of nodes) {
        const local = step.predicates.length ? [] : result;
        for (const candidate of axisNodes(context,step.axis,step.test)) if (matches(candidate,step,ctx.html)) arrayPush(local, candidate);
        if (local !== result) for (const node of filter(local,step.predicates,ctx,depth)) arrayPush(result, node);
      }
      nodes = nodes.length > 1 ? ordered(result) : reverseAxes.has(step.axis) ? result.reverse() : result;
    }
    return nodes;
  }
  function number(value) {
    if (typeof value === 'number') return value;
    if (typeof value === 'boolean') return value ? 1 : 0;
    const text = strip(string(value));
    return /^-?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)$/.test(text) ? Number(text) : NaN;
  }
  function scalarNumber(value) {
    const str = String(value);
    if (!/[eE]/.test(str)) return str;
    const [coefficient, exponent] = str.split('e');
    const negative = coefficient[0] === '-', bits = (negative ? coefficient.slice(1) : coefficient).split('.');
    const digits = bits.join(''), pos = bits[0].length + Number(exponent);
    return (negative ? '-' : '') + (pos <= 0 ? '0.' + '0'.repeat(-pos) + digits :
      pos >= digits.length ? digits + '0'.repeat(pos-digits.length) : digits.slice(0,pos) + '.' + digits.slice(pos));
  }
  function string(value) {
    if (arrayIsArray(value)) return value.length ? stringValue(value[0]) : '';
    return typeof value === 'number' ? scalarNumber(value) : String(value);
  }
  function boolean(value) { return arrayIsArray(value) ? value.length !== 0 : !!value; }
  function compare(op,a,b) {
    switch (op) {
      case '=': return a === b;
      case '!=': return a !== b;
      case '<': return a < b;
      case '<=': return a <= b;
      case '>': return a > b;
      case '>=': return a >= b;
    }
  }
  function equality(op,a,b) {
    const x = arrayIsArray(a), y = arrayIsArray(b);
    if (x && y) {
      if (!a.length || !b.length) return false;
      if (op === '!=') {
        const head = stringValue(a[0]);
        return arraySome(a, node => stringValue(node) !== head) || arraySome(b, node => stringValue(node) !== head);
      }
      const left = new SafeSet(arrayMap(a, stringValue));
      return arraySome(b, node => left.has(stringValue(node)));
    }
    if (typeof a === 'boolean' || typeof b === 'boolean') return compare(op,boolean(a),boolean(b));
    if (x || y) {
      const scalar = x ? b : a, convert = typeof scalar === 'number' ? number : string;
      return arraySome(x ? a : b, node => compare(op,convert(stringValue(node)),scalar));
    }
    if (typeof a === 'number' || typeof b === 'number') return compare(op,number(a),number(b));
    return compare(op,string(a),string(b));
  }
  function relational(op,a,b) {
    const x = arrayIsArray(a), y = arrayIsArray(b);
    if (x && y) {
      let minA = Infinity, maxA = -Infinity, minB = Infinity, maxB = -Infinity, foundA = false, foundB = false;
      for (const node of a) {
        const v = number(stringValue(node));
        if (!Number.isNaN(v)) { minA = Math.min(minA,v); maxA = Math.max(maxA,v); foundA = true; }
      }
      for (const node of b) {
        const v = number(stringValue(node));
        if (!Number.isNaN(v)) { minB = Math.min(minB,v); maxB = Math.max(maxB,v); foundB = true; }
      }
      return foundA && foundB && (op[0] === '<' ? compare(op,minA,maxB) : compare(op,maxA,minB));
    }
    if (x) { const bnum = number(b); return arraySome(a, node => compare(op,number(stringValue(node)),bnum)); }
    if (y) { const anum = number(a); return arraySome(b, node => compare(op,anum,number(stringValue(node)))); }
    return compare(op,number(a),number(b));
  }
  function evaluateNode(ast,ctx,depth = 0) {
    if (depth > MAX_DEPTH) syntax('XPath expression is too deeply nested');
    const run = child => evaluateNode(child,ctx,depth+1);
    switch (ast.kind) {
      case 'literal': return ast.value;
      case 'path': return evaluatePath(ast,ctx,depth);
      case 'filter': return filter(nodeSet(run(ast.base)),ast.predicates,ctx,depth);
      case 'call': return ast.fn(arrayMap(ast.args, run),ctx);
      case 'negate': return -number(run(ast.child));
      case 'union': {
        const result = nodeSet(run(ast.left)).slice();
        for (const node of nodeSet(run(ast.right))) arrayPush(result, node);
        return ordered(result);
      }
      case 'binary': {
        const a = run(ast.left), op = ast.op;
        if (op === 'or') return boolean(a) || boolean(run(ast.right));
        if (op === 'and') return boolean(a) && boolean(run(ast.right));
        const b = run(ast.right);
        if (op === '=' || op === '!=') return equality(op,a,b);
        if (op[0] === '<' || op[0] === '>') return relational(op,a,b);
        const x = number(a), y = number(b);
        switch (op) {
          case '+': return x + y;
          case '-': return x - y;
          case '*': return x * y;
          case 'div': return x / y;
          case 'mod': return x % y;
        }
      }
    }
  }
  const optionalNode = (args,ctx) => args.length ? nodeSet(args[0])[0] : ctx.node;
  const optionalValue = (args,ctx) => args.length ? args[0] : [ctx.node];
  const builtin = (min,max,implementation) => ({min,max,implementation});
  const builtins = new SafeMap([
    ['last',builtin(0,0,(_,ctx) => ctx.size)], ['position',builtin(0,0,(_,ctx) => ctx.position)],
    ['count',builtin(1,1,([x]) => nodeSet(x).length)],
    ['id',builtin(1,1,([x],ctx) => {
      const root = xpathRoot(ctx.node), out = [], ids = new SafeSet();
      if (!numeric(root)) return out;
      for (const text of arrayIsArray(x) ? arrayMap(x, stringValue) : [string(x)]) {
        for (const key of strip(text).split(spaces)) if (key && !ids.has(key)) {
          ids.add(key);
          const found = n.byId(root,key);
          if (found) arrayPush(out, found);
        }
      }
      return ordered(out);
    })],
    ['local-name',builtin(0,1,(args,ctx) => { const node = optionalNode(args,ctx); return node === undefined ? '' : localName(node); })],
    ['namespace-uri',builtin(0,1,(args,ctx) => { const node = optionalNode(args,ctx); return node === undefined ? '' : namespaceURI(node); })],
    ['name',builtin(0,1,(args,ctx) => { const node = optionalNode(args,ctx); return node === undefined ? '' : qualifiedName(node); })],
    ['string',builtin(0,1,(args,ctx) => string(optionalValue(args,ctx)))],
    ['concat',builtin(2,Infinity,args => arrayMap(args, string).join(''))],
    ['starts-with',builtin(2,2,([a,b]) => string(a).startsWith(string(b)))],
    ['contains',builtin(2,2,([a,b]) => string(a).includes(string(b)))],
    ['substring-before',builtin(2,2,([a,b]) => { a = string(a); const i = a.indexOf(string(b)); return i < 0 ? '' : a.slice(0,i); })],
    ['substring-after',builtin(2,2,([a,b]) => { a = string(a); b = string(b); const i = a.indexOf(b); return i < 0 ? '' : a.slice(i+b.length); })],
    ['substring',builtin(2,3,args => {
      const text = arrayFrom(string(args[0])), start = Math.round(number(args[1]));
      const end = args.length === 2 ? Infinity : start + Math.round(number(args[2]));
      return start < end ? text.slice(Math.max(0,start-1),Math.max(0,end-1)).join('') : '';
    })],
    ['string-length',builtin(0,1,(args,ctx) => { let length = 0; for (const _ of string(optionalValue(args,ctx))) length++; return length; })],
    ['normalize-space',builtin(0,1,(args,ctx) => strip(string(optionalValue(args,ctx))).replace(spaces,' '))],
    ['translate',builtin(3,3,([x,from,to]) => {
      const table = new SafeMap(), replace = arrayFrom(string(to));
      let i = 0, out = '';
      for (const c of string(from)) { if (!table.has(c)) table.set(c,replace[i] || ''); i++; }
      for (const c of string(x)) out += table.get(c) ?? c;
      return out;
    })],
    ['boolean',builtin(1,1,([x]) => boolean(x))], ['not',builtin(1,1,([x]) => !boolean(x))],
    ['true',builtin(0,0,() => true)], ['false',builtin(0,0,() => false)],
    ['lang',builtin(1,1,([x],ctx) => {
      const wanted = string(x).toLowerCase();
      let id = numeric(ctx.node) ? ctx.node : ctx.node.owner;
      for (; id; id = n.par(id)) if (n.type(id) === 1) {
        const lang = n.attrNs(id,XML,'lang');
        if (lang != null) { const s = lang.toLowerCase(); return s === wanted || s.startsWith(wanted+'-'); }
      }
      return false;
    })],
    ['number',builtin(0,1,(args,ctx) => number(optionalValue(args,ctx)))],
    ['sum',builtin(1,1,([x]) => arrayReduce(nodeSet(x), (sum,node) => sum + number(stringValue(node)), 0))],
    ['floor',builtin(1,1,([x]) => Math.floor(number(x)))], ['ceiling',builtin(1,1,([x]) => Math.ceil(number(x)))],
    ['round',builtin(1,1,([x]) => Math.round(number(x)))]
  ]);

  const namespaceData = new SafeWeakMap();
  class XPathNamespace extends g.Node {
    constructor(key, info) {
      if (key !== hidden) throw new TypeError('Illegal constructor');
      const node = objectCreate(new.target.prototype);
      namespaceData.set(node,info);
      return node;
    }
    get ownerElement() { return S.wrap(namespaceData.get(this).owner); }
    get ownerDocument() { return this.ownerElement.ownerDocument; }
    get nodeType() { return 13; }
    get localName() { return namespaceData.get(this).local; }
    get nodeName() { return this.localName; }
    get namespaceURI() { return namespaceData.get(this).value; }
    get prefix() { return null; }
    get nodeValue() { return this.namespaceURI; }
    get textContent() { return this.nodeValue; }
    get parentNode() { return null; }
    get parentElement() { return null; }
    get firstChild() { return null; }
    get lastChild() { return null; }
    get nextSibling() { return null; }
    get previousSibling() { return null; }
    get isConnected() { return false; }
    hasChildNodes() { return false; }
    contains(node) { return this === node; }
  }
  for (const target of [XPathNamespace,XPathNamespace.prototype]) objectDefineProperty(target,'XPATH_NAMESPACE_NODE',{value:13});
  function wrapXPath(node) {
    if (numeric(node)) return S.wrap(node);
    if (node.kind === 13) return new XPathNamespace(hidden,node);
    return node.ref || S.wrap(node.owner).getAttributeNodeNS(node.uri,node.local);
  }
  const iteratorRoots = new SafeMap();
  const rootRegistry = new NativeFinalizationRegistry(({root,ref}) => {
    if (iteratorRoots.get(root) === ref) iteratorRoots.delete(root);
  });
  function rootRevision(root) {
    const current = iteratorRoots.get(root);
    let state = current && weakDeref(current);
    if (!state) {
      state = {revision:0};
      if (numeric(root)) {
        const ref = new NativeWeakRef(state);
        iteratorRoots.set(root,ref);
        registryRegister(rootRegistry,state,{__proto__:null,root,ref});
      }
    }
    return state;
  }
  function changed(id) {
    if (!iteratorRoots.size) return;
    const ref = iteratorRoots.get(n.root(id)), state = ref && weakDeref(ref);
    if (state) state.revision++;
  }
  const results = new SafeWeakMap(), expressions = new SafeWeakMap();
  function checkResult(result,...types) {
    const d = results.get(result);
    if (!d || !types.includes(d.type)) throw new TypeError('This property is not available for this XPath result type');
    return d;
  }
  class XPathResult {
    constructor(key) { if (key !== hidden) throw new TypeError('Illegal constructor'); }
    get resultType() { return results.get(this).type; }
    get numberValue() { return checkResult(this,1).value; }
    get stringValue() { return checkResult(this,2).value; }
    get booleanValue() { return checkResult(this,3).value; }
    get singleNodeValue() { return checkResult(this,8,9).value[0] || null; }
    get invalidIteratorState() {
      const d = results.get(this);
      return (d.type === 4 || d.type === 5) && (d.revision !== d.rootState.revision || !sameNode(d.root,xpathRoot(contextNode(d.context))));
    }
    get snapshotLength() { return checkResult(this,6,7).value.length; }
    iterateNext() {
      const d = checkResult(this,4,5);
      if (this.invalidIteratorState) fail('InvalidStateError', 'The document changed after XPath evaluation');
      return d.index < d.value.length ? d.value[d.index++] : null;
    }
    snapshotItem(index) { return checkResult(this,6,7).value[Number(index) >>> 0] || null; }
  }
  for (const [value,key] of ['ANY_TYPE','NUMBER_TYPE','STRING_TYPE','BOOLEAN_TYPE','UNORDERED_NODE_ITERATOR_TYPE',
    'ORDERED_NODE_ITERATOR_TYPE','UNORDERED_NODE_SNAPSHOT_TYPE','ORDERED_NODE_SNAPSHOT_TYPE','ANY_UNORDERED_NODE_TYPE',
    'FIRST_ORDERED_NODE_TYPE'].entries()) {
    for (const target of [XPathResult,XPathResult.prototype]) objectDefineProperty(target,key,{value,enumerable:true});
  }
  function makeResult(value,type,context,reuse) {
    type = Number(type) >>> 0;
    if (type > 9) throw new TypeError('Unknown XPath result type');
    if (!type) type = arrayIsArray(value) ? 4 : typeof value === 'number' ? 1 : typeof value === 'string' ? 2 : 3;
    if (type === 1) value = number(value);
    else if (type === 2) value = string(value);
    else if (type === 3) value = boolean(value);
    else {
      const nodes = nodeSet(value);
      value = type >= 8 ? nodes.length ? [wrapXPath(nodes[0])] : [] : arrayMap(nodes, wrapXPath);
    }
    const result = results.has(reuse) ? reuse : new XPathResult(hidden);
    const d = {type,value,index:0};
    if (type === 4 || type === 5) {
      d.root = xpathRoot(context); d.context = wrapXPath(context);
      d.rootState = rootRevision(d.root);
      d.revision = d.rootState.revision;
    }
    results.set(result,d);
    return result;
  }
  class XPathExpression {
    constructor(key, ast) {
      if (key !== hidden) throw new TypeError('Illegal constructor');
      expressions.set(this,ast);
    }
    evaluate(context, resultType = 0, result = null) {
      const node = contextNode(context), doc = context.nodeType === 9 ? context : context.ownerDocument;
      const value = evaluateNode(expressions.get(this),{node,position:1,size:1,html:doc?.contentType === 'text/html'});
      return makeResult(value,resultType,node,result);
    }
  }
  function createExpression(expression,resolver = null) {
    if (resolver != null && typeof resolver !== 'function' && typeof resolver.lookupNamespaceURI !== 'function') throw new TypeError('Expected a namespace resolver');
    return new XPathExpression(hidden,parse(String(expression),resolver));
  }
  function createNSResolver(node) { contextNode(node); return node; }
  function evaluate(expression,node,resolver = null,resultType = 0,result = null) {
    return createExpression(expression,resolver).evaluate(node,resultType,result);
  }
  class XPathEvaluator {
    createExpression(expression,resolver) { return createExpression(expression,resolver); }
    createNSResolver(node) { return createNSResolver(node); }
    evaluate(expression,node,resolver,type,result) { return evaluate(expression,node,resolver,type,result); }
  }
  S.xpath = {createExpression,createNSResolver,evaluate,changed};
  for (const C of [XPathEvaluator,XPathExpression,XPathResult,XPathNamespace]) {
    objectDefineProperty(C.prototype,Symbol.toStringTag,{value:C.name,configurable:true});
    objectDefineProperty(g,C.name,{value:C,configurable:true,writable:true});
  }
})
