// Input actions (rl.hooks.action) and remote objects (rl.hooks.remote) for the front ends.
// Everything the remote part touches is captured here, before any page script can replace it.
'use strict';
const op = rl.op, hooks = rl.hooks, I = rl.i || (rl.i = {}), G = globalThis;

// ---------- primordials ----------
const { apply, ownKeys, getOwnPropertyDescriptor: gopd, getPrototypeOf } = Reflect, setPrototypeOf = Object.setPrototypeOf;
const uncurry = f => { const bind = Function.prototype.bind, call = Function.prototype.call; return apply(bind, call, [f]); };
const getter = (o, k) => { const d = o && gopd(o, k); return d && d.get ? uncurry(d.get) : null; };
const ErrorCtor = Error, TypeErrorCtor = TypeError, SyntaxErrorCtor = SyntaxError, PromiseCtor = Promise, NumberCtor = Number, StringCtor = String, BigIntCtor = BigInt, SymbolCtor = Symbol;
const isArray = Array.isArray, is = Object.is, jsonParse = JSON.parse, jsonString = JSON.stringify, runEval = G.eval;
const fnToString = uncurry(Function.prototype.toString), objToString = uncurry(Object.prototype.toString), symToString = uncurry(Symbol.prototype.toString), numValue = uncurry(Number.prototype.valueOf), strValue = uncurry(String.prototype.valueOf), boolValue = uncurry(Boolean.prototype.valueOf), symValue = uncurry(Symbol.prototype.valueOf), bigValue = uncurry(BigInt.prototype.valueOf), bigToString = uncurry(BigInt.prototype.toString);
const strSlice = uncurry(String.prototype.slice), strIndexOf = uncurry(String.prototype.indexOf), strSplit = uncurry(String.prototype.split), strLower = uncurry(String.prototype.toLowerCase), reToString = uncurry(RegExp.prototype.toString);
const reSource = getter(RegExp.prototype, 'source'), mapSize = getter(Map.prototype, 'size'), setSize = getter(Set.prototype, 'size'), taTag = getter(getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag), taLength = getter(getPrototypeOf(Uint8Array.prototype), 'length'), abLength = getter(ArrayBuffer.prototype, 'byteLength'), dvLength = getter(DataView.prototype, 'byteLength');
const dateTime = uncurry(Date.prototype.getTime), dateString = uncurry(Date.prototype.toString), wmHas = uncurry(WeakMap.prototype.has), wsHas = uncurry(WeakSet.prototype.has), mapForEach = uncurry(Map.prototype.forEach), setForEach = uncurry(Set.prototype.forEach), isError = Error.isError;
const mapGet = uncurry(Map.prototype.get), mapSet = uncurry(Map.prototype.set), mapDelete = uncurry(Map.prototype.delete);
const bare = o => setPrototypeOf(o, null);
const push = (a, v) => { a[a.length] = v; }; // only used on arrays from list(), which have no prototype
const list = () => setPrototypeOf([], null);
const own = (o, k) => { const d = gopd(o, k); return d ? d.value : undefined; };
const isObj = v => v !== null && (typeof v === 'object' || typeof v === 'function') || typeof v === 'undefined' && v !== undefined;
const attempt = (f, v) => { if (!f) return undefined; try { return f(v); } catch { return undefined; } };
const cdpError = m => new ErrorCtor(m);

// JSON writer that never looks at a page's toJSON. Input: null-prototype objects, arrays, primitives.
const json = v => {
  if (v === null || v === undefined) return 'null';
  if (typeof v === 'string') { if (v.length > 2e8) throw cdpError(`the text is too long: ${v.length} characters, at most 200000000 are possible`); return jsonString(v); } // `MAX` in text.rs
  if (typeof v === 'number') return v - v === 0 ? is(v, -0) ? '0' : '' + v : 'null';
  if (typeof v === 'boolean') return v ? 'true' : 'false';
  let s = '';
  if (isArray(v)) { for (let i = 0; i < v.length; i++) s += (i ? ',' : '') + json(v[i]); return '[' + s + ']'; }
  const ks = ownKeys(v);
  for (let i = 0; i < ks.length; i++) { const x = v[ks[i]]; if (x !== undefined && typeof ks[i] === 'string') s += (s ? ',' : '') + jsonString(ks[i]) + ':' + json(x); }
  return '{' + s + '}';
};

// ---------- object registry ----------
let world = 0, nextId = 1, nextException = 1;
let objects = new Map(); // number -> {value, group}, null prototype records
const register = (value, group) => { const n = nextId++; mapSet(objects, n, bare({ value, group: group || '' })); return world + '.' + n; };
const recordOf = id => {
  const m = apply(reExec0, idPattern, [StringCtor(id)]);
  if (!m) throw cdpError('Invalid remote object id');
  if (+m[1] !== world) throw cdpError('Cannot find context with specified id');
  const r = mapGet(objects, +m[2]);
  if (!r) throw cdpError('Could not find object with given id');
  return r;
};
const reExec0 = RegExp.prototype.exec, idPattern = /^(\d+)\.(\d+)$/;

// ---------- type detection by internal slots, so pages cannot fake or break it ----------
const nodeId = v => { if (!isObj(v) || !I.idOf || op.proxyInfo(v)) return -1; try { const n = I.idOf(v); return typeof n === 'number' && n >= 0 && I.isMine(v) ? n : -1; } catch { return -1; } };
// A node of another frame with the same origin: [number for clients, description], or null.
const foreign = v => { if (!isObj(v) || !I.idOf || op.proxyInfo(v)) return null; try { return I.idOf(v) >= 0 ? op.nodeOwner(v) : null; } catch { return null; } };
hooks.nodeInfo = v => { const n = nodeId(v); return n < 0 ? null : [n, nodeText(n)]; };
const dataProp = (o, k) => { for (let p = o, i = 0; p && i < 50; i++) { if (op.proxyInfo(p)) return undefined; const d = gopd(p, k); if (d) return d.value; p = getPrototypeOf(p); } return undefined; };
const className = o => {
  const c = dataProp(o, 'constructor');
  if (typeof c === 'function' && !op.proxyInfo(c)) { const n = own(c, 'name'); if (typeof n === 'string' && n) return n; }
  return 'Object';
};
const NODE_CLASS = ['', '', '', 'Text', '', '', '', 'ProcessingInstruction', 'Comment', 'HTMLDocument', 'DocumentType', 'DocumentFragment'];
const dotted = c => { let s = '', gap = true; for (let i = 0; i < c.length; i++) { const x = c[i]; if (x === ' ' || x === '\n' || x === '\t' || x === '\r' || x === '\f') gap = true; else { if (gap) s += '.'; gap = false; s += x; } } return s; };
const nodeText = n => {
  const t = op.nodeType(n);
  if (t === 1) { let s = strLower(op.name(n)); const i = op.getAttr(n, 'id'), c = op.getAttr(n, 'class'); if (i) s += '#' + i; if (c) s += dotted(c); return s; }
  if (t === 10) return '<!DOCTYPE ' + op.name(n) + '>';
  return t === 3 ? '#text' : t === 8 ? '#comment' : t === 9 ? '#document' : t === 11 ? '#document-fragment' : className(I.wrap(n));
};
const errorText = v => { const s = dataProp(v, 'stack'); let st = typeof s === 'string' ? s : undefined; if (st === undefined) try { const x = v.stack; if (typeof x === 'string') st = x; } catch {} if (st) return st; const n = dataProp(v, 'name'), m = dataProp(v, 'message'); return (typeof n === 'string' ? n : 'Error') + (typeof m === 'string' && m ? ': ' + m : ''); };
// [subtype, className, description]
const classify = v => {
  if (typeof v === 'function') return [op.proxyInfo(v) ? 'proxy' : undefined, 'Function', attempt(fnToString, v) ?? 'function'];
  if (op.proxyInfo(v)) return ['proxy', 'Object', 'Proxy(' + (isArrayTarget(v) ? 'Array' : 'Object') + ')'];
  const n = nodeId(v);
  if (n >= 0) return ['node', op.nodeType(n) === 1 ? className(v) : className(v) || NODE_CLASS[op.nodeType(n)], nodeText(n)];
  const c = className(v); let x;
  if ((x = foreign(v))) return ['node', c, x[1]];
  if (isArray(v)) return ['array', c, c + '(' + v.length + ')'];
  if ((x = attempt(taTag, v)) !== undefined) return ['typedarray', x, x + '(' + taLength(v) + ')'];
  if (op.promiseInfo(v)) return ['promise', 'Promise', 'Promise'];
  if (isError ? isError(v) : v instanceof ErrorCtor) return ['error', c, errorText(v)];
  if ((x = attempt(dateTime, v)) !== undefined) return ['date', 'Date', I.dateString?.(v) ?? dateString(v)];
  if ((x = attempt(mapSize, v)) !== undefined) return ['map', c, c + '(' + x + ')'];
  if ((x = attempt(setSize, v)) !== undefined) return ['set', c, c + '(' + x + ')'];
  if (getPrototypeOf(v) !== null && c === 'RegExp' && (x = attempt(reSource, v)) !== undefined) return ['regexp', 'RegExp', attempt(reToString, v) ?? '/' + x + '/'];
  if ((x = attempt(abLength, v)) !== undefined) return ['arraybuffer', 'ArrayBuffer', 'ArrayBuffer(' + x + ')'];
  if ((x = attempt(dvLength, v)) !== undefined) return ['dataview', 'DataView', 'DataView(' + x + ')'];
  if (c === 'WeakMap' && attempt(o => wmHas(o, bare({})), v) !== undefined) return ['weakmap', c, c];
  if (c === 'WeakSet' && attempt(o => wsHas(o, bare({})), v) !== undefined) return ['weakset', c, c];
  const t = attempt(objToString, v);
  if (t === '[object Generator]') return ['generator', c, c];
  if (typeof t === 'string' && strSlice(t, -10) === ' Iterator]') return ['iterator', c, c];
  if (dataProp(v, 'stack') !== undefined && dataProp(v, 'message') !== undefined) return ['error', c, errorText(v)]; // DOMException and similar
  return [undefined, c, c];
};
const isArrayTarget = v => { try { return isArray(v); } catch { return false; } };

// Plain JSON copy of a value (CDP returnByValue): own enumerable properties, no toJSON, undefined is skipped.
const copyValue = (v, depth = 0) => {
  if (v === undefined || v === null) return null;
  const t = typeof v;
  if (t === 'string' || t === 'boolean' || t === 'number') return v;
  if (t === 'symbol' || t === 'bigint') throw cdpError("Object couldn't be returned by value");
  if (depth > 900) throw cdpError('Object reference chain is too long');
  if (isArrayTarget(v)) { const a = []; setPrototypeOf(a, null); const n = v.length; for (let i = 0; i < n; i++) a[i] = copyValue(v[i], depth + 1); return a; }
  const o = bare({}), ks = ownKeys(v);
  for (let i = 0; i < ks.length; i++) {
    const k = ks[i]; if (typeof k !== 'string') continue;
    const d = gopd(v, k); if (!d || !d.enumerable) continue;
    const x = v[k]; if (x !== undefined) o[k] = copyValue(x, depth + 1);
  }
  return o;
};

const primitive = v => {
  if (v === undefined) return bare({ type: 'undefined' });
  if (v === null) return bare({ type: 'object', subtype: 'null', value: null });
  switch (typeof v) {
    case 'string': return bare({ type: 'string', value: v });
    case 'boolean': return bare({ type: 'boolean', value: v });
    case 'bigint': return bare({ type: 'bigint', unserializableValue: bigToString(v) + 'n', description: bigToString(v) + 'n' });
    case 'number': return v - v !== 0 || is(v, -0) ? bare({ type: 'number', unserializableValue: is(v, -0) ? '-0' : '' + v, description: is(v, -0) ? '-0' : '' + v }) : bare({ type: 'number', value: v, description: '' + v });
  }
  return null;
};
const shorten = s => s.length > 100 ? strSlice(s, 0, 50) + '\u2026' + strSlice(s, -49) : s;
const previewValue = v => { // [type, subtype, text]
  const p = primitive(v);
  if (p) return [p.type, p.subtype, v === null ? 'null' : v === undefined ? 'undefined' : typeof v === 'string' ? shorten(v) : p.description ?? '' + v];
  if (typeof v === 'symbol') return ['symbol', undefined, shorten(symToString(v))];
  if (typeof v === 'function') return ['function', undefined, ''];
  const c = classify(v); return ['object', c[0], shorten(c[0] === 'error' ? strSplit(c[2], '\n')[0] : c[2])];
};
const objectPreview = (v, c) => {
  const limit = c[0] === 'array' || c[0] === 'typedarray' ? 100 : 5, props = list(); let overflow = false;
  const out = bare({ type: typeof v === 'function' ? 'function' : 'object', subtype: c[0], description: c[2], overflow: false, properties: props });
  if (c[0] === 'proxy') return out;
  const ks = ownKeys(v);
  for (let i = 0; i < ks.length; i++) {
    const k = ks[i]; if (typeof k !== 'string') continue;
    const d = gopd(v, k); if (!d || !d.enumerable) continue;
    if (props.length >= limit) { overflow = true; break; }
    if (d.get || d.set) { push(props, bare({ name: k, type: 'accessor' })); continue; }
    const p = previewValue(d.value); push(props, bare({ name: k, type: p[0], subtype: p[1], value: p[2] }));
  }
  if (c[0] === 'map' || c[0] === 'set') {
    const entries = list(), one = x => { const p = previewValue(x), r = bare({ type: p[0], subtype: p[1], description: p[2], overflow: false, properties: list() }); return r; };
    (c[0] === 'map' ? mapForEach : setForEach)(v, (x, k) => { if (entries.length >= 5) { overflow = true; return; } push(entries, c[0] === 'map' ? bare({ key: one(k), value: one(x) }) : bare({ value: one(x) })); });
    out.entries = entries;
  }
  out.overflow = overflow; return out;
};
const remoteObject = (v, o) => {
  const p = primitive(v);
  if (p) return p;
  if (typeof v === 'symbol') { if (o.byValue) throw cdpError("Object couldn't be returned by value"); return bare({ type: 'symbol', description: symToString(v), objectId: register(v, o.group) }); }
  const type = typeof v === 'function' ? 'function' : 'object';
  if (o.byValue) return bare({ type, value: copyValue(v) });
  const c = classify(v), r = bare({ type, subtype: c[0], className: c[1], description: c[2], objectId: register(v, o.group) });
  if (o.preview) try { r.preview = objectPreview(v, c); } catch {}
  return r;
};

// ---------- exceptions ----------
const framePattern = /^\s+at (?:(.*?) \()?(.*?):(\d+):(\d+)\)?$/;
// "at f (eval at run (rlight:30-automation.js:1:2), <anonymous>:1:21)" -> "at f (<anonymous>:1:21)"; '' for our own frames
const cleanLine = l => {
  const i = strIndexOf(l, 'eval at ');
  if (i >= 0 && strIndexOf(l, 'rlight:') >= 0) { const a = strSplit(l, '), '); if (a.length > 1) { const pre = strSlice(l, 0, i), end = a[a.length - 1]; l = pre + end; } }
  return strIndexOf(l, 'rlight:') >= 0 ? '' : l;
};
const cleanStack = s => { const ls = strSplit(s, '\n'); let t = ls[0]; for (let i = 1; i < ls.length; i++) { const l = cleanLine(ls[i]); if (l || !ls[i]) t += '\n' + l; } return t; };
const parseStack = s => {
  const frames = list(), lines = strSplit(s, '\n');
  for (let i = 0; i < lines.length; i++) {
    const m = apply(reExec0, framePattern, [lines[i]]);
    if (!m) continue;
    const url = m[2]; if (strIndexOf(url, 'rlight:') >= 0) continue; // our own frames
    push(frames, bare({ functionName: m[1] && m[1] !== 'eval' ? m[1] : '', scriptId: '0', url: strIndexOf(url, 'eval at ') >= 0 || url === '<anonymous>' ? '' : url, lineNumber: m[3] - 1, columnNumber: m[4] - 1 }));
  }
  return frames;
};
const exceptionReply = (e, o) => {
  if (typeof e === 'string' && e.length > 2e8) e = op.textStart(e);
  const ro = remoteObject(e, bare({ group: o.group }));
  let frames = list(), isErr = ro.subtype === 'error';
  if (isErr) { ro.description = cleanStack(ro.description); frames = parseStack(ro.description); }
  const top = frames[0];
  return bare({ result: ro, exceptionDetails: bare({ exceptionId: nextException++, text: o.inPromise ? 'Uncaught (in promise)' : 'Uncaught', lineNumber: top ? top.lineNumber : 0, columnNumber: top ? top.columnNumber : 0, scriptId: '0', url: top ? top.url : undefined, stackTrace: bare({ callFrames: frames }), exception: ro }) });
};
const okReply = (v, o) => bare({ result: remoteObject(v, o) });
const settle = async (v, o) => { try { v = await v; } catch (e) { return json(exceptionReply(e, bare({ group: o.group, inPromise: true }))); } return json(okReply(v, o)); };
const isThenable = v => { if (!isObj(v)) return false; if (op.promiseInfo(v)) return true; try { return typeof v.then === 'function'; } catch { return false; } };
const reply = (run, o) => {
  let v; try { v = run(); } catch (e) { return json(exceptionReply(e, o)); }
  return o.await && isThenable(v) ? settle(v, o) : json(okReply(v, o));
};

// ---------- commands ----------
const evaluate = (src, o) => {
  const run = () => {
    try { return runEval(src); } catch (e) {
      // Top-level await: only valid inside an async function.
      if (!(e instanceof SyntaxErrorCtor) || strIndexOf(src, 'await') < 0) throw e;
      let f; try { f = runEval('(async () => (' + src + '\n))'); } catch { try { f = runEval('(async () => {' + src + '\n})'); } catch { throw e; } }
      return f();
    }
  };
  return reply(run, o);
};
const argValue = a => {
  if (a === null || typeof a !== 'object') return a;
  const id = own(a, 'objectId'); if (id !== undefined && id !== null) return recordOf(id).value;
  const u = own(a, 'unserializableValue');
  if (u !== undefined && u !== null) switch (u) { case 'NaN': return NaN; case 'Infinity': return Infinity; case '-Infinity': return -Infinity; case '-0': return -0; default: if (strSlice(u, -1) === 'n') return BigIntCtor(strSlice(u, 0, -1)); throw cdpError('Unserializable value is not supported: ' + u); }
  return own(a, 'value');
};
const callFunctionOn = (src, self, args, o) => {
  const that = self === undefined || self === null ? undefined : recordOf(self).value, vs = list();
  if (args) for (let i = 0; i < args.length; i++) push(vs, argValue(args[i]));
  let f; try { f = runEval('(' + src + '\n)'); } catch (e) { return json(exceptionReply(e, o)); }
  if (typeof f !== 'function') throw cdpError('Given expression does not evaluate to a function');
  return reply(() => apply(f, that, vs), o);
};
const getProperties = (id, o) => {
  const rec = recordOf(id), obj = rec.value, opts = bare({ group: rec.group, preview: o.preview }), result = list(), internal = list(), seen = bare({}), seenSym = new Map();
  if (!isObj(obj)) return json(bare({ result }));
  const ro = v => remoteObject(v, opts);
  for (let p = obj, first = true; p; p = getPrototypeOf(p), first = false) {
    const ks = ownKeys(p);
    for (let i = 0; i < ks.length; i++) {
      const k = ks[i], sym = typeof k === 'symbol';
      if (sym ? mapGet(seenSym, k) : seen[k]) continue;
      if (sym) mapSet(seenSym, k, true); else seen[k] = true;
      const d = gopd(p, k); if (!d) continue;
      const acc = !!(d.get || d.set); if (o.accessorsOnly && !acc) continue;
      const r = bare({ name: sym ? symToString(k) : k, configurable: !!d.configurable, enumerable: !!d.enumerable, isOwn: first });
      if (acc) { r.get = ro(d.get); r.set = ro(d.set); } else { r.value = ro(d.value); r.writable = !!d.writable; }
      if (sym) r.symbol = ro(k);
      push(result, r);
    }
    if (o.own) break;
  }
  const add = (name, v) => push(internal, bare({ name, value: ro(v) }));
  if (!o.accessorsOnly) {
    const px = op.proxyInfo(obj), pr = px ? null : op.promiseInfo(obj);
    if (px) { add('[[Handler]]', px[1]); add('[[Target]]', px[0]); add('[[IsRevoked]]', px[1] === null); }
    else {
      const proto = getPrototypeOf(obj); add('[[Prototype]]', proto);
      if (pr) { add('[[PromiseState]]', pr[0]); add('[[PromiseResult]]', pr[1]); }
      else if (attempt(mapSize, obj) !== undefined) { const e = []; let n = 0; mapForEach(obj, (v, k) => { Object_define(e, n++, { __proto__: null, value: { key: k, value: v }, enumerable: true, configurable: true, writable: true }); }); add('[[Entries]]', e); }
      else if (attempt(setSize, obj) !== undefined) { const e = []; let n = 0; setForEach(obj, v => { Object_define(e, n++, { __proto__: null, value: { value: v }, enumerable: true, configurable: true, writable: true }); }); add('[[Entries]]', e); }
      else { const fs = [numValue, strValue, boolValue, symValue, bigValue]; for (let i = 0; i < 5; i++) { const x = attempt(fs[i], obj); if (x !== undefined) { add('[[PrimitiveValue]]', x); break; } } }
    }
  }
  return json(bare({ result, internalProperties: internal }));
};
const Object_define = Reflect.defineProperty;
const releaseGroup = g => { const dead = list(); mapForEach(objects, (r, n) => { if (r.group === g) push(dead, n); }); for (let i = 0; i < dead.length; i++) mapDelete(objects, dead[i]); };

// Accepts {"Evaluate":{..}} (serde enum) and {"cmd"|"op"|"method":"evaluate", ..fields or "params"}.
hooks.remote = text => {
  const msg = jsonParse(text); let name, c = msg; const tags = ['cmd', 'op', 'method', 'type', 'kind', 'name'];
  for (let i = 0; i < 6 && name === undefined; i++) { const t = own(msg, tags[i]); if (typeof t === 'string') name = t; }
  if (name === undefined) { name = ownKeys(msg)[0]; c = name === undefined ? msg : own(msg, name); }
  else if (typeof own(msg, 'params') === 'object') c = own(msg, 'params');
  if (c === null || typeof c !== 'object') c = {};
  const arg = (a, b, d) => { let v = own(c, a); if (v === undefined || v === null) v = b && own(c, b); if (v === undefined || v === null) v = d && own(c, d); return v ?? undefined; };
  const w = arg('world'); if (typeof w === 'number') world = w;
  const o = bare({ byValue: !!arg('return_by_value', 'returnByValue'), await: !!arg('await_promise', 'awaitPromise'), group: arg('object_group', 'objectGroup', 'group'), preview: !!arg('generate_preview', 'generatePreview', 'preview') });
  { let s = StringCtor(name), t = ''; if (strSlice(s, 0, 8) === 'Runtime.') s = strSlice(s, 8); for (let i = 0; i < s.length; i++) if (s[i] !== '_') t += s[i]; name = strLower(t); }
  switch (name) {
    case 'evaluate': return evaluate(StringCtor(arg('expression')), o);
    case 'callfunctionon': return callFunctionOn(StringCtor(arg('function', 'functionDeclaration')), arg('this', 'objectId', 'object_id'), arg('args', 'arguments'), o);
    case 'getproperties': return getProperties(arg('object_id', 'objectId'), bare({ own: !!arg('own_only', 'ownProperties', 'ownOnly'), preview: o.preview, accessorsOnly: !!arg('accessor_properties_only', 'accessorPropertiesOnly') }));
    case 'releaseobject': { const id = arg('object_id', 'objectId'); recordOf(id); mapDelete(objects, +strSplit(StringCtor(id), '.')[1]); return '{}'; }
    case 'releaseobjectgroup': case 'releasegroup': releaseGroup(StringCtor(o.group)); return '{}';
    case 'resolvenode': { const n = arg('node', 'nodeId', 'node_id'), v = typeof n !== 'number' || n < 0 ? null : n > 0xffffff ? op.frameNode(n) : I.wrap(n); if (!v) throw cdpError('No node with given id found'); const r = remoteObject(v, o); return json(bare({ object: r, result: r })); }
    case 'nodeforobject': { const v = recordOf(arg('object_id', 'objectId')).value; let n = nodeId(v); if (n >= 0) n += (world >>> 16) * 0x1000000; else n = foreign(v)?.[0] ?? -1; if (n < 0) throw cdpError("Object id doesn't reference a Node"); return json(bare({ node: n, nodeId: n })); }
  }
  throw cdpError('Unknown runtime command: ' + name);
};
// For console arguments and similar: JSON text of a RemoteObject.
I.remoteJSON = (v, preview) => json(remoteObject(v, bare({ group: 'console', preview: !!preview })));

const initBefore = hooks.init;
hooks.init = env => { world = env && env.world || 0; objects = new Map(); nextId = 1; mouse = newMouse(); return initBefore ? initBefore.call(hooks, env) : undefined; };

// ====================================================================================
// Input actions
// ====================================================================================
const dispatchEvent = G.EventTarget.prototype.dispatchEvent, addListener = G.EventTarget.prototype.addEventListener;
const Ev = G.Event, Ctors = {}; for (const n of ['MouseEvent', 'PointerEvent', 'WheelEvent', 'KeyboardEvent', 'InputEvent', 'FocusEvent']) Ctors[n] = G[n] || G.UIEvent || Ev;
// Taken when the classes are made, before a page can replace them
let inputValue = null, areaValue = null, checkedSet = (e, v) => { e.checked = v; };
const getValue = P => { const d = gopd(P, 'value'); return { get: uncurry(d.get), set: uncurry(d.set) }; };
I.onClass('HTMLInputElement', C => { inputValue = getValue(C.prototype); checkedSet = uncurry(gopd(C.prototype, 'checked').set); }); I.onClass('HTMLTextAreaElement', C => { areaValue = getValue(C.prototype); });
const newMouse = () => ({ x: 0, y: 0, over: null, down: null, place: null, buttons: 0, lastUp: null, cap: null, want: null, from: null, drag: null, held: null, slide: null });
let mouse = newMouse();
const wrap = id => id === null || id === undefined || id < 0 ? null : I.wrap(id);
const idOf = el => I.idOf(el), tag = el => op.local(idOf(el)), attr = (el, n) => op.getAttr(idOf(el), n);
const connected = el => op.isConnected(idOf(el));
const doc = () => G.document;
const inputType = el => { const t = tag(el); if (t !== 'input') return t; return String(el.type || 'text').toLowerCase(); };
const TEXT_TYPE = /^(textarea|text|search|url|tel|password|email|number|date|month|week|time|datetime-local|color|range)$/, SELECTABLE = /^(textarea|text|search|url|tel|password)$/, PICKER = /^(date|month|week|time|datetime-local|color|range)$/;
const isTextField = el => !!el && el.nodeType === 1 && (tag(el) === 'input' || tag(el) === 'textarea') && TEXT_TYPE.test(inputType(el));
const editHost = el => { let host = null; for (let e = el; e && e.nodeType === 1; e = wrap(op.parent(idOf(e)))) { const v = attr(e, 'contenteditable'); if (v === null) continue; if (/^false$/i.test(v)) break; host = e; } return host; };
const readOnly = el => attr(el, 'readonly') !== null;
const isDisabled = el => {
  const t = tag(el); if (!/^(button|input|select|textarea|option|optgroup|fieldset)$/.test(t)) return false;
  if (attr(el, 'disabled') !== null) return true;
  for (let c = el, p = wrap(op.parent(idOf(el))); p && p.nodeType === 1; c = p, p = wrap(op.parent(idOf(p)))) {
    if (tag(p) === 'optgroup' && t === 'option' && attr(p, 'disabled') !== null) return true;
    if (tag(p) === 'fieldset' && attr(p, 'disabled') !== null) { const lg = op.childIds(idOf(p)).find(k => op.nodeType(k) === 1 && op.local(k) === 'legend'); if (lg !== idOf(c)) return true; }
  }
  return false;
};
const describe = el => '<' + nodeText(idOf(el)) + '>';
const need = id => { const el = wrap(id); if (!el) throw new ErrorCtor('No such element'); if (!connected(el)) throw new ErrorCtor('Element ' + describe(el) + ' is not attached to the document'); if (el.nodeType !== 1) throw new ErrorCtor('Node is not an element'); return el; };
const needEnabled = el => { if (isDisabled(el)) throw new ErrorCtor('Element ' + describe(el) + ' is disabled'); return el; };

const send = (target, C, type, init) => {
  const e = new C(type, Object.assign({ bubbles: true, cancelable: true, composed: true, view: G }, init));
  if (I.setTrusted) I.setTrusted(e);
  return apply(dispatchEvent, target, [e]);
};
const MODS = m => ({ altKey: !!(m & 1), ctrlKey: !!(m & 2), metaKey: !!(m & 4), shiftKey: !!(m & 8) });

// ---- mouse ----
const scrollPos = () => I.scrollPos ? I.scrollPos() : [G.scrollX || 0, G.scrollY || 0];
const scrollTo = (x, y) => I.scrollTo ? I.scrollTo(x, y) : G.scrollTo(x, y);
const viewport = () => { const v = I.viewport && I.viewport(); return v ? [v.w, v.h] : [G.innerWidth || 1280, G.innerHeight || 720]; };
const hit = (x, y) => wrap(op.hitTest(x, y)); // the element on top at a point of the window
const pos = (x, y, o) => { const s = scrollPos(); return Object.assign({ clientX: x, clientY: y, screenX: x, screenY: y, pageX: x + s[0], pageY: y + s[1], movementX: 0, movementY: 0, detail: 0, button: 0, buttons: mouse.buttons }, MODS(mods), o); };
let mods = 0;
const pointer = (el, type, x, y, o) => send(el, Ctors.PointerEvent, type, pos(x, y, Object.assign({ pointerId: 1, pointerType: 'mouse', isPrimary: true, width: 1, height: 1, pressure: mouse.buttons ? 0.5 : 0, button: -1 }, o)));
const mev = (el, type, x, y, o) => send(el, Ctors.MouseEvent, type, pos(x, y, o));
const chain = el => { const a = []; for (let e = el; e && e.nodeType === 1; e = wrap(op.parent(idOf(e)))) a.push(e); return a; };
// setPointerCapture: `want` becomes the element that gets the events of the mouse before the next one of the pointer
I.capture = (el, id, what) => {
  if (what === 'has') return id === 1 && mouse.want === el;
  if (id !== 1) throw new G.DOMException(`Failed to execute '${what}PointerCapture' on 'Element': No active pointer with the given id is found.`, 'NotFoundError');
  if (what === 'release') { if (mouse.want === el) mouse.want = null; return; }
  if (!connected(el)) throw new G.DOMException("Failed to execute 'setPointerCapture' on 'Element': InvalidStateError", 'InvalidStateError'); if (mouse.buttons) mouse.want = el;
};
const holder = () => { // gives the element that has the pointer now
  if (mouse.want && !connected(mouse.want)) mouse.want = null; const old = mouse.cap; if (old === mouse.want) return old; mouse.cap = mouse.want; const say = (el, type) => pointer(el, type, mouse.x, mouse.y, { cancelable: false });
  if (old) say(connected(old) ? old : doc(), 'lostpointercapture'); if (mouse.cap) say(mouse.cap, 'gotpointercapture'); return mouse.cap;
};
// The handle of a slider follows the mouse. 16 px wide, as in Chrome.
const slide = (el, x, first) => {
  const r = op.windowRect(idOf(el)), w = r[2] - 16, lo = parseFloat(attr(el, 'min') ?? '') || 0, hi = attr(el, 'max') === null || isNaN(parseFloat(attr(el, 'max'))) ? 100 : parseFloat(attr(el, 'max')); if (w <= 0 || hi <= lo) return;
  const rtl = css(el, 'direction') === 'rtl', turn = f => rtl ? 1 - f : f, at = r[0] + 8 + w * turn((valueOf(el) - lo) / (hi - lo)); if (first) { mouse.slide = { el, off: Math.abs(x - at) <= 8 ? x - at : 0, was: valueOf(el) }; mouse.want = el; if (mouse.slide.off) return; }
  const v = valueOf(el); el.value = String(lo + (hi - lo) * turn(Math.min(1, Math.max(0, (x - mouse.slide.off - r[0] - 8) / w)))); if (valueOf(el) !== v) send(el, Ev, 'input', { cancelable: false });
};
const moveTo = (el, x, y) => {
  el = holder() || el; const old = mouse.over && connected(mouse.over) ? mouse.over : null, movementX = x - mouse.x, movementY = y - mouse.y; mouse.x = x; mouse.y = y;
  if (old !== el) {
    const a = chain(old), b = chain(el);
    if (old) { pointer(old, 'pointerout', x, y, { relatedTarget: el }); for (const e of a) if (!b.includes(e)) pointer(e, 'pointerleave', x, y, { relatedTarget: el, bubbles: false, cancelable: false }); mev(old, 'mouseout', x, y, { relatedTarget: el }); for (const e of a) if (!b.includes(e)) mev(e, 'mouseleave', x, y, { relatedTarget: el, bubbles: false, cancelable: false }); }
    mouse.over = el; op.setLive(1, el ? idOf(el) : -1);
    if (el) { const up = b.filter(e => !a.includes(e)).reverse(); pointer(el, 'pointerover', x, y, { relatedTarget: old }); for (const e of up) pointer(e, 'pointerenter', x, y, { relatedTarget: old, bubbles: false, cancelable: false }); mev(el, 'mouseover', x, y, { relatedTarget: old }); for (const e of up) mev(e, 'mouseenter', x, y, { relatedTarget: old, bubbles: false, cancelable: false }); }
  }
  if (el) { pointer(el, 'pointermove', x, y, { movementX, movementY }); mev(el, 'mousemove', x, y, { movementX, movementY }); }
  if (mouse.slide) { if (connected(mouse.slide.el)) slide(mouse.slide.el, x); else mouse.slide = null; }
};
const FOCUSABLE = el => { if (isDisabled(el)) return false; const t = tag(el); if (attr(el, 'tabindex') !== null) return true; if (t === 'input') return inputType(el) !== 'hidden'; return t === 'a' || t === 'area' ? attr(el, 'href') !== null : /^(button|select|textarea|i?frame|summary)$/.test(t) || t === 'dialog' && attr(el, 'open') !== null || editHost(el) === el; };
// The element that gets the keys, also inside shadow trees; document.activeElement only names the outermost host.
const active = () => { const n = I.page.active; return n >= 0 && op.isConnected(n) ? wrap(n) : null; };
const moveFocus = el => { const a = active(); if (a === el) return; if (a) commit(a); if (I.focusElement) I.focusElement(el); else if (el) el.focus(); else if (a) a.blur(); };
const focusFrom = el => { for (let e = el; e; e = wrap(op.parent(idOf(e)))) { if (e.nodeType !== 1) break; if (FOCUSABLE(e)) { moveFocus(e); return; } if (tag(e) === 'label') return; } moveFocus(null); };
const BUTTONS = [1, 4, 2, 8, 16];
const mouseDown = (el, x, y, button, detail) => {
  mouse.buttons |= BUTTONS[button] || 0; mouse.down = mouse.place = el; mouse.downButton = button; op.setLive(2, el ? idOf(el) : -1);
  if (!el) return;
  const compat = pointer(el, 'pointerdown', x, y, { button, detail: 0 }); mouse.noCompat = !compat;
  if (isDisabled(el)) return;
  const go = compat ? mev(el, 'mousedown', x, y, { button, detail }) : true;
  if (go) { if (connected(el)) focusFrom(el); if (detail === 1 && button === 0 && isTextField(el) && SELECTABLE.test(inputType(el))) caretEnd(el); if (detail === 2 && isTextField(el) && SELECTABLE.test(inputType(el))) el.setSelectionRange(0, valueOf(el).length); }
  if (go && compat && button === 0 && connected(el)) {
    if (tag(el) === 'input' && inputType(el) === 'range') slide(el, x, true);
    else { const src = chain(el).find(e => e.draggable === true); if (src) mouse.from = { src, x, y }; }
  }
  if (button === 2 && connected(el)) mev(el, 'contextmenu', x, y, { button, detail: 0 });
};
const commonParent = (a, b) => { const c = chain(a); return chain(b).find(e => c.includes(e)) || null; };
const mouseUp = (el, x, y, button, detail) => {
  mouse.buttons &= ~(BUTTONS[button] || 0); const down = mouse.down; mouse.down = mouse.from = null; op.setLive(2, -1); const sl = mouse.slide; mouse.slide = null; el = holder() || el;
  if (!el) return;
  pointer(el, 'pointerup', x, y, { button, detail: 0 });
  if (!isDisabled(el) && !mouse.noCompat) mev(el, 'mouseup', x, y, { button, detail });
  mouse.noCompat = false; if (sl && connected(sl.el) && valueOf(sl.el) !== sl.was) send(sl.el, Ev, 'change', { cancelable: false, composed: false }); mouse.want = null; holder();
  if (!down || !connected(el) || !connected(down)) return;
  const t = down === el ? el : commonParent(down, el);
  if (!t || isDisabled(t)) return;
  if (button !== 0) { pointer(t, 'auxclick', x, y, { button, detail }); return; }
  if (tag(t) === 'option' && op.closest(idOf(t), 'select') >= 0) { const s = wrap(op.closest(idOf(t), 'select')); if (!isDisabled(s)) pickOptions(s, s.multiple ? [...s.options].filter(o => o === t ? !o.selected : o.selected) : [t]); }
  pointer(t, 'click', x, y, { button, detail, pressure: 0 });
  if (detail === 2 && connected(t)) mev(t, 'dblclick', x, y, { button, detail });
};
const BTN = { left: 0, middle: 1, right: 2, back: 3, forward: 4, none: 0 };
const btn = b => typeof b === 'string' ? BTN[b] ?? 0 : b > 0 ? b | 0 : 0;
const clickAt = (t, x, y, button, count) => { for (let i = 1; i <= Math.max(1, count | 0); i++) { if (!connected(t)) break; mouseDown(t, x, y, button, i); mouseUp(connected(t) ? t : null, x, y, button, i); } };

// ---- which point of an element the mouse reaches ----
const upFrom = id => { const p = op.parent(id); return p >= 0 && op.nodeType(p) === 11 ? op.shadowHost(p) : p; };
const ancestor = el => { const s = el.assignedSlot; return s ? s : wrap(upFrom(idOf(el))); }; // as the page is shown: through slots and out of shadow trees
const within = (el, t) => { for (let e = t; e && e.nodeType === 1; e = ancestor(e)) if (e === el) return true; return false; };
const css = (el, p) => op.computed(idOf(el), p);
// "<div#menu.open> "Sign in"": enough to find it again
const title = (el, text) => {
  const own = attr(el, 'aria-label') || attr(el, 'title') || attr(el, 'alt') || attr(el, 'placeholder') || (text || /^(button|a|label|summary|option|h[1-6])$/.test(tag(el)) ? innerText(el) : ''), t = own.replace(/\s+/g, ' ').trim(), role = attr(el, 'role');
  return describe(el) + (role ? ' (' + role + ')' : '') + (t ? ' "' + (t.length > 60 ? t.slice(0, 60) + '...' : t) + '"' : '');
};
const innerText = el => { const t = op.textContent(idOf(el)); return t.length > 2000 ? t.slice(0, 2000) : t; };
const boxes = el => { const l = op.windowRect(idOf(el), true); return l.length > 1 ? l.slice(1) : l; }; // one for each line
const big = r => r[2] >= 1 && r[3] >= 1;
// The middle of every line, then points nearer to the edges for an element that is covered in part
const spots = el => { const l = boxes(el).filter(big), o = []; for (const [fx, fy] of [[0.5, 0.5], [0.2, 0.5], [0.8, 0.5], [0.5, 0.2], [0.5, 0.8]]) for (const r of l.slice(0, 20)) o.push([r[0] + r[2] * fx, r[1] + r[3] * fy]); return o; };
const inWindow = ([x, y]) => { const [w, h] = viewport(); return x >= 0 && y >= 0 && x < w && y < h; };
const free = (el, ok) => { for (const p of spots(el)) if (inWindow(p)) { const t = hit(p[0], p[1]); if (t && ok(t)) return { t, x: p[0], y: p[1] }; } return null; };
const TICK = /^(checkbox|radio|file)$/;
// Layout has no box for the parts of a drawing and for display: contents. The box they are shown in, or null when they are not shown.
const shownIn = el => {
  for (let e = el, p; e && e.nodeType === 1; e = p) {
    if (boxes(e).length) return e; const d = css(e, 'display'); p = ancestor(e); if (d === 'none' || d !== 'contents' && !(op.closest(idOf(e), 'svg') >= 0)) return null;
    if (p && tag(p) === 'details' && attr(p, 'open') === null && tag(e) !== 'summary') return null;
  }
  return null;
};
// Finds a point where a click reaches the element, and scrolls when there is none: under a sticky head it is free at another place.
// Gives {t, x, y} with the element that gets the events, or {cover} or {why} when it cannot be clicked.
const reach = el => {
  const label = tag(el) === 'label' ? el.control : null, own = t => within(el, t) || label && within(label, t) || TICK.test(inputType(el)) && labelled(t) === el;
  if (tag(el) === 'option' || tag(el) === 'area') { const r = op.windowRect(idOf(el)); return { t: el, x: r[0], y: r[1] }; } // drawn by their select or image
  let target = el, ok = own, box = boxes(el);
  if (!box.some(big)) { // nothing of its own to hit: what is inside, else the label of a hidden input
    const around = box.length ? null : shownIn(el), kid = box.length || around ? op.queryAll(idOf(el), '*').slice(0, 200).map(wrap).find(e => boxes(e).some(big)) : null;
    if (kid) target = kid; else if (tag(el) === 'input') { const l = [...el.labels || []].find(l => boxes(l).some(big)); if (l) { target = l; ok = t => within(l, t) || t === el; } }
    if (target === el) {
      if (around) { const r = reach(around); return r.t ? { t: el, x: r.x, y: r.y } : r; } // the events go to the part itself
      if (!box.length) return boxes(doc().documentElement).length ? { why: 'is not shown (display: none)' } : { t: el, x: 0, y: 0 }; // no layout at all: a program without one
      const seen = () => { const r = boxes(el)[0], t = hit(r[0], r[1]); return { t: el, x: r[0], y: r[1], over: t && !within(el, t) && !within(t, el) && above(t, el) ? t : null }; };
      I.html.intoView(el, 'needed', 'needed'); const r = seen(); return r.over ? { cover: r.over, x: r.x, y: r.y } : r; // an empty box, such as a picture that is not loaded
    }
  }
  if (css(target, 'pointer-events') === 'none') { const o = ok; ok = t => o(t) || within(t, target); }
  let r = free(target, ok); if (r) return r;
  for (const m of ['center', 'end', 'start']) { I.html.intoView(target, m, 'needed'); if ((r = free(target, ok))) return r; }
  if (css(target, 'visibility') !== 'visible') return { why: 'is not visible (visibility: ' + css(target, 'visibility') + ')' };
  if (tag(el) === 'input' && target === el) for (const l of el.labels || []) if ((r = free(l, t => within(l, t)))) return r;
  let p; for (const m of ['start', 'center']) { I.html.intoView(target, m, 'needed'); p = spots(target).find(inWindow) || p; } if (!p) return { why: 'is outside the window and cannot be scrolled into it' };
  const cover = hit(p[0], p[1]); return cover && !within(cover, target) ? { cover, x: p[0], y: p[1] } : { why: 'is cut off by a box around it' };
};
const isDialogOver = t => tag(t) === 'dialog' && op.matches(idOf(t), ':modal');
// Is `t` in a layer of its own that `el` is not in?
const above = (t, el) => { if (isDialogOver(t)) return true; for (let e = t; e && e.nodeType === 1 && !within(e, el); e = ancestor(e)) if (/^(absolute|fixed)$/.test(css(e, 'position'))) return true; return false; };
const layerOf = (t, el) => { let top = t; for (let e = t; e && e.nodeType === 1 && !within(e, el); e = ancestor(e)) if (tag(e) === 'dialog' || css(e, 'position') !== 'static') top = e; return top; }; // the whole overlay, not the line of text in it
const state = el => { const c = tag(el) === 'label' ? el.control || el : el, o = {}; if (tag(c) === 'input' && /^(checkbox|radio)$/.test(inputType(c))) o.checked = !!c.checked; for (const k of ['expanded', 'pressed', 'checked', 'selected']) { const v = attr(el, 'aria-' + k); if (v !== null) o[k] = v; } if (tag(el) === 'summary') o.open = attr(wrap(op.parent(idOf(el))), 'open') !== null; return o; };
// A click by a tool. Covered or not shown: nothing is sent, and the answer says why.
const clickEl = (el, x, y, button = 0, count = 1) => {
  if (el) needEnabled(el); let r;
  if (Number.isFinite(x) && Number.isFinite(y) && x !== null && y !== null) r = { t: hit(x, y) || doc().body || doc().documentElement, x, y }; else r = reach(el);
  const name = title(el || r.t); if (r.why) return { name, why: r.why };
  if (r.cover) return { name, cover: title(layerOf(r.cover, el), true), modal: isDialogOver(r.cover) };
  const who = el || r.t, was = state(who); moveTo(r.t, r.x, r.y); op.acting(); clickAt(r.t, r.x, r.y, button, count);
  const now = connected(who) ? state(who) : {}, changed = {}; for (const k in now) if (now[k] !== was[k]) changed[k] = now[k];
  return { name, x: r.x, y: r.y, changed, to: r.t !== who ? title(r.t) : undefined };
};
// What the drag of 31-drag.js needs from here
I.input = {
  send, pos, title, near: e => wrap(upFrom(idOf(e))), under: (x, y) => { const [w, h] = viewport(); return x < 0 || y < 0 || x >= w || y >= h ? null : hit(x, y) || doc().body; },
  takesText: el => !!el && (isTextField(el) && !readOnly(el) && !isDisabled(el) || !!editHost(el)), putText: (el, s) => { moveFocus(isTextField(el) ? el : editHost(el)); insertAt(el, s, 'insertFromDrop'); },
};
// From here on the page gets no pointer and mouse events, only those of the drag
const startDrag = (f, x, y) => {
  const lib = I.dragLib(), d = lib.start(f.src, f.x, f.y); if (!d || !(mouse.buttons & 1)) return;
  mouse.want = null; const t = holder() || mouse.over; if (t && connected(t)) { pointer(t, 'pointercancel', x, y, { cancelable: false }); pointer(t, 'pointerout', x, y); for (const e of chain(t)) pointer(e, 'pointerleave', x, y, { bubbles: false, cancelable: false }); } mouse.over = null;
  if (op.dragOut(lib.pack(d))) { mouse.held = d; return; } // the client carries it on, see dragEvent
  mouse.drag = d; lib.over(d, x, y); lib.over(d, x, y);
};
const endDrag = () => { mouse.drag = mouse.down = mouse.from = null; op.setLive(2, -1); };
const dragEvent = (kind, x, y, data, m) => {
  const lib = I.dragLib(); mods = m | 0; if (kind === 'dragEnter' || !mouse.held) mouse.held = lib.unpack(mouse.held, data); const d = mouse.held; mouse.x = x; mouse.y = y; const b = mouse.buttons; mouse.buttons = 0;
  try { if (kind === 'dragCancel') { mouse.held = null; lib.leave(d, x, y); return; } lib.over(d, x, y); if (kind === 'drop') { mouse.held = null; mouse.down = null; lib.drop(d, x, y, () => { }); } } finally { mods = 0; mouse.buttons = b; }
};
// `m`: the keys that are held, when the client says so; otherwise what the keyboard did last counts
const mouseEvent = (kind, x, y, button, count, m) => { const was = mods; if (typeof m === 'number') mods = m; try { return mouseEventNow(kind, x, y, button, count); } finally { mods = was; } };
const mouseEventNow = (kind, x, y, button, count) => {
  const t = hit(x, y) || (mouse.x === x && mouse.y === y && mouse.over && connected(mouse.over) ? mouse.over : null) || doc().body || doc().documentElement;
  kind = String(kind).toLowerCase().replace(/^mouse(pressed|released|moved|wheel)$/, (m, k) => ({ pressed: 'mousedown', released: 'mouseup', moved: 'mousemove', wheel: 'wheel' })[k]);
  switch (kind) {
    case 'mousemove': {
      if (mouse.drag) { mouse.x = x; mouse.y = y; I.dragLib().over(mouse.drag, x, y); return; }
      moveTo(t, x, y); const f = mouse.from; if (f && mouse.buttons & 1 && Math.max(Math.abs(x - f.x), Math.abs(y - f.y)) >= 3) { mouse.from = null; if (connected(f.src)) startDrag(f, x, y); } return;
    }
    case 'mousedown': { if (mouse.x !== x || mouse.y !== y) moveTo(t, x, y); const u = mouse.lastUp, now = op.now(); mouse.detail = count || (u && u.x === x && u.y === y && u.button === button && now - u.t < 500 ? u.n + 1 : 1); mouseDown(t, x, y, button, mouse.detail); return; }
    case 'wheel': if (mouse.x !== x || mouse.y !== y || !mouse.over) moveTo(t, x, y); return; // the turn itself is the action scroll
    case 'mouseup': if (mouse.drag) { const d = mouse.drag; if (button !== 0) return; mouse.x = x; mouse.y = y; if (d.x !== x || d.y !== y) I.dragLib().over(d, x, y); endDrag(); I.dragLib().drop(d, x, y, () => { mouse.buttons = 0; }); return; } mouse.lastUp = { x, y, button, t: op.now(), n: mouse.detail || 1 }; mouseUp(t, x, y, button, mouse.detail || 1); return;
  }
  throw new ErrorCtor('Unknown mouse event: ' + kind);
};
// ---- scrolling by the wheel, by keys and by tools ----
const pageBox = el => el === doc().documentElement || el === doc().body && css(doc().documentElement, 'overflow-y') === 'visible' && css(doc().documentElement, 'overflow-x') === 'visible';
const SCROLLER = /^(auto|scroll)$/;
// The boxes around an element that scroll, from the inside out: [box, across, down]. A fixed box does not move with what is around it,
// an absolute one only with the boxes that hold it.
const scrollers = el => {
  const l = []; let loose = false;
  for (let e = el; e && e.nodeType === 1 && !pageBox(e); e = ancestor(e)) {
    const p = css(e, 'position'); if (loose && p === 'static') continue; loose = false;
    const x = SCROLLER.test(css(e, 'overflow-x')), y = SCROLLER.test(css(e, 'overflow-y')); if (x || y) l.push([e, x, y]);
    if (p === 'fixed') break; loose = p === 'absolute';
  }
  return l;
};
const posOf = e => { if (e) { const s = I.html.elScroll(e); return [s[0], s[1]]; } return scrollPos(); };
const rangeOf = e => { const r = e || doc().documentElement, [w, h] = viewport(); return e ? [Math.max(0, r.scrollWidth - r.clientWidth), Math.max(0, r.scrollHeight - r.clientHeight)] : r ? [Math.max(0, r.scrollWidth - w), Math.max(0, r.scrollHeight - h)] : [0, 0]; };
const room = (e, dx, dy) => { const p = posOf(e), m = rangeOf(e); return dx < 0 && p[0] > 0 || dx > 0 && p[0] < m[0] - 0.5 || dy < 0 && p[1] > 0 || dy > 0 && p[1] < m[1] - 0.5; };
const locked = () => { const r = doc().documentElement, b = doc().body; if (!r) return [true, true]; const cut = e => ['overflow-x', 'overflow-y'].map(p => /^(hidden|clip)$/.test(css(e, p))), a = cut(r); return a[0] || a[1] || !b || !/^visible$/.test(css(r, 'overflow-x')) || !/^visible$/.test(css(r, 'overflow-y')) ? a : cut(b); };
const boxName = e => e ? title(e) : 'the page';
const move = (e, dx, dy) => { const p = posOf(e); if (e) I.html.setScroll(e, p[0] + dx, p[1] + dy); else scrollTo(p[0] + dx, p[1] + dy); return { used: true, name: boxName(e), node: e ? idOf(e) : -1, from: p, max: rangeOf(e) }; };
// As browsers do: the innermost box that still can move that way takes all of it; one at its end leaves it to the next around it.
// `only`: that box or the page, none further out.
const roll = (el, dx, dy, only) => {
  const tried = [];
  for (const [e, x, y] of scrollers(el)) {
    const [ax, ay] = [x ? dx : 0, y ? dy : 0], m = rangeOf(e); if (!ax && !ay || !m[0] && !m[1]) continue;
    if (room(e, ax, ay)) return move(e, ax, ay); tried.push(boxName(e) + ' is at its end');
    if (only || (ay ? css(e, 'overscroll-behavior-y') || css(e, 'overscroll-behavior') : css(e, 'overscroll-behavior-x') || css(e, 'overscroll-behavior')).match(/contain|none/)) return { used: only || false, stop: true, name: boxName(e), tried };
  }
  const [lx, ly] = locked(), [ax, ay] = [lx ? 0 : dx, ly ? 0 : dy];
  if ((ax || ay) && room(null, ax, ay)) return move(null, ax, ay);
  const m = rangeOf(null); tried.push(!m[0] && !m[1] || dy && !dx && !m[1] || dx && !dy && !m[0] ? 'the page is not longer than the window' : !ax && !ay ? 'the page is locked by overflow: hidden' : 'the page is at its end');
  return { used: false, name: tried.length > 1 ? tried[0].replace(/ is at its end$/, '') : 'the page', tried };
};
// quiet: a frame inside got the event already. `id`: scroll the box that holds this element, whatever the mouse is over.
const scrollBy = (dx, dy, quiet, id) => {
  let t, el = null;
  if (id !== undefined && id !== null) {
    el = t = need(id); const box = scrollers(el).find(([e, x, y]) => { const m = rangeOf(e); return x && m[0] || y && m[1]; }); // only the box is brought into view: the page and what is in the box move by the wheel alone
    if (box) { const r = reach(box[0]); if (r.t) { t = r.t; moveTo(t, r.x, r.y); } } // the event goes there also when something covers it
  } else t = mouse.over && connected(mouse.over) || mouse.x || mouse.y ? hit(mouse.x, mouse.y) || mouse.over : doc().body || doc().documentElement;
  if (!t) return { used: false, name: 'the page', tried: ['the page is empty'] };
  op.acting();
  if (!quiet && !send(t, Ctors.WheelEvent, 'wheel', pos(mouse.x, mouse.y, { deltaX: dx, deltaY: dy, deltaMode: 0 }))) return { used: true, prevented: true, name: title(el || t), tried: ['the page handled the wheel itself'] };
  return roll(el || t, dx, dy, !!el);
};
// Keys scroll the box with the focus, or the one that was clicked last, by nearly its height
const keyScroll = (el, dx, dy, pages) => {
  const a = active(), from = el || (a && a !== doc().body ? a : null) || (mouse.place && connected(mouse.place) ? mouse.place : doc().body || doc().documentElement); if (!from) return;
  if (!pages) { roll(from, dx, dy); return; }
  const s = scrollers(from).find(([e, , y]) => y && room(e, 0, dy)), h = s ? s[0].clientHeight : viewport()[1]; roll(from, 0, dy * Math.max(h * 0.875, h - 40));
};

// ---- text editing ----
const dirty = new WeakMap(), raw = new WeakMap(); // value before the user's edits; text of number/email fields as typed
const valueApi = el => tag(el) === 'textarea' ? areaValue : inputValue;
const valueOf = el => { const a = valueApi(el); return a ? a.get(el) : el.value; };
// Through the prototype setter, so frameworks that watch the instance property still see a change.
const setNative = (el, v) => { const a = valueApi(el); if (a) a.set(el, v); else el.value = v; };
const commit = el => { if (!dirty.has(el)) return; const v = dirty.get(el); dirty.delete(el); raw.delete(el); if (connected(el) && valueOf(el) !== v) send(el, Ev, 'change', { cancelable: false, composed: false }); };
const markDirty = el => { if (dirty.has(el)) return; dirty.set(el, valueOf(el)); apply(addListener, el, ['blur', () => commit(el), { capture: true, once: true }]); };
const caretEnd = el => { try { const n = valueOf(el).length; el.setSelectionRange(n, n); } catch {} };
const inputEv = (el, type, inputType, data) => send(el, Ctors.InputEvent, type, { inputType, data: data ?? null, cancelable: type === 'beforeinput' });
const rawOf = el => { const r = raw.get(el), v = valueOf(el); return r && r.seen === v ? r.text : v; };
// change(text, start, end) -> [text, caret] | null when there is nothing to do
const editField = (el, kind, data, change) => {
  if (readOnly(el) || isDisabled(el)) return false;
  const sel = SELECTABLE.test(inputType(el)), v = sel ? valueOf(el) : rawOf(el), a = sel ? el.selectionStart ?? v.length : v.length, b = sel ? el.selectionEnd ?? v.length : v.length;
  const r = change(v, a, b); if (!r) return false;
  if (!inputEv(el, 'beforeinput', kind, data)) return false;
  markDirty(el); setNative(el, r[0]);
  if (sel) try { el.setSelectionRange(r[1], r[1]); } catch {} else raw.set(el, { text: r[0], seen: valueOf(el) });
  inputEv(el, 'input', kind, data); return true;
};
const insertField = (el, text, kind = 'insertText') => {
  const ty = inputType(el); if (ty !== 'textarea') text = text.replace(/[\r\n]+/g, ''); else text = text.replace(/\r\n?/g, '\n');
  if (ty === 'number') text = text.replace(/[^0-9eE+\-.,]/g, ''); if (!text) return false;
  return editField(el, kind, text === '\n' ? null : text, (v, a, b) => { const m = attr(el, 'maxlength'), mx = m === null || !/^\d+$/.test(m) || ty === 'number' ? Infinity : +m, t = text.slice(0, Math.max(0, mx - (v.length - (b - a)))); return t || a !== b ? [v.slice(0, a) + t + v.slice(b), a + t.length] : null; });
};
const prevChar = (s, i) => i > 1 && /[\udc00-\udfff]/.test(s[i - 1]) && /[\ud800-\udbff]/.test(s[i - 2]) ? i - 2 : i - 1;
const nextChar = (s, i) => /[\ud800-\udbff]/.test(s[i] || '') && /[\udc00-\udfff]/.test(s[i + 1] || '') ? i + 2 : i + 1;
const wordLeft = (s, i) => { while (i > 0 && /\s/.test(s[i - 1])) i--; while (i > 0 && !/\s/.test(s[i - 1])) i--; return i; };
const wordRight = (s, i) => { while (i < s.length && /\s/.test(s[i])) i++; while (i < s.length && !/\s/.test(s[i])) i++; return i; };
const deleteField = (el, back, word) => editField(el, word ? back ? 'deleteWordBackward' : 'deleteWordForward' : back ? 'deleteContentBackward' : 'deleteContentForward', null, (v, a, b) => {
  if (a === b) { if (back) { if (!a) return null; a = word ? wordLeft(v, a) : prevChar(v, a); } else { if (b >= v.length) return null; b = word ? wordRight(v, b) : nextChar(v, b); } }
  return [v.slice(0, a) + v.slice(b), a];
});
// contenteditable
const hostRange = host => {
  const s = doc().getSelection(); let r = s && s.rangeCount ? s.getRangeAt(0) : null;
  if (!r || !op.contains(idOf(host), idOf(r.startContainer)) || !op.contains(idOf(host), idOf(r.endContainer))) { r = doc().createRange(); r.selectNodeContents(host); r.collapse(false); if (s) { s.removeAllRanges(); s.addRange(r); } }
  return r;
};
const putCaret = (n, i) => { const s = doc().getSelection(); if (s) s.collapse(n, i); };
const insertHost = (host, text, kind = 'insertText') => {
  if (!inputEv(host, 'beforeinput', kind, kind === 'insertText' ? text : null)) return;
  const r = hostRange(host); if (!r.collapsed) r.deleteContents();
  text.split('\n').forEach((line, i) => {
    const q = hostRange(host);
    if (i) { const br = doc().createElement('br'); q.insertNode(br); let next = br.nextSibling; if (!next) { next = doc().createTextNode(''); br.parentNode.appendChild(next); } putCaret(next.nodeType === 3 ? next : br.parentNode, next.nodeType === 3 ? 0 : [...br.parentNode.childNodes].indexOf(br) + 1); }
    if (!line) return;
    const p = hostRange(host); let n = p.startContainer, o = p.startOffset;
    if (n.nodeType !== 3) { const before = n.childNodes[o - 1]; if (before && before.nodeType === 3) { n = before; o = n.data.length; } }
    if (n.nodeType === 3) { n.insertData(o, line); putCaret(n, o + line.length); } else { const t = doc().createTextNode(line); n.insertBefore(t, n.childNodes[o] || null); putCaret(t, line.length); }
  });
  inputEv(host, 'input', kind, kind === 'insertText' ? text : null);
};
const deleteHost = (host, back) => {
  const kind = back ? 'deleteContentBackward' : 'deleteContentForward'; let r = hostRange(host), run;
  if (!r.collapsed) run = () => { r.deleteContents(); };
  else {
    const ids = [host, ...descendants(host)].filter(n => n.nodeType === 3 && n.data.length); let n = r.startContainer, o = r.startOffset;
    if (n.nodeType !== 3 || (back ? o === 0 : o === n.data.length)) {
      const probe = doc().createRange(); const inside = t => { probe.setStart(t, 0); return back ? t !== n && r.comparePoint(t, t.data.length) <= 0 : t !== n && r.comparePoint(t, 0) >= 0; };
      const c = ids.filter(inside); n = back ? c[c.length - 1] : c[0]; if (!n) return; o = back ? n.data.length : 0;
    }
    run = () => { const from = back ? prevChar(n.data, o) : o, to = back ? o : nextChar(n.data, o); n.deleteData(from, to - from); putCaret(n, from); };
  }
  if (!inputEv(host, 'beforeinput', kind, null)) return; run(); inputEv(host, 'input', kind, null);
};
const descendants = n => { const out = [], w = doc().createTreeWalker(n); for (let c; c = w.nextNode();) { out.push(c); } return out; };
const insertAt = (el, text, kind) => { if (isTextField(el)) return insertField(el, text, kind); const h = editHost(el); if (h) insertHost(h, text, kind); };
const selectAll = el => { if (isTextField(el)) { try { el.select(); } catch {} } else { const s = doc().getSelection(); if (s) s.selectAllChildren(editHost(el) || doc().body); } };

// ---- keyboard ----
const KEYS = { Enter: 13, Tab: 9, Escape: 27, Backspace: 8, Delete: 46, ' ': 32, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Home: 36, End: 35, PageUp: 33, PageDown: 34, Insert: 45, Shift: 16, Control: 17, Alt: 18, Meta: 91, CapsLock: 20, '-': 189, '=': 187, '+': 187, '[': 219, ']': 221, '\\': 220, ';': 186, ':': 186, "'": 222, '"': 222, ',': 188, '.': 190, '/': 191, '?': 191, '`': 192, '~': 192, _: 189, '{': 219, '}': 221, '|': 220, '<': 188, '>': 190, '!': 49, '@': 50, '#': 51, $: 52, '%': 53, '^': 54, '&': 55, '*': 56, '(': 57, ')': 48 };
const PUNCT = { 189: 'Minus', 187: 'Equal', 219: 'BracketLeft', 221: 'BracketRight', 220: 'Backslash', 186: 'Semicolon', 222: 'Quote', 188: 'Comma', 190: 'Period', 191: 'Slash', 192: 'Backquote' };
const keyCode = k => k in KEYS ? KEYS[k] : /^F([1-9]|1\d|2[0-4])$/.test(k) ? 111 + +k.slice(1) : /^[a-z0-9]$/i.test(k) ? k.toUpperCase().charCodeAt(0) : 0;
const codeOf = k => { const n = keyCode(k); return /^[a-z]$/i.test(k) ? 'Key' + k.toUpperCase() : k === ' ' ? 'Space' : /^(Shift|Control|Alt|Meta)$/.test(k) ? k + 'Left' : k.length > 1 ? k : PUNCT[n] || (n >= 48 && n <= 57 ? 'Digit' + String.fromCharCode(n) : ''); };
const keyTarget = () => active() || doc().body || doc().documentElement;
let repeat = false;
const kev = (type, key, code, m, extra) => { const n = keyCode(key); return send(keyTarget(), Ctors.KeyboardEvent, type, Object.assign({ key, code: code || codeOf(key), keyCode: n, which: n, charCode: 0, location: 0, repeat }, MODS(m), extra)); };
const charInput = (key, code, text, m) => {
  const ch = text === '\r' || text === '\n' ? 13 : text.codePointAt(0), t = keyTarget();
  if (!kev('keypress', key, code, m, { charCode: ch, keyCode: ch, which: ch })) return;
  if (ch === 13) { enter(keyTarget(), t); return; }
  if (ch === 32 && !editable(keyTarget()) && !isDisabled(keyTarget()) && !/^(button|summary|select|input|option)$/.test(tag(keyTarget()))) { keyScroll(null, 0, m & 8 ? -1 : 1, true); return; }
  insertAt(keyTarget(), text);
};
const rootOf = el => { let n = idOf(el); for (let p; (p = op.parent(n)) >= 0;) n = p; return n; };
const formOf = el => I.formOwner ? I.formOwner(el) : el.form;
const BLOCKS = /^(text|search|url|tel|email|password|date|month|week|time|datetime-local|number)$/;
const enter = el => {
  const t = tag(el), ty = inputType(el);
  if (t === 'textarea') { insertField(el, '\n', 'insertLineBreak'); return; }
  if (editHost(el) && t !== 'input') { insertHost(editHost(el), '\n', 'insertParagraph'); return; }
  if (t === 'button' || t === 'summary' || (t === 'a' || t === 'area') && attr(el, 'href') !== null || t === 'input' && /^(submit|button|reset|image|file|color)$/.test(ty)) { keyClick(el); return; }
  if (t !== 'input') return;
  commit(el); if (!connected(el)) return;
  const f = formOf(el); if (!f) return;
  const all = op.queryAll(rootOf(el), 'button,input').map(wrap).filter(e => formOf(e) === f), b = all.find(e => tag(e) === 'button' ? !/^(button|reset)$/i.test(attr(e, 'type') || '') : /^(submit|image)$/.test(inputType(e)));
  if (b) { if (!isDisabled(b)) keyClick(b); return; }
  if (all.filter(e => tag(e) === 'input' && BLOCKS.test(inputType(e))).length > 1) return;
  if (I.requestSubmit) I.requestSubmit(f, null); else f.requestSubmit();
};
const keyClick = el => { if (!isDisabled(el)) { const s = op.windowRect(idOf(el)); pointer(el, 'click', s[0] + s[2] / 2, s[1] + s[3] / 2, { button: 0, detail: 0, pointerId: -1, pointerType: '' }); } };
// One step up in the page as it is drawn: a child of a shadow host stands in its slot, and nowhere without one (-1)
const drawnIn = id => { const p = op.parent(id); return p < 0 ? -1 : op.nodeType(p) === 11 ? op.shadowHost(p) : op.shadow(p) >= 0 ? I.slotFor(id, p) : p; };
const visible = el => { let e = el; for (let n; e && e.nodeType === 1; n = drawnIn(idOf(e)), e = n < 0 ? null : wrap(n)) if (op.computed(idOf(e), 'display') === 'none' || attr(e, 'hidden') !== null) return false; return !!e && op.computed(idOf(el), 'visibility') !== 'hidden'; };
const tabMove = back => {
  const tabIndex = e => { const v = attr(e, 'tabindex'); return v !== null && /^\s*-?\d+/.test(v) ? parseInt(v, 10) : 0; };
  let scoped = false, all = op.queryDeep('a[href],area[href],button,input,select,textarea,iframe,frame,summary,[tabindex],[contenteditable]').map(wrap).filter(e => FOCUSABLE(e) && tabIndex(e) >= 0 && visible(e));
  // tabindex counts inside one tree or slot; what is in there has the place of its host or slot
  if (all.some(e => rootOf(e) !== 0 || op.shadow(idOf(e)) >= 0)) {
    const at = new Map(op.queryDeep('*').map((n, k) => [n, k])), keys = new Map();
    for (const e of all) {
      let key = [];
      for (let x = idOf(e); x >= 0;) {
        const i = tabIndex(wrap(x)); if (i < 0) { key = null; break; } key.unshift(i || Infinity, at.get(x));
        let n = x; x = -1; for (let p; (p = op.parent(n)) >= 0; n = p) if (op.shadow(p) >= 0) { x = I.slotFor(n, p); break; }
        if (x < 0) x = op.shadowHost(n);
      }
      keys.set(e, key);
    }
    const before = (a, b) => { for (let i = 0; i < a.length && i < b.length; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1; return a.length - b.length; };
    all = all.filter(e => keys.get(e)).sort((a, b) => before(keys.get(a), keys.get(b))); scoped = true;
  }
  const cur = active(), radios = e => inputType(e) === 'radio' && attr(e, 'name');
  const items = all.filter(e => { if (!radios(e) || e === cur) return true; const g = all.filter(x => radios(x) === radios(e) && rootOf(x) === rootOf(e) && formOf(x) === formOf(e)); if (g.includes(cur)) return false; const c = g.find(x => x.checked); return c ? c === e : back ? g[g.length - 1] === e : g[0] === e; });
  const order = scoped ? items : [...items.filter(e => tabIndex(e) > 0).sort((a, b) => tabIndex(a) - tabIndex(b)), ...items.filter(e => tabIndex(e) === 0)];
  if (!order.length) return;
  let i = cur ? order.indexOf(cur) : -1;
  if (i < 0 && cur) { const at = new Map(op.queryDeep('*').map((n, k) => [n, k])), from = at.get(idOf(cur)), after = order.findIndex(e => at.get(idOf(e)) > from); i = after < 0 ? order.length : back ? after : after - 1; if (back) i = after < 0 ? order.length : after; } else if (i < 0) i = back ? order.length : -1;
  i += back ? -1 : 1; const next = order[(i + order.length) % order.length];
  moveFocus(next); if (tag(next) === 'input' && SELECTABLE.test(inputType(next))) try { next.setSelectionRange(0, valueOf(next).length); } catch {}
};
const arrow = (el, key, m) => {
  const ty = el ? inputType(el) : '', d = key === 'ArrowLeft' || key === 'ArrowUp' || key === 'Home' ? -1 : 1, edge = key === 'Home' || key === 'End', vert = key === 'ArrowUp' || key === 'ArrowDown';
  if (el && SELECTABLE.test(ty) && isTextField(el)) {
    const v = valueOf(el), a = el.selectionStart, b = el.selectionEnd, backward = el.selectionDirection === 'backward', head = backward ? a : b, anchor = backward ? b : a; let to;
    const lineStart = i => ty === 'textarea' ? v.lastIndexOf('\n', i - 1) + 1 : 0, lineEnd = i => { const n = ty === 'textarea' ? v.indexOf('\n', i) : -1; return n < 0 ? v.length : n; };
    if (edge || (m & 4) && !vert) to = d < 0 ? m & 2 ? 0 : lineStart(head) : m & 2 ? v.length : lineEnd(head);
    else if (vert) { const s = lineStart(head), col = head - s; if (d < 0) to = s === 0 ? 0 : Math.min(lineStart(s - 1) + col, s - 1); else { const e = lineEnd(head); to = e === v.length ? e : Math.min(e + 1 + col, lineEnd(e + 1)); } }
    else if (a !== b && !(m & 8)) to = d < 0 ? a : b; else to = m & 3 ? d < 0 ? wordLeft(v, head) : wordRight(v, head) : d < 0 ? Math.max(0, head ? prevChar(v, head) : 0) : Math.min(v.length, nextChar(v, head));
    if (m & 8) el.setSelectionRange(Math.min(anchor, to), Math.max(anchor, to), to < anchor ? 'backward' : 'forward'); else el.setSelectionRange(to, to);
    return;
  }
  if (el && (ty === 'number' || ty === 'range') && !edge) { if (ty === 'number' && !vert || readOnly(el)) return; const before = valueOf(el), up = key === 'ArrowUp' || key === 'ArrowRight'; markDirty(el); if (up) el.stepUp(); else el.stepDown(); const v = valueOf(el); if (v !== before) { setNative(el, v); send(el, Ctors.InputEvent, 'input', { cancelable: false, inputType: '' }); commit(el); } return; }
  if (el && ty === 'radio' && !edge) { const n = attr(el, 'name'), g = op.queryAll(rootOf(el), 'input').map(wrap).filter(e => inputType(e) === 'radio' && attr(e, 'name') === n && formOf(e) === formOf(el) && !isDisabled(e)); if (n && g.length > 1) { const e = g[(g.indexOf(el) + d + g.length) % g.length]; moveFocus(e); keyClick(e); } return; }
  if (el && ty === 'select') { const os = [...el.options].filter(o => !isDisabled(o)), i = os.findIndex(o => o.selected), n = os[edge ? d < 0 ? 0 : os.length - 1 : Math.max(0, Math.min(os.length - 1, i + d))]; if (n && !n.selected) pickOptions(el, [n]); return; }
  if (el && editHost(el)) { const s = doc().getSelection(), n = s && s.focusNode, o = s && s.focusOffset; if (n && n.nodeType === 3 && !vert) { const to = edge ? d < 0 ? 0 : n.data.length : Math.max(0, Math.min(n.data.length, d < 0 ? prevChar(n.data, o) : nextChar(n.data, o))); if (m & 8 && s.extend) s.extend(n, to); else s.collapse(n, to); } return; }
  if (edge) keyScroll(null, 0, d * 1e7); else keyScroll(null, vert ? 0 : 40 * d, vert ? 40 * d : 0);
};
const keyDown = (key, code, text, m) => {
  mods = m; if (text === undefined || text === null) text = key === 'Enter' ? '\r' : [...key].length === 1 ? key : '';
  if (!kev('keydown', key, code, m)) return;
  const el = keyTarget(); if (!el) return;
  const command = !!(m & 6) && !(m & 1);
  switch (key) {
    case 'Tab': if (!(m & 7)) tabMove(!!(m & 8)); return;
    case 'Escape': if (!(m & 7)) I.html.escape(); return;
    case 'Backspace': case 'Delete': if (isTextField(el)) deleteField(el, key === 'Backspace', !!(m & 3)); else if (editHost(el)) deleteHost(editHost(el), key === 'Backspace'); return;
    case 'ArrowLeft': case 'ArrowRight': case 'ArrowUp': case 'ArrowDown': case 'Home': case 'End': arrow(active(), key, m); return;
    case 'PageUp': case 'PageDown': { const d = key === 'PageUp' ? -1 : 1; if (inputType(el) === 'textarea') { for (let n = Math.max(1, (el.rows || 2) - 1); n > 0; n--) arrow(el, d < 0 ? 'ArrowUp' : 'ArrowDown', m); } else keyScroll(null, 0, d, true); return; }
    case 'a': case 'A': if (command) { selectAll(el); return; }
  }
  if (text && !command) charInput(key, code, text, m);
};
const keyUp = (key, code, m) => {
  mods = m; const go = kev('keyup', key, code, m), el = active();
  if (go && key === ' ' && el && (/^(button|summary)$/.test(tag(el)) || tag(el) === 'input' && /^(button|submit|reset|image|checkbox|radio|file|color)$/.test(inputType(el)))) keyClick(el);
};
const press = (key, code, text, m) => { repeat = false; keyDown(key, code, text, m); keyUp(key, code, m); mods = 0; };

// ---- form values ----
const labelled = el => { const l = tag(el) === 'label' ? el : wrap(op.closest(idOf(el), 'label')); return l && l.control || null; };
const editable = el => isTextField(el) || !!editHost(el);
const pickOptions = (s, opts) => {
  if (I.selectOptions) I.selectOptions(s, opts); else for (const o of [...s.options]) o.selected = opts.includes(o);
  send(s, Ctors.InputEvent, 'input', { cancelable: false }); send(s, Ev, 'change', { cancelable: false, composed: false });
};
const fill = (el, text) => {
  if (!editable(el)) { const c = labelled(el); if (c) el = c; }
  needEnabled(el); text = String(text); const t = tag(el), ty = inputType(el);
  if (t === 'select') { selectValues(el, [text]); return; }
  if (t === 'input' && !isTextField(el)) throw new ErrorCtor('Input of type "' + ty + '" cannot be filled');
  if (!editable(el)) throw new ErrorCtor('Element ' + describe(el) + ' is not an <input>, <textarea>, <select> or contenteditable element');
  if (isTextField(el) && readOnly(el)) throw new ErrorCtor('Element ' + describe(el) + ' is read-only');
  if (active() !== el) { if (FOCUSABLE(el)) moveFocus(el); }
  if (!connected(el)) throw new ErrorCtor('Element was removed from the page while it was being filled');
  selectAll(el);
  if (!isTextField(el)) { const h = editHost(el); if (text) insertHost(h, text); else if (h.firstChild) deleteHost(h, true); return; }
  if (ty === 'number' && text !== '' && !Number.isFinite(+text)) throw new ErrorCtor('Cannot type text into a number input');
  if (t === 'input') text = text.replace(/[\r\n]+/g, '');
  if (!inputEv(el, 'beforeinput', text ? 'insertText' : 'deleteContentBackward', text || null)) return;
  const before = valueOf(el); if (!dirty.has(el)) markDirty(el);
  setNative(el, PICKER.test(ty) ? text.trim() : text);
  if (PICKER.test(ty) && text.trim() && (valueOf(el) === '' || ty === 'color' && valueOf(el) !== text.trim().toLowerCase())) { setNative(el, before); throw new ErrorCtor('Malformed value for input of type "' + ty + '"'); }
  caretEnd(el); inputEv(el, 'input', text ? 'insertText' : 'deleteContentBackward', text || null); commit(el);
};
// `each` hears of every character before it is pressed
const typeText = (el, text, each) => {
  if (el) { if (!editable(el)) { const c = labelled(el); if (c) el = c; } needEnabled(el); if (active() !== el) { focusFrom(el); if (isTextField(el)) caretEnd(el); } }
  for (const ch of String(text).replace(/\r\n?/g, '\n')) { if (each) each(ch); if (ch === '\n') press('Enter', 'Enter', '\r', 0); else if (ch === '\t') press('Tab', 'Tab', '', 0); else press(ch, codeOf(ch), ch, /^[A-Z~!@#$%^&*()_+{}|:"<>?]$/.test(ch) ? 8 : 0); }
};
// The options that these values or labels name
const optionsFor = (el, values) => {
  const os = [...el.options], found = []; values = (Array.isArray(values) ? values : [values]).map(String);
  for (const v of values) {
    const o = os.find(o => o.value === v) || os.find(o => o.label === v || o.text === v.trim());
    if (!o) throw new ErrorCtor('No option matches "' + v + '" in ' + describe(el));
    if (isDisabled(o)) throw new ErrorCtor('Option "' + v + '" is disabled'); found.push(o);
  }
  if (!el.multiple && found.some(o => o !== found[0])) throw new ErrorCtor(describe(el) + ' takes one option, and ' + found.length + ' were given');
  const picked = el.multiple ? found : found.slice(0, 1);
  if (!el.multiple && !picked.length) throw new ErrorCtor('No option was given');
  return picked;
};
const selectValues = (el, values) => {
  if (tag(el) !== 'select') { const c = labelled(el); if (c && tag(c) === 'select') el = c; else throw new ErrorCtor('Element ' + describe(el) + ' is not a <select> element'); }
  needEnabled(el); const os = [...el.options], picked = optionsFor(el, values);
  moveFocus(el); pickOptions(el, picked);
  return os.filter(o => o.selected).map(o => o.value);
};
const check = (el, want) => {
  if (!(tag(el) === 'input' && /^(checkbox|radio)$/.test(inputType(el)))) { const c = labelled(el); if (c && tag(c) === 'input') el = c; }
  const ty = inputType(el), aria = attr(el, 'aria-checked'), native = tag(el) === 'input' && /^(checkbox|radio)$/.test(ty);
  if (!native && aria === null) throw new ErrorCtor('Element ' + describe(el) + ' is not a checkbox or radio button');
  const state = () => native ? !!el.checked : attr(el, 'aria-checked') === 'true';
  needEnabled(el); if (state() === want) return;
  if (ty === 'radio' && !want) throw new ErrorCtor('Cannot uncheck a radio button; check another one in its group instead');
  const r = clickEl(el); if (r.why || r.cover) throw new ErrorCtor(r.name + (r.why ? ' ' + r.why : ' is covered by ' + r.cover));
  if (connected(el) && state() !== want) throw new ErrorCtor('Clicking ' + describe(el) + ' did not change its state');
};

// ---- what the DOM does not show: listeners and form values ----
const ACT = /^(click|dblclick|mousedown|mouseup|pointerdown|pointerup|touchstart|touchend|keydown|keyup|keypress)$/, ACTS = ['click', 'dblclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'touchstart', 'touchend', 'keydown', 'keyup', 'keypress'];
const plain = (o, k) => { const d = gopd(o, k); return d && d.value; }; // never runs a getter of the page
const live = onlyFields => {
  const found = new Map(), add = (n, type) => { let s = found.get(n); if (!s) found.set(n, s = new Set()); s.add(type); };
  // A framework often has one listener on a container or the document, and keeps the real handlers on the elements.
  const look = (t, id) => {
    let shared = false; const passed = new Map(); // type -> listeners that only pass events on to other elements
    for (const k of ownKeys(t)) {
      if (typeof k === 'symbol') { if (symToString(k) === 'Symbol(events)' && isObj(plain(t, k))) for (const e of ownKeys(plain(t, k))) if (typeof e === 'string' && ACT.test(e)) add(id, e); continue; } // Svelte
      if (k.startsWith('_reactListening')) shared = true;
      else if (k.startsWith('__reactProps$') || k.startsWith('__reactEventHandlers$')) { const p = plain(t, k); if (isObj(p)) for (const e of ownKeys(p)) { const m = typeof e === 'string' && /^on([A-Z]\w*?)(?:Capture)?$/.exec(e); if (m && typeof plain(p, e) === 'function') { const n = m[1] === 'DoubleClick' ? 'dblclick' : m[1].toLowerCase(); if (ACT.test(n)) add(id, n); } } }
      else if (k.startsWith('$$') || k.startsWith('__')) { const e = k.slice(2); if (ACT.test(e) && plain(t, k)) add(id, e); } // Solid, older Svelte
      else if (/^jQuery\d+$/.test(k)) {
        const ev = isObj(plain(t, k)) ? plain(plain(t, k), 'events') : null; if (!isObj(ev)) continue;
        for (const type of ACTS) {
          const l = plain(ev, type); if (!isArray(l)) continue; let own = false;
          for (const h of l) { const sel = isObj(h) && plain(h, 'selector'); if (!sel) { own = true; continue; } try { for (const n of op.queryAll(id < 0 ? 0 : id, StringCtor(sel))) add(n, type); } catch {} } // selectors only jQuery knows
          if (!own) passed.set(type, 1);
        }
      }
    }
    if (id < 0 || shared) return;
    for (const type of ACTS) { const top = I.listenersFor(doc(), type); if (I.listenersFor(t, type).filter(cb => cb === null || !top.includes(cb)).length > (passed.get(type) || 0)) add(id, type); }
  };
  if (!onlyFields) { look(G, -1); look(doc(), -1); }
  if (!onlyFields) I.wrappers.forEach((w, id) => { if (w && id > 0 && op.nodeType(id) === 1 && op.isConnected(id)) look(w, id); });
  const fields = [];
  for (const n of op.queryDeep('input,textarea,select,option')) {
    const el = wrap(n), t = tag(el), ty = inputType(el);
    if (t === 'option') { fields.push([n, '', '', !!el.selected]); continue; }
    if (t === 'select') { const o = [...el.options].filter(o => o.selected); fields.push([n, o.length ? o[0].value : '', o.map(o => o.text).join(', '), null]); continue; }
    const tick = ty === 'checkbox' || ty === 'radio', secret = ty === 'password' || ty === 'file' || ty === 'hidden', v = secret ? '' : valueOf(el);
    fields.push([n, v, tick || /^(submit|button|reset|image)$/.test(ty) ? '' : v, tick ? !!el.checked : null]);
  }
  return { listeners: [...found].map(([n, s]) => [n, [...s].join(' ')]), fields };
};
// ---- checked input: what the fields hold afterwards. field_check.rs asks again after the page had time to react ----
// Made on first use, so that other pages do not carry it.
const Watcher = G.MutationObserver;
let inputChecks = null;
const makeInputChecks = () => {
const hidden = new WeakSet(); // fields that got a secret, or were a password field once: their text is never told
let current = null, checks = 0; const kept = []; // the last checks: a later field of a form can change an earlier one
const TICK = /^(checkbox|radio)$/;
const nameOf = el => { const id = attr(el, 'id'), n = attr(el, 'name'), c = attr(el, 'class'); return '<' + tag(el) + (id ? '#' + id.slice(0, 80) : n ? ' name="' + n.slice(0, 80) + '"' : c ? dotted(c).slice(0, 80) : '') + '>'; };
const fieldOf = el => !el ? null : isTextField(el) ? el : editHost(el);
const isTick = el => TICK.test(inputType(el)) || attr(el, 'aria-checked') !== null;
const isPrivate = el => hidden.has(el) || inputType(el) === 'password' || tag(el) === 'input' && /passw|pwd|passcode|passphrase|one-time-code/i.test([attr(el, 'id'), attr(el, 'name'), attr(el, 'autocomplete')].join(' '));
const holding = el => isTextField(el) ? valueOf(el) : tag(el) === 'select' ? [...el.options].filter(o => o.selected).map(o => o.value).join(', ') : isTick(el) ? (tag(el) === 'input' ? el.checked : attr(el, 'aria-checked') === 'true') ? 'checked' : 'not checked' : op.textContent(idOf(el)).replace(/\u00a0/g, ' ').replace(/[\u200b\ufeff]/g, '');
const packed = s => s.replace(/\s+/g, ''), times = (s, x) => x ? s.split(x).length - 1 : 0, count = s => [...s].length;
const endWatch = () => { if (current && current.watcher) { current.watcher.disconnect(); current.watcher = null; I.hooksChanged(); } };
// An editor may take the text out of its hidden field and draw it elsewhere, so changes of the page are kept while keys are sent.
const startCheck = (el, secret) => {
  if (el && inputType(el) === 'password') hidden.add(el); // pages with an eye button make it a text field later
  endWatch(); current = { no: ++checks, secret, parts: [], lost: '', nobody: '', from: active(), records: [], watcher: null }; const c = current;
  c.watcher = new Watcher(l => { for (const r of l) if (c.records.length < 1000) c.records.push(r); });
  const look = n => c.watcher.observe(wrap(n), { childList: true, characterData: true, characterDataOldValue: true, subtree: true });
  look(0); if (el) { const inner = op.shadow(idOf(el)); if (inner >= 0) look(inner); for (let r = rootOf(el); r > 0; r = rootOf(wrap(op.shadowHost(r)))) look(r); }
  return c;
};
const addPart = (c, el) => {
  if (c.secret || inputType(el) === 'password') hidden.add(el);
  const before = holding(el), sel = isTextField(el) && SELECTABLE.test(inputType(el)), p = { el, name: nameOf(el), before, a: sel ? el.selectionStart ?? before.length : before.length, b: sel ? el.selectionEnd ?? before.length : before.length, typed: '', want: null };
  c.parts.push(p); return p;
};
const noteKey = (c, ch) => {
  const a = active(), el = fieldOf(a);
  // The space key turns a box over
  if (!el && ch === ' ' && a && isTick(a)) { const p = c.parts.find(p => p.el === a) || addPart(c, a); p.want = holding(a) === 'checked' ? 'not checked' : 'checked'; return; }
  if (!el) { if (ch !== '\t' && ch !== '\n') { c.lost += ch; c.nobody = nameOf(a || doc().body || doc().documentElement); } return; }
  const last = c.parts[c.parts.length - 1], p = last && last.el === el ? last : addPart(c, el); if (ch === '\n' && p.typed && holding(el) !== p.before) p.taken = true; // Enter may send the text away
  if (ch !== '\t' && (ch !== '\n' || !isTextField(el) || tag(el) === 'textarea')) p.typed += ch;
};
// Where the text went when no field took it: the innermost element that got it, by the changes of the page
const elsewhere = c => {
  const text = packed(c.parts.map(p => p.want ?? p.typed).join('') + c.lost); if (!text) return null; const shown = c.secret || c.parts.some(p => isPrivate(p.el)) ? '' : c.parts.map(p => p.want ?? p.typed).join('') + c.lost;
  let left = 2e6; // characters: a page can draw itself anew for every key
  const has = s => { left -= s.length; return packed(s).includes(text); }, textOf = l => { let s = ''; for (const n of l) s += op.textContent(idOf(n)); return s; };
  for (const r of c.records) {
    if (left < 0) break;
    const data = r.type === 'characterData', at = data ? wrap(op.parent(idOf(r.target))) : r.target;
    if (at && at.nodeType === 1 && has(data ? r.target.data : textOf(r.addedNodes)) && !has(data ? r.oldValue || '' : textOf(r.removedNodes)) && !c.parts.some(p => op.contains(idOf(p.el), idOf(at)))) return [nameOf(at), shown];
  }
  return null;
};
// Phone, card and date fields put separators between the digits. Only added ones are fine: a digit, dot or sign that is new, gone or elsewhere is another value.
const forDigits = el => tag(el) === 'input' && (attr(el, 'type') || '').toLowerCase() === 'tel' || /^(numeric|tel)$/i.test(attr(el, 'inputmode') || '') || /(^|\s)(tel(-[a-z-]+)?|cc-number)\s*$/i.test(attr(el, 'autocomplete') || '');
const onlySpaced = (now, want) => {
  if (!/^\+?[\d\s()\/-]*\d[\d\s()\/-]*$/.test(want) || /^\s*-/.test(now)) return false;
  let i = 0; for (const c of now) { if (c === want[i]) i++; else if (!/[\s()\/-]/.test(c)) return false; } return i === want.length;
};
const checkResult = no => current && current.no === no ? resultOf(current) : null;
const resultOf = c => {
  if (c.watcher) for (const r of c.watcher.takeRecords()) c.records.push(r);
  const parts = c.parts.filter(p => p.typed || p.want !== null).map(p => {
    // A page can put a new field in the place of the old one
    let el = p.el; if (!connected(el)) { const l = op.queryDeep(tag(el)).map(wrap).filter(e => nameOf(e) === p.name); if (l.length === 1) { if (hidden.has(el)) hidden.add(l[0]); el = l[0]; } }
    const now = holding(el), rich = !isTextField(el) && tag(el) !== 'select' && !isTick(el), secret = isPrivate(el) || isPrivate(p.el), want = p.want ?? (rich ? p.typed : p.before.slice(0, p.a) + p.typed + p.before.slice(p.b));
    const spaced = isTextField(el) && now !== want && forDigits(el) && onlySpaced(now, want);
    const matches = !rich ? now === want || spaced : p.want !== null ? packed(now) === packed(want) : times(packed(now), packed(want)) > times(packed(p.before), packed(want)) || !packed(want) && now !== p.before, max = attr(el, 'maxlength');
    const sent = !!p.taken && now === p.before;
    return { field: p.name, changed: now !== p.before || sent, sent, matches, spaced, gone: !connected(el), tick: isTick(el), rich, secret, value: secret ? null : now, want: secret ? null : want, length: count(now), wanted: count(want), typed: count(p.typed), max: !matches && max !== null && now.length >= +max ? +max : null };
  });
  const a = active(), found = parts.some(p => p.changed) ? null : elsewhere(c);
  return { no: c.no, parts, lost: count(c.lost), nobody: c.nobody, elsewhere: found, moved: a && a !== c.from ? nameOf(a) : null, stirred: c.records.length > 0 };
};
// In the order of the list, as `holding` tells it
const optionText = (el, values) => { const l = optionsFor(el, values); return [...el.options].filter(o => l.includes(o)).map(o => o.value).join(', '); };
const checked = {
  type: (id, text, secret) => {
    let el = id === null || id === undefined || id < 0 ? null : need(id);
    if (el && !editable(el)) { const l = labelled(el); if (l) el = l; }
    if (el) { needEnabled(el); if (!editable(el) && !chain(el).some(FOCUSABLE) && !pageBox(el)) throw new ErrorCtor('Element ' + describe(el) + ' is not a field and cannot get the focus'); }
    const f = fieldOf(el || active()); if (f && isTextField(f) && readOnly(f)) throw new ErrorCtor('Element ' + describe(f) + ' is read-only');
    const c = startCheck(el || active(), secret); typeText(el, text, ch => noteKey(c, ch)); return checkResult(c.no);
  },
  fill: (id, value, secret) => {
    let el = need(id); if (!editable(el)) { const l = labelled(el); if (l) el = l; }
    const c = startCheck(el, secret), p = addPart(c, el), t = inputType(el), text = String(value);
    p.want = tag(el) === 'input' ? PICKER.test(t) ? text.trim() : text.replace(/[\r\n]+/g, '') : text.replace(/\r\n?/g, '\n'); if (t === 'color') p.want = p.want.toLowerCase();
    if (tag(el) === 'select') p.want = optionText(el, [text]); fill(el, value); return checkResult(c.no);
  },
  choose: (id, values, secret) => {
    let el = need(id); if (tag(el) !== 'select') { const l = labelled(el); if (l) el = l; }
    const c = startCheck(el, secret), p = addPart(c, el); if (tag(el) === 'select') p.want = optionText(el, values); selectValues(el, values); return checkResult(c.no);
  },
  tick: (id, on) => {
    let el = need(id); if (!isTick(el)) { const l = labelled(el); if (l) el = l; }
    const c = startCheck(el, false), p = addPart(c, el); p.want = on ? 'checked' : 'not checked'; check(el, on); return checkResult(c.no);
  },
};
return {
  run: (id, kind, value, secret) => { try { return checked[kind](id, value, !!secret); } catch (e) { endWatch(); if (secret && value !== '') for (const v of [value].flat()) e.message = e.message.split(v).join('...'); throw e; } },
  result: no => { const r = checkResult(no); endWatch(); if (r) { current.records = []; kept.push(current); if (kept.length > 100) kept.shift(); } current = null; return r; },
  again: no => { const c = kept.find(c => c.no === no); return c ? resultOf(c) : null; },
};
};
// For the outline and the picture: [id, value, checked, disabled, text of the chosen option] of every field. A password comes as dots.
const fields = () => op.queryDeep('input,textarea,select').map(n => {
  const el = wrap(n), t = tag(el), o = t === 'select' ? [...el.options].find(o => o.selected) : null, v = t === 'select' ? String(el.value ?? '') : valueOf(el);
  return [n, inputType(el) === 'password' ? '\u2022'.repeat([...v].length) : v, !!el.checked, isDisabled(el), o ? o.text : ''];
});
// ---- scrolling to a position ----
const canScroll = (el, x, y) => { const n = idOf(el), ok = p => /^(auto|scroll|hidden)$/.test(op.computed(n, p)); return x && ok('overflow-x') && el.scrollWidth > el.clientWidth || y && ok('overflow-y') && el.scrollHeight > el.clientHeight; };
const scrollNode = (id, x, y) => {
  let el = id < 0 ? null : need(id); const show = el && x === null && y === null;
  if (show) el.scrollIntoView({ block: 'center' });
  while (el && !pageBox(el) && !canScroll(el, show || x !== null, show || y !== null)) el = wrap(upFrom(idOf(el)));
  if (el && !pageBox(el) && el.nodeType === 1) { if (!show) el.scrollTo({ left: x ?? el.scrollLeft, top: y ?? el.scrollTop }); return [el.scrollLeft, el.scrollTop, idOf(el)]; }
  if (!show) { const s = scrollPos(); scrollTo(x ?? s[0], y ?? s[1]); }
  return [...scrollPos(), null];
};

// Content box of an iframe in window coordinates: x, y, width, height
const frameBox = id => {
  const r = op.windowRect(id), px = k => parseFloat(op.computed(id, k)) || 0, side = k => px('border-' + k + '-width') + px('padding-' + k), l = side('left'), t = side('top');
  return [r[0] + l, r[1] + t, Math.max(0, r[2] - l - side('right')), Math.max(0, r[3] - t - side('bottom'))];
};
// The keyboard goes to a child frame: its iframe becomes the active element. As in browsers it gets no focus event.
hooks.frameFocus = id => { const a = active(); if (a) { if (idOf(a) === id) return; commit(a); I.focusElement(null); } if (I.page.active < 0) I.setActive(wrap(id)); };
// What the mouse cannot get to, for the answer
const notReached = (e, r) => r.why ? { name: title(e), why: r.why } : { name: title(e), cover: title(layerOf(r.cover, e), true), modal: isDialogOver(r.cover) };
const actions = {
  __proto__: null, live, fields, scrollNode,
  click: (id, x, y, button, count) => clickEl(id === null || id === undefined || id < 0 ? null : need(id), x, y, btn(button), count || 1),
  hover: id => { const el = need(id), r = reach(el); if (!r.t) return notReached(el, r); moveTo(r.t, r.x, r.y); return { x: r.x, y: r.y }; },
  fill: (id, s) => fill(need(id), s),
  checked: (id, kind, value, secret) => (inputChecks ??= makeInputChecks()).run(id, kind, value, secret),
  checkedResult: no => inputChecks && inputChecks.result(no), checkedAgain: no => inputChecks && inputChecks.again(no),
  type: (id, s) => typeText(id === null || id === undefined || id < 0 ? null : need(id), s),
  press: (id, key, code, text, m) => { if (id !== null && id !== undefined && id >= 0) actions.toKey(id); press(String(key), code, text, m | 0); },
  toKey: id => { const el = needEnabled(need(id)); if (active() !== el) { focusFrom(el); if (isTextField(el)) caretEnd(el); } },
  // What a key can change in the element with the focus; only compared, never told
  keyState: () => { const a = active(); if (!a) return ''; const f = isTextField(a), h = f ? null : editHost(a); return JSON.stringify([idOf(a), f ? valueOf(a) : h ? op.textContent(idOf(h)) : '', f && SELECTABLE.test(inputType(a)) ? [a.selectionStart, a.selectionEnd] : 0, !!a.checked, tag(a) === 'select' ? a.selectedIndex : -1]); },
  keyEvent: (kind, key, code, text, m, again) => {
    m |= 0; repeat = !!again; key = String(key ?? '');
    switch (String(kind).toLowerCase()) {
      case 'keydown': keyDown(key, code, text ?? '', m); return;
      case 'rawkeydown': keyDown(key, code, '', m); return;
      case 'keyup': keyUp(key, code, m); return;
      case 'char': case 'keypress': if (text || key) charInput(key || text, code, text || (key === 'Enter' ? '\r' : key), m); return;
      case 'inserttext': insertAt(keyTarget(), String(text ?? key)); return;
    }
    throw new ErrorCtor('Unknown key event: ' + kind);
  },
  dragEvent, mouse: (kind, x, y, button, count, m) => mouseEvent(kind, x, y, btn(button), count, m),
  select: (id, values) => selectValues(need(id), values),
  check: (id, on) => check(need(id), !!on),
  scroll: (dx, dy, quiet, id) => scrollBy(+dx || 0, +dy || 0, quiet, id),
  // for an element in a child frame: a point of it, and whether something in a frame further out covers its iframe there
  spot: id => { const r = reach(need(id)); return r.t ? [r.x, r.y] : null; }, coverOf: (id, x, y) => { const el = need(id), t = hit(x, y); return !t || within(el, t) ? null : title(layerOf(t, el), true); },
  // Both ends of a drag must be free; the one that is pressed is in the window afterwards.
  dragFrom: (id, to) => {
    const el = need(id), t = to === null ? null : need(to), no = notReached; needEnabled(el);
    if (t) { const r = reach(t); if (r.why || r.cover && !within(el, r.cover)) return no(t, r); } const r = reach(el); if (r.why || r.cover) return no(el, r);
    return { name: title(el), to: t && title(t), x: r.x, y: r.y, was: I.dragLib().state(el, t) };
  },
  dragTo: id => { const el = need(id), see = () => spots(el).find(inWindow); let p = see(); if (!p) { I.html.intoView(el, 'needed', 'needed'); p = see(); } if (p) return p;
    const r = reach(el); return r.why || !Number.isFinite(r.x) ? { name: title(el), why: r.why || 'is outside the window' } : [r.x, r.y, true]; }, // true: no area of its own, such as an empty list
  dragSeen: (was, id, to, ours) => I.dragLib().compare(was, wrap(id), to === null ? null : wrap(to), ours),
  position: id => posOf(wrap(id)), // of a box, or of the window for -1
  // for the frames around the one that gets the input, see input.rs
  frameBox: (id, show) => { if (show) I.html.intoView(need(id), 'needed', 'needed'); return frameBox(id); },
  into: (x, y) => { const el = hit(x, y); return el && /^i?frame$/.test(tag(el)) ? [idOf(el), frameBox(idOf(el))] : null; },
  frameOver: (id, x, y) => { const el = wrap(id); if (mouse.over !== el) moveTo(el, x, y); mouse.x = x; mouse.y = y; },
  leave: () => moveTo(null, mouse.x, mouse.y),
  focus: id => { const el = need(id); needEnabled(el); if (!FOCUSABLE(el)) throw new ErrorCtor('Element ' + describe(el) + ' cannot be focused'); moveFocus(el); },
  nodeAt: (x, y) => { const el = hit(x, y); return el ? idOf(el) : -1; },
};
hooks.files = (id, info, ...data) => {
  const el = need(id), about = jsonParse(info), fs = [];
  for (let i = 0; i < about.length; i++) fs[i] = I.diskFile(about[i][0], about[i][1], about[i][2], data[i]);
  I.setFiles(el, fs);
  send(el, Ev, 'input', { cancelable: false }); send(el, Ev, 'change', { cancelable: false, composed: false });
};
hooks.action = (name, args) => { const f = actions[name]; if (!f) throw new ErrorCtor('Unknown action: ' + name); const r = f(...(args || [])); return r === undefined ? null : r; };
