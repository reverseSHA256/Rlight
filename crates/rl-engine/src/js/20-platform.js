// Window level platform APIs. Body of function(rl, globalThis).
'use strict';
// The real functions: some classes are made while the page runs, and pages replace these (zone.js)
const { defineProperty, defineProperties, getOwnPropertyDescriptors, getOwnPropertyDescriptor, getOwnPropertyNames, hasOwn } = globalThis.Object, Real = { defineProperty, defineProperties, getOwnPropertyDescriptors, getOwnPropertyDescriptor, getOwnPropertyNames, hasOwn };
const { op, hooks } = rl;
const I = rl.i || (rl.i = {});
const EventTarget = I.EventTarget || globalThis.EventTarget;
const Event = I.Event || globalThis.Event;
const DOMException = I.DOMException || globalThis.DOMException;
const { Object, Array, Map, Set, WeakMap, WeakSet, Promise, Symbol, JSON, Math, Date, Number, String, Error, TypeError, RangeError,
  Uint8Array, ArrayBuffer, DataView, Reflect, Proxy, RegExp, isNaN, parseInt, encodeURIComponent, decodeURIComponent } = globalThis;
const G = globalThis;
const KEY = Symbol('internal');
const ex = (msg, name) => new DOMException(msg, name);
const illegal = k => { if (k !== KEY) throw new TypeError('Illegal constructor'); };
const need = (n, args, what) => { if (args.length < n) throw new TypeError(`Failed to execute '${what}': ${n} argument${n > 1 ? 's' : ''} required, but only ${args.length} present.`); };
const def = (o, k, value) => Real.defineProperty(o, k, { value, writable: true, enumerable: false, configurable: true });
const tag = (C, name) => Real.defineProperty(C.prototype, Symbol.toStringTag, { value: name || C.name, configurable: true });
// Interface objects are global, not enumerable. An earlier file may already own the name.
const expose = (...classes) => { for (const C of classes) { if (!Real.hasOwn(C.prototype, Symbol.toStringTag)) tag(C); def(G, C.name, C); } };
const has = name => name in G;

// ---- per page state, filled by init ----
let env = null, view = { w: 1280, h: 720, dpr: 1 }, cur = null, state = null, histLen = 1, histIdx = 0;
let scrollX = 0, scrollY = 0, windowName = '', timeOrigin = 0, lazy = Object.create(null);
const once = (key, make) => lazy[key] === undefined ? (lazy[key] = make()) : lazy[key];
const baseUrl = () => { const d = G.document; return (d && d.baseURI) || cur[0]; };

// ---- event handler attributes ----
const handlerStore = new WeakMap();
function eventHandlers(proto, names) {
  for (const type of names) {
    const attr = 'on' + type;
    if (Real.hasOwn(proto, attr)) continue;
    const get = { [attr]() { return handlerStore.get(proto === G ? G : this)?.[type]?.fn ?? null; } }[attr];
    const set = { [attr](fn) {
      const self = proto === G ? G : this;
      let all = handlerStore.get(self);
      if (!all) handlerStore.set(self, all = Object.create(null));
      if (fn === null || (typeof fn !== 'function' && typeof fn !== 'object')) fn = null;
      const old = all[type];
      if (old) { if (fn) { old.fn = fn; return; } self.removeEventListener(type, old.run); delete all[type]; return; }
      if (!fn) return;
      const slot = { fn, run(e) {
        const f = slot.fn;
        if (typeof f !== 'function') return;
        if (type === 'error' && self === G && e instanceof ErrorEvent) {
          if (f.call(self, e.message, e.filename, e.lineno, e.colno, e.error) === true) e.preventDefault();
          return;
        }
        const r = f.call(self, e);
        if (type === 'beforeunload') { if (r != null) { e.preventDefault(); } } else if (r === false) e.preventDefault();
      } };
      all[type] = slot;
      self.addEventListener(type, slot.run);
      if (self instanceof MessagePort && type === 'message') self.start();
    } }[attr];
    Real.defineProperty(proto, attr, { get, set, enumerable: true, configurable: true });
  }
}
const fire = (target, e) => I.fireEvent ? I.fireEvent(target, e) : target.dispatchEvent(e);
const trusted = (C, type, init) => I.makeEvent ? I.makeEvent(type, init, C) : new C(type, init);

// ---- event classes used here ----
const eventClass = (name, fields) => {
  const C = { [name]: class extends Event {
    #v;
    constructor(type, init = {}) { super(type, init); init = init ?? {}; const v = this.#v = {}; for (const k in fields) v[k] = init[k] === undefined ? (typeof fields[k] === 'function' ? fields[k]() : fields[k]) : init[k]; }
    static _get(o, k) { return o.#v[k]; }
  } }[name];
  const read = C._get; delete C._get;
  for (const k in fields) Real.defineProperty(C.prototype, k, { get: { [k]() { return read(this, k); } }[k], enumerable: true, configurable: true });
  tag(C, name);
  return C;
};
const pick = (name, fields) => { const C = I[name] || G[name] || eventClass(name, fields); if (!has(name)) def(G, name, C); return C; };
const ErrorEvent = pick('ErrorEvent', { message: '', filename: '', lineno: 0, colno: 0, error: null });
const PromiseRejectionEvent = pick('PromiseRejectionEvent', { promise: null, reason: undefined });
const MessageEvent = pick('MessageEvent', { data: null, origin: '', lastEventId: '', source: null, ports: () => Object.freeze([]) });
const PopStateEvent = pick('PopStateEvent', { state: null, hasUAVisualTransition: false });
const HashChangeEvent = pick('HashChangeEvent', { oldURL: '', newURL: '' });
pick('StorageEvent', { key: null, oldValue: null, newValue: null, url: '', storageArea: null });
pick('PageTransitionEvent', { persisted: false });
const IDBVersionChangeEvent = pick('IDBVersionChangeEvent', { oldVersion: 0, newVersion: null });

// ---- errors ----
const describe = e => {
  try { if (e instanceof Error || (e && typeof e === 'object' && 'message' in e && 'name' in e)) return e.name ? `${e.name}: ${e.message}` : String(e.message); return typeof e === 'object' && e ? inspect(e) : String(e); }
  catch { return 'unknown error'; }
};
let inError = false;
const hidden = { message: 'Script error.', filename: '', lineno: 0, colno: 0, error: null, cancelable: true }; // all that a page learns of a foreign script
function reportException(error, info, foreign) {
  foreign ||= op.mutedError(error); // V8 knows it only until somebody reads the stack
  let stack = '';
  try { stack = error && error.stack ? String(error.stack) : ''; } catch {}
  if (info?.lineno && !stack.includes(info.filename)) stack += `\n    at ${info.filename}:${info.lineno}:${info.colno}`; // broken code has no stack
  const text = 'Uncaught ' + short(describe(error)); stack = short(stack);
  const m = /(?:\(|at )((?:https?|file|about|data|blob):[^\s)]*):(\d+):(\d+)\)?/.exec(stack);
  let prevented = false;
  if (!inError) {
    inError = true;
    try {
      prevented = !fire(G, trusted(ErrorEvent, 'error', foreign ? hidden : { message: info?.message || text, filename: info?.filename || (m ? m[1] : cur ? cur[0] : ''), lineno: info?.lineno || (m ? +m[2] : 0), colno: info?.colno || (m ? +m[3] : 0), error, cancelable: true }));
    } catch {} finally { inError = false; }
  }
  if (!prevented) op.reportError(text, stack);
  return prevented;
}
I.reportException = reportException;
hooks.error = (e, foreign, filename, lineno, colno) => { reportException(e, filename ? { filename, lineno, colno } : null, foreign); };
hooks.unhandled = (reason, promise) => {
  let ok = true;
  if (!op.mutedError(reason)) try { ok = fire(G, trusted(PromiseRejectionEvent, 'unhandledrejection', { promise: promise ?? Promise.resolve(), reason, cancelable: true })); } catch {}
  if (ok) { let stack = ''; try { stack = reason && reason.stack ? String(reason.stack) : ''; } catch {} op.reportError('Uncaught (in promise) ' + describe(reason), stack); }
};
def(G, 'reportError', function reportError(e) { need(1, arguments, "reportError' on 'Window"); reportException(e); });

// ---- timers and tasks ----
const timers = new Map();
let nesting = 0;
function addTimer(fn, ms, args, repeat) {
  ms = Number(ms); if (!(ms > 0)) ms = 0; ms = Math.trunc(ms);
  if (ms > 2147483647) ms = 0;
  const depth = nesting + 1;
  if ((depth > 5 || repeat) && ms < 4) ms = depth > 5 ? 4 : Math.max(ms, 1);
  if (typeof fn !== 'function') { const code = String(fn); if (!op.cspAllows(2, -1, code)) return 0; fn = () => (0, G.eval)(code); }
  const id = op.timer(ms, repeat);
  timers.set(id, { fn, args, repeat, depth });
  return id;
}
function dropTimer(id) { id = Number(id); if (timers.has(id) && !timers.get(id).internal) { timers.delete(id); op.clearTimer(id); } }
// Run fn as a new task.
function task(fn) { const id = op.timer(0, false, true); timers.set(id, { fn, args: [], repeat: false, depth: 0, internal: true }); return id; }
I.task = task;
hooks.timer = id => {
  const t = timers.get(id);
  if (!t) return;
  if (t.repeat) t.depth++; else timers.delete(id);
  nesting = t.depth;
  try { Reflect.apply(t.fn, G, t.args); } catch (e) { reportException(e); } finally { nesting = 0; }
};
let frames = null, frameSeq = 0;
function runFrames() {
  const list = frames; frames = null;
  const now = performance.now();
  for (const [id, fn] of list) { if (!list.has(id)) continue; list.delete(id); try { fn.call(G, now); } catch (e) { reportException(e); } }
}
const fnArg = (f, where) => { if (typeof f !== 'function') throw new TypeError(`Failed to execute '${where}' on 'Window': parameter 1 is not of type 'Function'.`); };
const idle = new Set();
const windowFns = {
  setTimeout(handler, timeout, ...args) { need(1, arguments, "setTimeout' on 'Window"); return addTimer(handler, timeout, args, false); },
  setInterval(handler, timeout, ...args) { need(1, arguments, "setInterval' on 'Window"); return addTimer(handler, timeout, args, true); },
  clearTimeout(id) { dropTimer(id); },
  clearInterval(id) { dropTimer(id); },
  requestAnimationFrame(callback) {
    fnArg(callback, 'requestAnimationFrame');
    if (!frames) { frames = new Map(); const id = op.timer(16, false, true); timers.set(id, { fn: runFrames, args: [], repeat: false, depth: 0, internal: true }); }
    frames.set(++frameSeq, callback);
    return frameSeq;
  },
  cancelAnimationFrame(handle) { frames?.delete(Number(handle)); },
  requestIdleCallback(callback) {
    fnArg(callback, 'requestIdleCallback');
    const id = task(() => { idle.delete(id); const end = op.now() + 50; callback.call(G, new IdleDeadline(KEY, end)); });
    idle.add(id);
    return id;
  },
  cancelIdleCallback(handle) { handle = Number(handle); if (idle.delete(handle)) { timers.delete(handle); op.clearTimer(handle); } },
  queueMicrotask(callback) { fnArg(callback, 'queueMicrotask'); op.microtask(() => { try { callback(); } catch (e) { reportException(e); } }); },
  structuredClone(value, options) { need(1, arguments, "structuredClone' on 'Window"); return clone(value, options?.transfer, options?.transfer && new Map()); },
  btoa(data) { need(1, arguments, "btoa' on 'Window"); data = String(data); if (/[^\0-\xff]/.test(data)) throw ex("Failed to execute 'btoa' on 'Window': The string to be encoded contains characters outside of the Latin1 range.", 'InvalidCharacterError'); return op.btoa(data); },
  atob(data) {
    need(1, arguments, "atob' on 'Window");
    let s = String(data).replace(/[\t\n\f\r ]+/g, '');
    if (s.length % 4 === 0) s = s.replace(/==?$/, '');
    if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw ex("Failed to execute 'atob' on 'Window': The string to be decoded is not correctly encoded.", 'InvalidCharacterError');
    while (s.length % 4) s += '=';
    // Clear the unused low bits so strict decoders accept the input.
    if (s.endsWith('==')) { const a = B64.indexOf(s[s.length - 3]) & 0x30; s = s.slice(0, -3) + B64[a] + '=='; }
    else if (s.endsWith('=')) { const a = B64.indexOf(s[s.length - 2]) & 0x3c; s = s.slice(0, -2) + B64[a] + '='; }
    return op.atob(s);
  },
  alert(message = '') { op.dialog('alert', String(message), ''); },
  confirm(message = '') { const r = op.dialog('confirm', String(message), ''); return r !== null && r !== false; },
  prompt(message = '', def = '') { const r = op.dialog('prompt', String(message), String(def)); return r === null || r === false ? null : r === true ? String(def) : String(r); },
  print() { },
  open(url = '', target = '', features = '') {
    target = String(target) || '_blank';
    const full = String(url) === '' ? 'about:blank' : resolve(url, 'open');
    const to = /(^|[\s,])(noopener|noreferrer)([\s,=]|$)/i.test(String(features)) ? NEW : I.openIn(target, String(url) === '' ? null : full);
    if (to === NEW) { op.popup(full); return null; }
    return to === SELF ? G : I.callerWindow(to);
  },
  close() { }, stop() { }, focus() { }, blur() { },
  moveTo() { }, moveBy() { }, resizeTo() { }, resizeBy() { },
  scroll(x, y) { scrollArgs(x, y, false, arguments.length); },
  scrollTo(x, y) { scrollArgs(x, y, false, arguments.length); },
  scrollBy(x, y) { scrollArgs(x, y, true, arguments.length); },
  postMessage(message, targetOrigin, transfer) {
    need(1, arguments, "postMessage' on 'Window");
    if (targetOrigin && typeof targetOrigin === 'object') { transfer = targetOrigin.transfer; targetOrigin = targetOrigin.targetOrigin; }
    targetOrigin = targetOrigin === undefined ? '/' : String(targetOrigin);
    let send = true;
    if (targetOrigin !== '*' && targetOrigin !== '/') {
      const u = op.urlParse(targetOrigin, undefined);
      if (!u) throw ex(`Failed to execute 'postMessage' on 'Window': Invalid target origin '${targetOrigin}' in a call to 'postMessage'.`, 'SyntaxError');
      send = u[10] === cur[10];
    }
    const moved = transfer && new Map(), data = clone(message, transfer, moved), ports = portsOf(moved), from = op.frameCaller(), origin = from ? from[1] : cur[10];
    if (send && I.far !== undefined) { if (ports.length) throw ex("Failed to execute 'postMessage' on 'Window': Message ports cannot leave an isolated world.", 'DataCloneError'); I.far('message', I.packValue(data), origin, from ? from[0] : -1); return; }
    if (send) task(() => fire(G, trusted(MessageEvent, 'message', { data, origin, source: from ? I.callerWindow(from[0]) : G, ports })));
  },
};
// The frame a target name means, and where `url` opens (null = only look). Gives its number, SELF or NEW; NEW is left to the caller.
const SELF = I.SELF = -2, NEW = I.NEW = -1;
I.openIn = (target, url, o = {}) => {
  const to = op.frameNamed(target); if (url === null || to === NEW) return to;
  if (to === SELF) navigateTo(url, false, o); else op.frameGo(to, url, o.method || 'GET', o.body || null, o.contentType || '');
  return to;
};
const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
class IdleDeadline { #end; constructor(k, end) { illegal(k); this.#end = end; } timeRemaining() { return Math.max(0, this.#end - op.now()); } get didTimeout() { return false; } }
expose(IdleDeadline);

// ---- structured clone ----
// The new ports made by `clone`, in the order of the transfer list
const portsOf = moved => Object.freeze(moved ? [...moved.values()] : []);
const TypedArray = Object.getPrototypeOf(Uint8Array);
const viewTag = Real.getOwnPropertyDescriptor(TypedArray.prototype, Symbol.toStringTag).get;
const errorTypes = { Error, EvalError: G.EvalError, RangeError, ReferenceError: G.ReferenceError, SyntaxError: G.SyntaxError, TypeError, URIError: G.URIError };
const brand = v => Object.prototype.toString.call(v);
// `newPorts` (a Map) asks for the ports of `transfer` to be moved: it gets old port -> new port. Without it ports stay as they are.
// The value may come from a window of the same origin: there `instanceof` fails, so such objects go by their tag.
function clone(value, transfer, newPorts) {
  const list = transfer ? Array.from(transfer) : null, moved = list ? new Set(list) : null;
  if (moved) {
    if (moved.size !== list.length) throw ex('The transfer list contains the same object twice.', 'DataCloneError');
    list.forEach((t, k) => {
      if (isPort(t)) { if (portDead(t)) throw ex(`Port at index ${k} is already neutered.`, 'DataCloneError'); } else if (!isBuffer(t) && !hostTransfer(t)) throw ex(`Value at index ${k} does not have a transferable type.`, 'DataCloneError');
      else if (t.detached) throw ex(`ArrayBuffer at index ${k} is already detached.`, 'DataCloneError');
    });
  }
  const seen = new Map();
  const bad = v => { let s; try { s = typeof v === 'function' ? Function.prototype.toString.call(v) : typeof v === 'symbol' ? String(v) : '#<' + (v.constructor?.name || 'Object') + '>'; } catch { s = '#<Object>'; } return ex(`${s} could not be cloned.`, 'DataCloneError'); };
  const buffers = b => { let c = seen.get(b); if (!c) { c = moved && moved.has(b) && moveBuffer ? moveBuffer.call(b) : b instanceof ArrayBuffer ? b.slice(0) : op.deserialize(op.serialize(b)); seen.set(b, c); } return c; };
  const walk = v => {
    if (typeof v === 'function' || typeof v === 'symbol') throw bad(v);
    if (v === null || typeof v !== 'object') return v;
    if (seen.has(v)) return seen.get(v);
    let c;
    const keep = x => { seen.set(v, x); return x; };
    if (Array.isArray(v)) { c = keep(new Array(v.length)); for (const k of Object.keys(v)) c[k] = walk(v[k]); return c; }
    const proto = Object.getPrototypeOf(v);
    if (proto === Object.prototype || proto === null) { c = keep({}); for (const k of Object.keys(v)) c[k] = walk(v[k]); return c; }
    if (v instanceof Date) return keep(new Date(v.getTime()));
    if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
    if (v instanceof Map) { c = keep(new Map()); for (const [k, x] of [...v]) c.set(walk(k), walk(x)); return c; }
    if (v instanceof Set) { c = keep(new Set()); for (const x of [...v]) c.add(walk(x)); return c; }
    if (v instanceof ArrayBuffer) return buffers(v);
    if (G.SharedArrayBuffer && v instanceof G.SharedArrayBuffer) throw bad(v);
    if (ArrayBuffer.isView(v)) {
      const off = v.byteOffset, name = viewTag.call(v), len = name ? v.length : v.byteLength;
      const b = buffers(v.buffer);
      return keep(name ? new G[name](b, off, len) : new DataView(b, off, len));
    }
    if (v instanceof DOMException) return keep(ex(v.message, v.name));
    if (v instanceof Error) {
      const C = errorTypes[v.name] || Error; c = keep(Object.create(C.prototype));
      c = new C(v.message); seen.set(v, c);
      if (Real.hasOwn(v, 'cause')) c.cause = walk(v.cause);
      def(c, 'stack', String(v.stack ?? ''));
      return c;
    }
    if (isPort(v)) { if (moved && moved.has(v)) return newPorts ? portFor(v, newPorts) : v; throw ex('A MessagePort could not be cloned because it was not transferred.', 'DataCloneError'); }
    const t = brand(v);
    if (t === '[object Boolean]' || t === '[object Number]' || t === '[object String]' || t === '[object BigInt]') return keep(Object(v.valueOf()));
    if (I.isBlob?.(v)) return keep(v instanceof G.Blob ? v : t === '[object File]' ? I.makeFile(I.blobBytes(v), v.name, v.type, v.lastModified) : I.makeBlob(I.blobBytes(v), v.type)); // immutable
    if (t === '[object FileList]') return keep(v);
    if (t === '[object ArrayBuffer]') return buffers(v);
    if (/^\[object (Date|RegExp|Map|Set|Error)\]$/.test(t)) return keep(op.deserialize(op.serialize(v)));
    if (moved && moved.has(v)) return keep(v);
    if (t === '[object ImageData]') return keep(new G.ImageData(new G.Uint8ClampedArray(v.data), v.width, v.height));
    if (/^\[object DOM(Rect|Point|Matrix|Quad)(ReadOnly)?\]$/.test(t)) return keep(proto.constructor['from' + t.slice(8, -1).replace('ReadOnly', '').slice(3)] ? proto.constructor['from' + t.slice(11, -1).replace('ReadOnly', '')](v) : v);
    if (platformObjects.has(proto) || v instanceof EventTarget || v instanceof Event || v instanceof Promise || v instanceof WeakMap || v instanceof WeakSet || (G.WeakRef && v instanceof G.WeakRef)) throw bad(v);
    c = keep({}); for (const k of Object.keys(v)) c[k] = walk(v[k]); return c; // user class instance
  };
  const out = walk(value);
  if (moved) for (const t of moved) { if (isBuffer(t)) { if (moveBuffer && !seen.has(t)) moveBuffer.call(t); } else if (newPorts && isPort(t)) portFor(t, newPorts); }
  if (newPorts && newPorts.size > 1) { const l = list.filter(isPort).map(p => [p, newPorts.get(p)]); newPorts.clear(); for (const [k, v] of l) newPorts.set(k, v); }
  return out;
}
const moveBuffer = ArrayBuffer.prototype.transfer, isBuffer = t => brand(t) === '[object ArrayBuffer]';
const portFor = (p, m) => { let n = m.get(p); if (!n) m.set(p, n = takePort(p)); return n; };
const hostTransfer = t => /^\[object (ReadableStream|WritableStream|TransformStream|ImageBitmap|OffscreenCanvas)\]$/.test(brand(t));
const platformObjects = new WeakSet();
I.clone = clone;

// ---- console ----
function inspect(v, depth = 0, seen = new Set()) {
  try {
    switch (typeof v) {
      case 'string': return depth ? JSON.stringify(v) : v;
      case 'bigint': return v + 'n';
      case 'symbol': return v.toString();
      case 'function': return /^class\b/.test(Function.prototype.toString.call(v)) ? `[class ${v.name}]` : `[Function: ${v.name || 'anonymous'}]`;
      case 'object': break;
      default: return Object.is(v, -0) ? '-0' : String(v);
    }
    if (v === null) return 'null';
    if (seen.has(v)) return '[Circular]';
    if (v instanceof Error) return String(v.stack || `${v.name}: ${v.message}`);
    if (v instanceof DOMException) return `${v.name}: ${v.message}`;
    if (v instanceof Date) return isNaN(v) ? 'Invalid Date' : v.toISOString();
    if (v instanceof RegExp) return String(v);
    if (G.Node && v instanceof G.Node) return v.nodeType === 1 ? v.outerHTML.slice(0, 200) : v.nodeName;
    if (v instanceof Promise) return 'Promise {<' + (op.promiseInfo ? op.promiseInfo(v)[0] : 'pending') + '>}';
    const name = Object.getPrototypeOf(v)?.constructor?.name || '';
    if (depth > 2) return Array.isArray(v) ? `Array(${v.length})` : `[${name || 'Object'}]`;
    seen.add(v);
    let out;
    const sub = x => inspect(x, depth + 1, seen);
    if (Array.isArray(v) || (ArrayBuffer.isView(v) && !(v instanceof DataView))) {
      const items = Array.from(v.slice ? v.slice(0, 100) : v, sub); if (v.length > 100) items.push(`... ${v.length - 100} more`);
      out = (Array.isArray(v) ? '' : `${name}(${v.length}) `) + (items.length ? `[ ${items.join(', ')} ]` : '[]');
    } else if (v instanceof Map) out = `Map(${v.size}) {${[...v].slice(0, 100).map(([k, x]) => ` ${sub(k)} => ${sub(x)}`).join(',')} }`;
    else if (v instanceof Set) out = `Set(${v.size}) {${[...v].slice(0, 100).map(x => ' ' + sub(x)).join(',')} }`;
    else {
      const keys = Object.keys(v), show = keys.slice(0, 50).map(k => {
        const d = Real.getOwnPropertyDescriptor(v, k);
        return `${/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k)}: ${d && d.get ? '[Getter]' : sub(v[k])}`;
      });
      if (keys.length > 50) show.push('...');
      out = (name && name !== 'Object' ? name + ' ' : '') + (show.length ? `{ ${show.join(', ')} }` : '{}');
    }
    seen.delete(v);
    return out;
  } catch { return '[object]'; }
}
I.inspect = inspect;
// V8 would have to put a very long text in one piece for every look into it. The limit is `MAX` in text.rs.
const short = t => typeof t === 'string' && t.length > 2e8 ? op.textStart(t) : t;
function format(args) {
  if (typeof args[0] !== 'string' || args.length < 2 || !args[0].includes('%')) return args.map(a => inspect(a)).join(' ');
  let i = 1;
  const head = args[0].replace(/%([sdifoOc%])/g, (m, c) => {
    if (c === '%') return '%';
    if (i >= args.length) return m;
    const a = args[i++];
    if (c === 'c') return '';
    if (c === 's') return typeof a === 'object' ? inspect(a, 1) : String(a);
    if (c === 'd' || c === 'i') return typeof a === 'symbol' ? 'NaN' : String(parseInt(a, 10));
    if (c === 'f') return typeof a === 'symbol' ? 'NaN' : String(parseFloat(a));
    return inspect(a, 1);
  });
  return [head, ...args.slice(i).map(a => inspect(a))].join(' ');
}
const { stringify } = JSON, { parseFloat } = G;
function remoteArg(v) { // same shape as a CDP RemoteObject without objectId
  const type = typeof v;
  if (type === 'string' || type === 'boolean') return { type, value: short(v) };
  if (type === 'number') return Number.isFinite(v) && !Object.is(v, -0) ? { type, value: v, description: String(v) } : { type, unserializableValue: Object.is(v, -0) ? '-0' : String(v), description: String(v) };
  if (type === 'undefined') return { type };
  if (type === 'bigint') return { type, unserializableValue: v + 'n', description: v + 'n' };
  if (v === null) return { type: 'object', subtype: 'null', value: null };
  let className = 'Object';
  try { className = type === 'function' ? 'Function' : v.constructor?.name || 'Object'; } catch {}
  const o = { type, className, description: short(type === 'object' ? inspect(v, 1) : inspect(v)) };
  if (Array.isArray(v)) o.subtype = 'array'; else if (v instanceof Error) o.subtype = 'error'; else if (G.Node && v instanceof G.Node) o.subtype = 'node';
  return o;
}
let groupPad = '';
const counts = new Map(), clocks = new Map();
const log = (level, args, text = format(args = args.map(short))) => op.console(level, groupPad ? groupPad + text.replaceAll('\n', '\n' + groupPad) : text, stringify(args.map(remoteArg)));
const elapsed = l => { const t = clocks.get(l); return t === undefined ? null : `${l}: ${(op.now() - t).toFixed(3)} ms`; };
const console = Object.create({});
for (const [k, f] of Object.entries({
  debug(...a) { log('debug', a); }, log(...a) { log('log', a); }, info(...a) { log('info', a); },
  warn(...a) { log('warning', a); }, error(...a) { log('error', a); },
  dir(o) { log('dir', [o], inspect(o, 1)); }, dirxml(...a) { log('dirxml', a); },
  trace(...a) { log('trace', a, (a.length ? 'Trace: ' + format(a) : 'Trace') + '\n' + (new Error().stack || '').split('\n').slice(2).join('\n')); },
  assert(ok, ...a) { if (!ok) log('assert', a, 'Assertion failed' + (a.length ? ': ' + format(a) : '')); },
  clear() { groupPad = ''; op.console('clear', '', '[]'); },
  count(l = 'default') { l = String(l); const n = (counts.get(l) || 0) + 1; counts.set(l, n); log('count', [`${l}: ${n}`]); },
  countReset(l = 'default') { l = String(l); if (!counts.delete(l)) log('warning', [`Count for '${l}' does not exist`]); },
  group(...a) { if (a.length) log('startGroup', a); groupPad += '  '; },
  groupCollapsed(...a) { if (a.length) log('startGroupCollapsed', a); groupPad += '  '; },
  groupEnd() { groupPad = groupPad.slice(2); },
  table(data, columns) {
    if (data === null || typeof data !== 'object') return log('table', [data]);
    const rows = data instanceof Map ? [...data] : Object.entries(data), cols = [];
    if (columns) cols.push(...Array.from(columns, String));
    else for (const [, r] of rows) if (r && typeof r === 'object') for (const k of Object.keys(r)) if (!cols.includes(k)) cols.push(k);
    const val = rows.some(([, r]) => !r || typeof r !== 'object');
    const lines = [['(index)', ...cols, ...(val ? ['Value'] : [])], ...rows.map(([k, r]) => { const o = r && typeof r === 'object'; return [String(k), ...cols.map(c => o && c in r ? inspect(r[c], 1) : ''), ...(val ? [o ? '' : inspect(r, 1)] : [])]; })];
    const w = lines[0].map((_, i) => Math.max(...lines.map(l => l[i].length)));
    log('table', [data], lines.map(l => l.map((c, i) => c.padEnd(w[i])).join(' | ').trimEnd()).join('\n'));
  },
  time(l = 'default') { l = String(l); if (clocks.has(l)) log('warning', [`Timer '${l}' already exists`]); else clocks.set(l, op.now()); },
  timeLog(l = 'default', ...a) { l = String(l); const t = elapsed(l); if (t) log('log', [t, ...a]); else log('warning', [`Timer '${l}' does not exist`]); },
  timeEnd(l = 'default') { l = String(l); const t = elapsed(l); if (t) { clocks.delete(l); log('timeEnd', [t]); } else log('warning', [`Timer '${l}' does not exist`]); },
  timeStamp() { }, profile() { }, profileEnd() { },
})) Real.defineProperty(console, k, { value: f, writable: true, enumerable: true, configurable: true });
Real.defineProperty(console, Symbol.toStringTag, { value: 'console', configurable: true });
def(G, 'console', console);

// ---- URL ----
const wellFormed = s => { s = String(s); return s.isWellFormed() ? s : s.toWellFormed(); };
const formEnc = s => encodeURIComponent(s).replace(/%20|[!'()~]/g, c => c === '%20' ? '+' : '%' + c.charCodeAt(0).toString(16).toUpperCase());
function formDec(s) {
  if (s.includes('+')) s = s.replaceAll('+', ' ');
  if (!s.includes('%')) return s;
  try { return decodeURIComponent(s); } catch {}
  const src = op.utf8Encode(s), out = new Uint8Array(src.length); let n = 0;
  const hex = c => c >= 48 && c <= 57 ? c - 48 : (c |= 32) >= 97 && c <= 102 ? c - 87 : -1;
  for (let i = 0; i < src.length; i++) { let c = src[i]; if (c === 37 && i + 2 < src.length) { const a = hex(src[i + 1]), b = hex(src[i + 2]); if (a >= 0 && b >= 0) { c = a * 16 + b; i += 2; } } out[n++] = c; }
  return op.decode('utf-8', out.subarray(0, n), false, true);
}
const parseForm = s => { const l = []; for (const p of s.split('&')) { if (!p) continue; const i = p.indexOf('='); l.push(i < 0 ? [formDec(p), ''] : [formDec(p.slice(0, i)), formDec(p.slice(i + 1))]); } return l; };
let paramsOwner, paramsLoad;
const iterProto = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
function pairIterator(name, list, map) { // live iteration over a list getter
  let i = 0;
  return Object.create(Object.create(iterProto, { [Symbol.toStringTag]: { value: name + ' Iterator', configurable: true }, next: { value: function next() { const l = list(); return i < l.length ? { value: map(l[i++]), done: false } : { value: undefined, done: true }; }, enumerable: true, configurable: true, writable: true } }));
}
class URLSearchParams {
  #l = []; #url = null;
  static { paramsOwner = (p, u) => { p.#url = u; }; paramsLoad = (p, s) => { p.#l = parseForm(s); }; }
  constructor(init = '') {
    if (init !== null && (typeof init === 'object' || typeof init === 'function')) {
      const it = init[Symbol.iterator];
      if (it != null) {
        if (typeof it !== 'function') throw new TypeError("Failed to construct 'URLSearchParams': The object must have a callable @@iterator property.");
        for (const pair of init) { const p = pair !== null && typeof pair === 'object' ? [...pair] : null; if (!p || p.length !== 2) throw new TypeError("Failed to construct 'URLSearchParams': Sequence initializer must only contain pair elements"); this.#l.push([wellFormed(p[0]), wellFormed(p[1])]); }
      } else { const m = new Map(); for (const k of Reflect.ownKeys(init)) { const d = Real.getOwnPropertyDescriptor(init, k); if (d && d.enumerable) m.set(wellFormed(k), wellFormed(init[k])); } this.#l = [...m]; }
    } else { init = wellFormed(init); this.#l = parseForm(init[0] === '?' ? init.slice(1) : init); }
  }
  #sync() { if (this.#url) urlSearch(this.#url, this.toString()); }
  get size() { return this.#l.length; }
  append(name, value) { need(2, arguments, "append' on 'URLSearchParams"); this.#l.push([wellFormed(name), wellFormed(value)]); this.#sync(); }
  delete(name, value) { need(1, arguments, "delete' on 'URLSearchParams"); name = wellFormed(name); const v = value === undefined ? null : wellFormed(value); this.#l = this.#l.filter(p => p[0] !== name || (v !== null && p[1] !== v)); this.#sync(); }
  get(name) { need(1, arguments, "get' on 'URLSearchParams"); name = wellFormed(name); const p = this.#l.find(p => p[0] === name); return p ? p[1] : null; }
  getAll(name) { need(1, arguments, "getAll' on 'URLSearchParams"); name = wellFormed(name); return this.#l.filter(p => p[0] === name).map(p => p[1]); }
  has(name, value) { need(1, arguments, "has' on 'URLSearchParams"); name = wellFormed(name); const v = value === undefined ? null : wellFormed(value); return this.#l.some(p => p[0] === name && (v === null || p[1] === v)); }
  set(name, value) {
    need(2, arguments, "set' on 'URLSearchParams"); name = wellFormed(name); value = wellFormed(value);
    let found = false;
    this.#l = this.#l.filter(p => { if (p[0] !== name) return true; if (found) return false; found = true; p[1] = value; return true; });
    if (!found) this.#l.push([name, value]);
    this.#sync();
  }
  sort() { this.#l.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.#sync(); }
  forEach(callback, thisArg) { if (typeof callback !== 'function') throw new TypeError("Failed to execute 'forEach' on 'URLSearchParams': parameter 1 is not of type 'Function'."); for (let i = 0; i < this.#l.length; i++) callback.call(thisArg, this.#l[i][1], this.#l[i][0], this); }
  keys() { this.#l; return pairIterator('URLSearchParams', () => this.#l, p => p[0]); }
  values() { this.#l; return pairIterator('URLSearchParams', () => this.#l, p => p[1]); }
  entries() { this.#l; return pairIterator('URLSearchParams', () => this.#l, p => [p[0], p[1]]); }
  toString() { let s = ''; for (const p of this.#l) s += (s ? '&' : '') + formEnc(p[0]) + '=' + formEnc(p[1]); return s; }
}
def(URLSearchParams.prototype, Symbol.iterator, URLSearchParams.prototype.entries);
let urlSearch;
class URL {
  #u; #p = null;
  static { urlSearch = (u, q) => { u.#u = op.urlSet(u.#u[0], 'search', q) || u.#u; }; }
  constructor(url, base) {
    need(1, arguments, 'URL');
    const u = op.urlParse(wellFormed(url), base === undefined ? undefined : wellFormed(base));
    if (!u) throw new TypeError("Failed to construct 'URL': Invalid " + (base !== undefined && !op.urlParse(wellFormed(base), undefined) ? 'base URL' : 'URL'));
    this.#u = u;
  }
  static canParse(url, base) { need(1, arguments, "canParse' on 'URL"); return !!op.urlParse(wellFormed(url), base === undefined ? undefined : wellFormed(base)); }
  static parse(url, base) { need(1, arguments, "parse' on 'URL"); try { return new URL(url, base); } catch { return null; } }
  #set(part, v) { const u = op.urlSet(this.#u[0], part, wellFormed(v)); if (u) this.#u = u; }
  get href() { return this.#u[0]; }
  set href(v) { const u = op.urlParse(wellFormed(v), undefined); if (!u) throw new TypeError("Failed to set the 'href' property on 'URL': Invalid URL"); this.#u = u; if (this.#p) paramsLoad(this.#p, u[8].slice(1)); }
  get origin() { return this.#u[10]; }
  get protocol() { return this.#u[1]; } set protocol(v) { this.#set('protocol', v); }
  get username() { return this.#u[2]; } set username(v) { this.#set('username', v); }
  get password() { return this.#u[3]; } set password(v) { this.#set('password', v); }
  get host() { return this.#u[4]; } set host(v) { this.#set('host', v); }
  get hostname() { return this.#u[5]; } set hostname(v) { this.#set('hostname', v); }
  get port() { return this.#u[6]; } set port(v) { this.#set('port', v); }
  get pathname() { return this.#u[7]; } set pathname(v) { this.#set('pathname', v); }
  get search() { return this.#u[8]; } set search(v) { this.#set('search', v); if (this.#p) paramsLoad(this.#p, this.#u[8].slice(1)); }
  get hash() { return this.#u[9]; } set hash(v) { this.#set('hash', v); }
  get searchParams() { if (!this.#p) { this.#p = new URLSearchParams(); paramsLoad(this.#p, this.#u[8].slice(1)); paramsOwner(this.#p, this); } return this.#p; }
  toString() { return this.#u[0]; }
  toJSON() { return this.#u[0]; }
}
expose(URL, URLSearchParams);
def(G, 'webkitURL', URL);

// ---- URLPattern (names, wildcards, groups, regex groups) ----
I.lib('URLPattern', () => {
const PAT_KEYS = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash'];
function compilePattern(src, key, ignoreCase) {
  const sep = key === 'pathname' ? '/' : key === 'hostname' ? '.' : '', seg = sep ? `[^${sep === '.' ? '\\.' : sep}]+?` : '.+?';
  const esc = s => s.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&');
  const names = []; let anon = 0, i = 0, re = '';
  const fail = () => new TypeError(`Failed to construct 'URLPattern': Invalid ${key} pattern '${src}'.`);
  const mod = () => /[?*+]/.test(src[i] || '') ? src[i++] : '';
  const paren = () => { let d = 0; const s = i; for (; i < src.length; i++) { if (src[i] === '\\') { i++; continue; } if (src[i] === '(') d++; else if (src[i] === ')' && --d === 0) { i++; return src.slice(s + 1, i - 1); } } throw fail(); };
  const emit = (prefix, body, m, name) => {
    names.push(name);
    const p = esc(prefix);
    if (m === '?') return `(?:${p}(${body}))?`;
    if (m === '*' || m === '+') { const r = `(?:${p}((?:${body})(?:${p}(?:${body}))*))`; return m === '*' ? r + '?' : r; }
    return `${p}(${body})`;
  };
  const run = inGroup => {
    let out = '';
    while (i < src.length) {
      const c = src[i];
      if (c === '}') { if (!inGroup) throw fail(); return out; }
      if (c === '\\') { out += esc(src[i + 1] || ''); i += 2; continue; }
      if (c === '{') { i++; const inner = run(true); if (src[i] !== '}') throw fail(); i++; out += `(?:${inner})${mod()}`; continue; }
      let prefix = '';
      if (sep === '/' && c === '/' && !inGroup && /[:(*]/.test(src[i + 1] || '')) { prefix = '/'; i++; }
      const d = src[i];
      if (d === ':' && /[A-Za-z_$]/.test(src[i + 1] || '')) { const m = /^:([\w$]+)/.exec(src.slice(i)); i += m[0].length; const body = src[i] === '(' ? paren() : seg; out += emit(prefix, body, mod(), m[1]); }
      else if (d === '(') { const body = paren(); out += emit(prefix, body, mod(), String(anon++)); }
      else if (d === '*') { i++; out += emit(prefix, '.*', mod(), String(anon++)); }
      else { out += esc(prefix || d); if (!prefix) i++; }
    }
    if (inGroup) throw fail();
    return out;
  };
  re = run(false);
  try { return { re: new RegExp('^' + re + '$', ignoreCase ? 'ui' : 'u'), names }; } catch { throw fail(); }
}
function splitPattern(s) { // constructor string -> components
  const o = {}; let m = /^([^:/?#(){}]+(?:\{[^}]*\}\??)?|\*):(\/\/)?/.exec(s) || /^(http\{s\}\?):(\/\/)?/.exec(s), rest = s;
  if (m) { o.protocol = m[1]; rest = s.slice(m[0].length); if (m[2]) { const h = /^(?:\([^)]*\)|\{[^}]*\}|[^/?#])*/.exec(rest)[0]; rest = rest.slice(h.length); const p = /^(.*?)(?::(\d+|\*))?$/.exec(h); o.hostname = p[1]; o.port = p[2] ?? ''; } }
  const cut = (c, k) => { for (let d = 0, i = 0; i < rest.length; i++) { const x = rest[i]; if (x === '\\') { i++; continue; } if (x === '(' || x === '{') d++; else if (x === ')' || x === '}') d--; else if (x === c && !d && (c !== '?' || !/[)}*\w]/.test(rest[i - 1] || '') || !/:[\w$]+$|[)}*]$/.test(rest.slice(0, i)))) { o[k] = rest.slice(i + 1); rest = rest.slice(0, i); return; } } };
  cut('#', 'hash'); cut('?', 'search');
  if (rest) o.pathname = rest;
  if (o.hash !== undefined) o.search ??= ''; if (o.search !== undefined) o.pathname ??= m ? '/' : '*';
  return o;
}
class URLPattern {
  #c = {}; #src = {};
  constructor(input = {}, base, options) {
    if (base !== null && typeof base === 'object') { options = base; base = undefined; }
    let o = typeof input === 'object' && input ? { ...input } : splitPattern(String(input));
    if (base === undefined && o.baseURL !== undefined) base = o.baseURL;
    if (base !== undefined) {
      const b = op.urlParse(String(base), undefined); if (!b) throw new TypeError("Failed to construct 'URLPattern': Invalid base URL");
      const vals = { protocol: b[1].slice(0, -1), hostname: b[5], port: b[6], pathname: b[7], search: b[8].slice(1) };
      for (const k of ['protocol', 'hostname', 'port', 'pathname', 'search']) { if (o[k] !== undefined) { if (k === 'pathname' && !/^[/*{(:]/.test(o[k])) o[k] = b[7].replace(/[^/]*$/, '') + o[k]; break; } o[k] = vals[k]; }
      if (o.hostname !== undefined && o.port === undefined) o.port = '';
    } else if (typeof input !== 'object' && o.protocol === undefined) throw new TypeError("Failed to construct 'URLPattern': A base URL must be provided for a relative constructor string.");
    for (const k of PAT_KEYS) { let s = o[k] === undefined ? '*' : String(o[k]); if (k === 'protocol') s = s.replace(/:$/, ''); if (k === 'search') s = s.replace(/^\?/, ''); if (k === 'hash') s = s.replace(/^#/, ''); this.#src[k] = s; this.#c[k] = compilePattern(s, k, !!options?.ignoreCase); }
  }
  #run(input, base) {
    let v;
    if (input !== null && typeof input === 'object') { v = {}; for (const k of PAT_KEYS) v[k] = String(input[k] ?? ''); }
    else { const u = op.urlParse(String(input ?? ''), base === undefined ? undefined : String(base)); if (!u) return null; v = { protocol: u[1].slice(0, -1), username: u[2], password: u[3], hostname: u[5], port: u[6], pathname: u[7], search: u[8].slice(1), hash: u[9].slice(1) }; }
    const out = { inputs: base === undefined ? [input] : [input, base] };
    for (const k of PAT_KEYS) { const m = this.#c[k].re.exec(v[k]); if (!m) return null; const groups = {}; this.#c[k].names.forEach((n, i) => { groups[n] = m[i + 1]; }); out[k] = { input: v[k], groups }; }
    return out;
  }
  test(input = {}, base) { return this.#run(input, base) !== null; }
  exec(input = {}, base) { return this.#run(input, base); }
  get hasRegExpGroups() { return PAT_KEYS.some(k => /\((?!\?)/.test(this.#src[k])); }
  static { for (const k of PAT_KEYS) Real.defineProperty(this.prototype, k, { get: { [k]() { return this.#src[k]; } }[k], enumerable: true, configurable: true }); }
}

return { URLPattern };
});

// ---- encoding ----
const bytesOf = (b, what = 'BufferSource') => {
  if (b === undefined) return new Uint8Array(0);
  if (ArrayBuffer.isView(b)) return new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
  if (b instanceof ArrayBuffer || brand(b) === '[object ArrayBuffer]' || brand(b) === '[object SharedArrayBuffer]') return new Uint8Array(b);
  throw new TypeError(`The provided value is not of type '${what}'`);
};
class TextEncoder {
  get encoding() { return 'utf-8'; }
  encode(input = '') { return op.utf8Encode(wellFormed(input)); }
  encodeInto(source, destination) {
    need(2, arguments, "encodeInto' on 'TextEncoder");
    if (!(destination instanceof Uint8Array)) throw new TypeError("Failed to execute 'encodeInto' on 'TextEncoder': parameter 2 is not of type 'Uint8Array'.");
    source = wellFormed(source); let read = 0, written = 0;
    const all = op.utf8Encode(source);
    if (all.length <= destination.length) { destination.set(all); return { read: source.length, written: all.length }; }
    for (const ch of source) { const c = ch.codePointAt(0), n = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4; if (written + n > destination.length) break; written += n; read += ch.length; }
    destination.set(all.subarray(0, written));
    return { read, written };
  }
}
const cutPoint = (enc, b) => { // how many bytes can be decoded now
  const n = b.length;
  if (enc === 'utf-8') { for (let i = 1; i <= 3 && i <= n; i++) { const c = b[n - i]; if (c < 0x80) return n; if (c >= 0xc0) return (c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : 2) > i ? n - i : n; } return n; }
  if (enc.startsWith('utf-16')) { const e = n & ~1; if (e >= 2) { const hi = enc === 'utf-16le' ? b[e - 1] : b[e - 2]; if ((hi & 0xfc) === 0xd8) return e - 2; } return e; }
  if (/^(gb|big5|euc|shift_jis|iso-2022)/.test(enc)) { let i = n; while (i > 0 && b[i - 1] >= 0x30) i--; return i; }
  return n;
};
class TextDecoder {
  #enc; #fatal; #bom; #rest = null; #started = false;
  constructor(label = 'utf-8', options = {}) {
    const enc = op.encodingName(String(label).trim());
    if (!enc || enc.toLowerCase() === 'replacement') throw new RangeError(`Failed to construct 'TextDecoder': The encoding label provided ('${label}') is invalid.`);
    this.#enc = enc.toLowerCase(); this.#fatal = !!options?.fatal; this.#bom = !!options?.ignoreBOM;
  }
  get encoding() { return this.#enc; }
  get fatal() { return this.#fatal; }
  get ignoreBOM() { return this.#bom; }
  decode(input, options) {
    let b = bytesOf(input); const stream = !!options?.stream;
    if (this.#rest) { if (this.#rest.length) { const j = new Uint8Array(this.#rest.length + b.length); j.set(this.#rest); j.set(b, this.#rest.length); b = j; } this.#rest = null; }
    if (stream) { const cut = cutPoint(this.#enc, b); this.#rest = b.slice(cut); b = b.subarray(0, cut); }
    const keepBom = this.#bom || this.#started;
    if (stream) { if (b.length) this.#started = true; } else this.#started = false;
    if (!b.length) return '';
    try { return op.decode(this.#enc, b, this.#fatal, keepBom); }
    catch { this.#rest = null; this.#started = false; throw new TypeError("Failed to execute 'decode' on 'TextDecoder': The encoded data was not valid."); }
  }
}
class TextEncoderStream {
  #t; #hi = '';
  constructor() {
    this.#t = new G.TransformStream({
      transform: (chunk, c) => { let s = this.#hi + String(chunk); this.#hi = ''; const l = s.charCodeAt(s.length - 1); if (l >= 0xd800 && l < 0xdc00) { this.#hi = s.slice(-1); s = s.slice(0, -1); } if (s) c.enqueue(op.utf8Encode(wellFormed(s))); },
      flush: c => { if (this.#hi) c.enqueue(new Uint8Array([0xef, 0xbf, 0xbd])); },
    });
  }
  get encoding() { return 'utf-8'; } get readable() { return this.#t.readable; } get writable() { return this.#t.writable; }
}
class TextDecoderStream {
  #t; #d;
  constructor(label = 'utf-8', options = {}) {
    const d = this.#d = new TextDecoder(label, options);
    this.#t = new G.TransformStream({ transform(chunk, c) { const s = d.decode(chunk, { stream: true }); if (s) c.enqueue(s); }, flush(c) { const s = d.decode(); if (s) c.enqueue(s); } });
  }
  get encoding() { return this.#d.encoding; } get fatal() { return this.#d.fatal; } get ignoreBOM() { return this.#d.ignoreBOM; }
  get readable() { return this.#t.readable; } get writable() { return this.#t.writable; }
}
expose(TextEncoder, TextDecoder, TextEncoderStream, TextDecoderStream);

// ---- crypto ----
const unsupported = what => Promise.reject(ex(`${what} is not supported`, 'NotSupportedError'));
const webCrypto = I.lib('CryptoKey SubtleCrypto Crypto', () => {
const hashName = a => { const n = String(typeof a === 'object' && a ? a.name : a).toUpperCase(); if (!['SHA-1', 'SHA-256', 'SHA-384', 'SHA-512'].includes(n)) throw ex('Unrecognized algorithm name', 'NotSupportedError'); return n; };
const algName = a => String(typeof a === 'object' && a ? a.name : a).toUpperCase();
const keyBytes = new WeakMap();
class CryptoKey { #a; constructor(k, a) { illegal(k); this.#a = a; } get type() { return this.#a.type; } get extractable() { return this.#a.extractable; } get algorithm() { return this.#a.algorithm; } get usages() { return [...this.#a.usages]; } }
const b64url = b => { let s = ''; for (const c of b) s += String.fromCharCode(c); return op.btoa(s).replace(/=+$/, '').replaceAll('+', '-').replaceAll('/', '_'); };
const unb64url = s => { s = String(s).replaceAll('-', '+').replaceAll('_', '/'); const t = windowFns.atob(s); return Uint8Array.from(t, c => c.charCodeAt(0)); };
const macKey = (raw, alg, extractable, usages) => {
  usages = Array.from(usages || [], String);
  if (!usages.length || usages.some(u => u !== 'sign' && u !== 'verify')) throw ex('Cannot create a key using the specified key usages.', 'SyntaxError');
  if (!raw.length) throw ex('HMAC key data must not be empty', 'DataError');
  const k = new CryptoKey(KEY, { type: 'secret', extractable: !!extractable, algorithm: { name: 'HMAC', hash: { name: hashName(alg.hash) }, length: raw.length * 8 }, usages });
  keyBytes.set(k, raw); return k;
};
const useKey = (alg, key, usage) => { if (!(key instanceof CryptoKey)) throw new TypeError("parameter 2 is not of type 'CryptoKey'."); if (algName(alg) !== 'HMAC') throw ex(`Algorithm ${algName(alg)} is not supported`, 'NotSupportedError'); if (!key.usages.includes(usage)) throw ex(`key.usages does not permit this operation`, 'InvalidAccessError'); return keyBytes.get(key); };
const buf = u => u.buffer.byteLength === u.byteLength ? u.buffer : u.slice().buffer;
class SubtleCrypto {
  constructor(k) { illegal(k); }
  async digest(algorithm, data) { need(2, arguments, "digest' on 'SubtleCrypto"); return buf(op.digest(hashName(algorithm), bytesOf(data).slice())); }
  async importKey(format, data, alg, extractable, usages) {
    if (algName(alg) !== 'HMAC') throw ex(`Algorithm ${algName(alg)} is not supported`, 'NotSupportedError');
    if (format === 'raw') return macKey(bytesOf(data).slice(), alg, extractable, usages);
    if (format === 'jwk') { if (data?.kty !== 'oct') throw ex('The JWK "kty" member was not "oct"', 'DataError'); return macKey(unb64url(data.k), alg, extractable, usages); }
    throw ex(`Key format ${format} is not supported`, 'NotSupportedError');
  }
  async generateKey(alg, extractable, usages) {
    if (algName(alg) !== 'HMAC') throw ex(`Algorithm ${algName(alg)} is not supported`, 'NotSupportedError');
    const h = hashName(alg.hash), raw = new Uint8Array(alg.length ? Math.ceil(alg.length / 8) : h === 'SHA-1' || h === 'SHA-256' ? 64 : 128); op.random(raw); return macKey(raw, alg, extractable, usages);
  }
  async exportKey(format, key) {
    if (!key.extractable) throw ex('key is not extractable', 'InvalidAccessError');
    const raw = keyBytes.get(key);
    if (format === 'raw') return raw.slice().buffer;
    if (format === 'jwk') return { kty: 'oct', k: b64url(raw), alg: 'HS' + key.algorithm.hash.name.slice(4), key_ops: key.usages, ext: true };
    throw ex(`Key format ${format} is not supported`, 'NotSupportedError');
  }
  async sign(alg, key, data) { const raw = useKey(alg, key, 'sign'); return buf(op.hmac(key.algorithm.hash.name, raw, bytesOf(data).slice())); }
  async verify(alg, key, signature, data) {
    const mac = op.hmac(key.algorithm.hash.name, useKey(alg, key, 'verify'), bytesOf(data).slice()), s = bytesOf(signature);
    let d = mac.length ^ s.length; for (let i = 0; i < mac.length; i++) d |= mac[i] ^ (s[i] ?? 0); return d === 0;
  }
  encrypt(alg) { return unsupported('encrypt with ' + algName(alg)); }
  decrypt(alg) { return unsupported('decrypt with ' + algName(alg)); }
  deriveBits(alg) { return unsupported('deriveBits with ' + algName(alg)); }
  deriveKey(alg) { return unsupported('deriveKey with ' + algName(alg)); }
  wrapKey() { return unsupported('wrapKey'); }
  unwrapKey() { return unsupported('unwrapKey'); }
}
class Crypto {
  constructor(k) { illegal(k); }
  get subtle() { return once('subtle', () => new SubtleCrypto(KEY)); }
  getRandomValues(array) {
    if (!ArrayBuffer.isView(array) || !/^(Big)?(Ui|I)nt\d+(Clamped)?Array$/.test(viewTag.call(array) || '')) throw ex("Failed to execute 'getRandomValues' on 'Crypto': The provided ArrayBufferView is not an integer array type.", 'TypeMismatchError');
    if (array.byteLength > 65536) throw ex(`Failed to execute 'getRandomValues' on 'Crypto': The ArrayBufferView's byte length (${array.byteLength}) exceeds the number of bytes of entropy available via this API (65536).`, 'QuotaExceededError');
    if (array.byteLength) op.random(new Uint8Array(array.buffer, array.byteOffset, array.byteLength));
    return array;
  }
  randomUUID() {
    const b = new Uint8Array(16); op.random(b); b[6] = b[6] & 15 | 64; b[8] = b[8] & 63 | 128;
    let s = ''; for (let i = 0; i < 16; i++) s += (i === 4 || i === 6 || i === 8 || i === 10 ? '-' : '') + (b[i] < 16 ? '0' : '') + b[i].toString(16); return s;
  }
}

return { CryptoKey, SubtleCrypto, Crypto };
});

// ---- performance ----
const obs = new Set();
let entries = [];
class PerformanceEntry { #e; constructor(k, e) { illegal(k); this.#e = e; } get name() { return this.#e.name; } get entryType() { return this.#e.entryType; } get startTime() { return this.#e.startTime; } get duration() { return this.#e.duration || 0; } toJSON() { const o = {}; for (let p = this; p && p !== Object.prototype; p = Object.getPrototypeOf(p)) for (const [k, d] of Object.entries(Real.getOwnPropertyDescriptors(p))) if (d.get && !(k in o)) o[k] = this[k]; return o; } }
const mt = (name, options, what) => { if (options?.startTime < 0) throw new TypeError(`'${name}' cannot have a negative start time.`); };
class PerformanceMark extends PerformanceEntry { #d; constructor(name, options = {}) { need(1, arguments, 'PerformanceMark'); mt(name, options); super(KEY, { name: String(name), entryType: 'mark', startTime: options?.startTime ?? performance.now() }); this.#d = options?.detail == null ? null : clone(options.detail); } get detail() { return this.#d; } }
class PerformanceMeasure extends PerformanceEntry { #d; constructor(k, e, d) { super(k, e); this.#d = d; } get detail() { return this.#d; } }
const RES = ['initiatorType', 'nextHopProtocol', 'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart', 'responseEnd', 'transferSize', 'encodedBodySize', 'decodedBodySize', 'responseStatus'];
const getters = (C, read, names, dflt = 0) => { for (const n of names) Real.defineProperty(C.prototype, n, { get: { [n]() { return read(this)[n] ?? dflt; } }[n], enumerable: true, configurable: true }); };
class PerformanceResourceTiming extends PerformanceEntry { #r; constructor(k, e) { super(k, e); this.#r = e; } get serverTiming() { return []; } static { getters(this, o => o.#r, RES); } }
class PerformanceNavigationTiming extends PerformanceResourceTiming { #n; constructor(k, e) { super(k, e); this.#n = e; } get duration() { return navTimes.loadEventEnd || 0; } get type() { return this.#n.type; } get redirectCount() { return 0; } static { getters(this, () => navTimes, ['unloadEventStart', 'unloadEventEnd', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd']); } }
let navTimes = {};
class PerformanceTiming { constructor(k) { illegal(k); } toJSON() { const o = {}; for (const n of TIMING) o[n] = this[n]; return o; } }
const TIMING = ['navigationStart', 'unloadEventStart', 'unloadEventEnd', 'redirectStart', 'redirectEnd', 'fetchStart', 'domainLookupStart', 'domainLookupEnd', 'connectStart', 'connectEnd', 'secureConnectionStart', 'requestStart', 'responseStart', 'responseEnd', 'domLoading', 'domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'domComplete', 'loadEventStart', 'loadEventEnd'];
const ZERO = new Set(['unloadEventStart', 'unloadEventEnd', 'redirectStart', 'redirectEnd', 'secureConnectionStart']);
for (const n of TIMING) Real.defineProperty(PerformanceTiming.prototype, n, { get: { [n]() { if (ZERO.has(n)) return 0; const v = navTimes[n]; return v ? Math.round(timeOrigin + v) : /^dom|^load/.test(n) && n !== 'domLoading' ? 0 : Math.round(timeOrigin); } }[n], enumerable: true, configurable: true });
class PerformanceNavigation { constructor(k) { illegal(k); } get type() { return 0; } get redirectCount() { return 0; } toJSON() { return { type: 0, redirectCount: 0 }; } }
const navEntry = () => once('nav', () => new PerformanceNavigationTiming(KEY, { name: cur[0], entryType: 'navigation', startTime: 0, initiatorType: 'navigation', type: 'navigate', nextHopProtocol: 'h2', responseStatus: 200 }));
const sorted = l => l.sort((a, b) => a.startTime - b.startTime);
function addEntry(e) { entries.push(e); for (const o of obs) o(e); return e; }
I.addPerformanceEntry = e => addEntry(e instanceof PerformanceEntry ? e : new PerformanceResourceTiming(KEY, { entryType: 'resource', ...e }));
class Performance extends EventTarget {
  constructor(k) { illegal(k); super(); }
  get timeOrigin() { return timeOrigin; }
  now() { return Math.round(op.now() * 10) / 10; }
  get timing() { return once('timing', () => new PerformanceTiming(KEY)); }
  get navigation() { return once('pnav', () => new PerformanceNavigation(KEY)); }
  get memory() { return { jsHeapSizeLimit: 4294705152, totalJSHeapSize: 35300000, usedJSHeapSize: 28100000 }; }
  get eventCounts() { return once('evc', () => new Map()); }
  mark(name, options) { need(1, arguments, "mark' on 'Performance"); return addEntry(new PerformanceMark(name, options)); }
  measure(name, start, end) {
    need(1, arguments, "measure' on 'Performance");
    const at = m => { if (typeof m === 'number') return m; m = String(m); for (let i = entries.length - 1; i >= 0; i--) if (entries[i].entryType === 'mark' && entries[i].name === m) return entries[i].startTime; if (TIMING.includes(m)) return m === 'navigationStart' ? 0 : navTimes[m] || 0; throw ex(`Failed to execute 'measure' on 'Performance': The mark '${m}' does not exist.`, 'SyntaxError'); };
    let s, e, detail = null;
    if (start && typeof start === 'object') { const o = start; detail = o.detail == null ? null : clone(o.detail); e = o.end !== undefined ? at(o.end) : o.start !== undefined && o.duration !== undefined ? at(o.start) + o.duration : this.now(); s = o.start !== undefined ? at(o.start) : o.duration !== undefined ? e - o.duration : 0; }
    else { e = end === undefined ? this.now() : at(end); s = start === undefined ? 0 : at(start); }
    return addEntry(new PerformanceMeasure(KEY, { name: String(name), entryType: 'measure', startTime: s, duration: e - s }, detail));
  }
  clearMarks(name) { entries = entries.filter(e => e.entryType !== 'mark' || (name !== undefined && e.name !== String(name))); }
  clearMeasures(name) { entries = entries.filter(e => e.entryType !== 'measure' || (name !== undefined && e.name !== String(name))); }
  clearResourceTimings() { entries = entries.filter(e => e.entryType !== 'resource'); }
  setResourceTimingBufferSize() { }
  getEntries() { return sorted([navEntry(), ...entries]); }
  getEntriesByType(type) { need(1, arguments, "getEntriesByType' on 'Performance"); return type === 'navigation' ? [navEntry()] : sorted(entries.filter(e => e.entryType === String(type))); }
  getEntriesByName(name, type) { need(1, arguments, "getEntriesByName' on 'Performance"); return this.getEntries().filter(e => e.name === String(name) && (type === undefined || e.entryType === type)); }
  toJSON() { return { timeOrigin, timing: this.timing.toJSON(), navigation: this.navigation.toJSON() }; }
}
eventHandlers(Performance.prototype, ['resourcetimingbufferfull']);
class PerformanceObserverEntryList { #l; constructor(k, l) { illegal(k); this.#l = l; } getEntries() { return [...this.#l]; } getEntriesByType(t) { return this.#l.filter(e => e.entryType === t); } getEntriesByName(n, t) { return this.#l.filter(e => e.name === n && (t === undefined || e.entryType === t)); } }
const OBS_TYPES = Object.freeze(['mark', 'measure', 'navigation', 'resource']);
class PerformanceObserver {
  #cb; #types = new Set(); #buf = []; #queued = false; #push;
  constructor(callback) { if (typeof callback !== 'function') throw new TypeError("Failed to construct 'PerformanceObserver': parameter 1 is not of type 'Function'."); this.#cb = callback; this.#push = e => { if (this.#types.has(e.entryType)) this.#add(e); }; }
  static get supportedEntryTypes() { return OBS_TYPES; }
  #add(e) { this.#buf.push(e); if (this.#queued) return; this.#queued = true; task(() => { this.#queued = false; const l = this.#buf; this.#buf = []; if (l.length) this.#cb.call(this, new PerformanceObserverEntryList(KEY, l), this, { droppedEntriesCount: 0 }); }); }
  observe(options = {}) {
    const list = options.entryTypes ? Array.from(options.entryTypes) : options.type ? [String(options.type)] : null;
    if (!list) throw new TypeError("Failed to execute 'observe' on 'PerformanceObserver': An observe() call must include either entryTypes or type arguments.");
    if (options.entryTypes) this.#types.clear();
    for (const t of list) if (OBS_TYPES.includes(t)) { this.#types.add(t); if (options.type && options.buffered) for (const e of performance.getEntriesByType(t)) this.#add(e); }
    if (this.#types.size) obs.add(this.#push);
  }
  disconnect() { obs.delete(this.#push); this.#types.clear(); this.#buf = []; }
  takeRecords() { const l = this.#buf; this.#buf = []; return l; }
}
expose(PerformanceEntry, PerformanceMark, PerformanceMeasure, PerformanceResourceTiming, PerformanceNavigationTiming, PerformanceTiming, PerformanceNavigation, Performance, PerformanceObserverEntryList, PerformanceObserver);
let performance = null;
I.markTiming = (name, t) => { navTimes[name] = t ?? op.now(); };

// ---- location, history, navigation ----
const resolve = (url, what) => { const u = op.urlParse(wellFormed(url), baseUrl()); if (!u) throw ex(`Failed to execute '${what}': '${url}' is not a valid URL.`, 'SyntaxError'); return u[0]; };
const noHash = u => { const i = u.indexOf('#'); return i < 0 ? u : u.slice(0, i); };
const before = { setUrl: hooks.setUrl, popState: hooks.popState, resize: hooks.resize }; // set by the DOM files
function setCurrent(url) { cur = op.urlParse(url, undefined) || cur; I.url = cur[0]; before.setUrl?.(cur[0]); I.peers?.platform(); }
function changeHash(url, replace) {
  const old = cur[0]; op.historyPush(null, url, replace || url === old); setCurrent(url); state = null; pushed(replace || url === old);
  if (url !== old) task(() => { fire(G, trusted(PopStateEvent, 'popstate', { state: null })); I.syncTarget?.(), fire(G, trusted(HashChangeEvent, 'hashchange', { oldURL: old, newURL: url })); });
  const id = url.slice(url.indexOf('#') + 1);
  try { const el = id && G.document?.getElementById(decodeURIComponent(id)); if (el && el.scrollIntoView) el.scrollIntoView(); else if (!id || id === 'top') scrollSet(0, 0); } catch {}
}
function pushed(replace) { if (!replace) { histIdx++; histLen = Math.min(histIdx + 1, 50); if (histIdx > 49) histIdx = 49; } I.peers?.platform(); entryChanged(replace ? 'replace' : 'push'); }
// Every navigation started by page script goes through here.
function navigateTo(url, replace, o = {}) {
  if (I.far !== undefined) { I.far('navigate', url, !!replace); return null; }
  if (/^javascript:/i.test(url)) { const code = formDec(url.slice(11).replaceAll('+', '%2B')); task(() => { if (op.cspAllows(1, -1, code)) (0, G.eval)(code); }); return null; }
  const same = (o.method || 'GET') === 'GET' && url.includes('#') && noHash(url) === noHash(cur[0]);
  const ev = navigateEvent(replace ? 'replace' : 'push', url, same, o);
  if (ev && ev.done) return ev;
  if (same) changeHash(url, replace); else op.navigate(url, o.method || 'GET', o.body || null, o.contentType || '', !!replace);
  return ev;
}
I.navigate = (url, o = {}) => navigateTo(resolve(url, 'navigate'), !!o.replace, o);
class Location { constructor(k) { illegal(k); } }
expose(Location);
const isHttp = u => u[1] === 'http:' || u[1] === 'https:';
function makeLocation() {
  const l = new Location(KEY), partIdx = { protocol: 1, host: 4, hostname: 5, port: 6, pathname: 7, search: 8, hash: 9 };
  const acc = (k, get, set) => { const o = {}; Real.defineProperty(o, k, { get, set }); Real.defineProperty(get, 'name', { value: 'get ' + k }); if (set) Real.defineProperty(set, 'name', { value: 'set ' + k }); Real.defineProperty(l, k, { get, set, enumerable: true, configurable: false }); };
  const val = (k, f) => { Real.defineProperty(l, k, { value: f, writable: false, enumerable: true, configurable: false }); };
  acc('href', () => cur[0], v => { navigateTo(resolve(v, 'set href'), false); });
  acc('origin', () => cur[10]);
  acc('ancestorOrigins', () => once('anc', () => ({ length: 0, contains() { return false; }, item() { return null; } })));
  for (const k in partIdx) acc(k, () => cur[partIdx[k]], v => {
    const u = op.urlSet(cur[0], k, String(v)); if (!u) return;
    if (k === 'hash') { if (u[9] !== cur[9]) navigateTo(u[0].includes('#') ? u[0] : u[0] + '#', false); return; }
    if (k === 'protocol' && !isHttp(u)) return;
    navigateTo(u[0], false);
  });
  val('assign', function assign(url) { need(1, arguments, "assign' on 'Location"); navigateTo(resolve(url, 'assign'), false); });
  val('replace', function replace(url) { need(1, arguments, "replace' on 'Location"); navigateTo(resolve(url, 'replace'), true); });
  val('reload', function reload() { navigateReload(); });
  val('toString', function toString() { return cur[0]; });
  Real.defineProperty(l, 'valueOf', { value: Object.prototype.valueOf }); Real.defineProperty(l, Symbol.toPrimitive, { value: undefined });
  return l;
}
const navigateReload = () => { if (I.far !== undefined) { I.far('reload'); return; } const ev = navigateEvent('reload', cur[0], false, {}); if (!ev?.done) op.navigate(cur[0], 'GET', null, '', true); };
let scrollRestoration = 'auto';
class History {
  constructor(k) { illegal(k); }
  get length() { return histLen; }
  get state() { return state; }
  get scrollRestoration() { return scrollRestoration; }
  set scrollRestoration(v) { if (v === 'auto' || v === 'manual') scrollRestoration = v; }
  pushState(data, unused, url) { need(2, arguments, "pushState' on 'History"); stateChange(data, url, false, 'pushState'); }
  replaceState(data, unused, url) { need(2, arguments, "replaceState' on 'History"); stateChange(data, url, true, 'replaceState'); }
  go(delta = 0) { delta = Math.trunc(Number(delta)) || 0; if (delta === 0) navigateReload(); else goBy(delta); }
  back() { goBy(-1); }
  forward() { goBy(1); }
}
expose(History);
let goDelta = 0;
function goBy(n) { if (I.far !== undefined) { I.far('historyGo', n); return; } if (histIdx + n < 0) return; goDelta += n; op.historyGo(n); }
function stateChange(data, url, replace, what) {
  const copy = clone(data);
  let next = cur[0];
  if (url !== undefined && url !== null) {
    const u = op.urlParse(wellFormed(url), baseUrl());
    if (!u || (isHttp(cur) ? u[10] !== cur[10] || u[2] !== cur[2] || u[3] !== cur[3] : noHash(u[0]) !== noHash(cur[0]))) throw ex(`Failed to execute '${what}' on 'History': A history state object with URL '${u ? u[0] : url}' cannot be created in a document with origin '${cur[10]}' and URL '${cur[0]}'.`, 'SecurityError');
    next = u[0];
  }
  const ev = navigateEvent(replace ? 'replace' : 'push', next, true, {}, true); if (ev && ev.canceled) return;
  let bytes; try { bytes = copy === null || copy === undefined ? null : op.serialize(copy); } catch (e) { throw ex(String(e?.message || e), 'DataCloneError'); }
  if (I.far !== undefined) { I.far('historyState', bytes, next, replace); return; }
  op.historyPush(bytes, next, replace); if (next !== cur[0]) setCurrent(next); state = copy === undefined ? null : copy; pushed(replace);
}
hooks.setUrl = url => {
  const old = cur[0]; setCurrent(url);
  // The engine reports fragment navigations it handled itself.
  if (old !== cur[0] && noHash(old) === noHash(cur[0])) I.syncTarget?.(), fire(G, trusted(HashChangeEvent, 'hashchange', { oldURL: old, newURL: cur[0] }));
};
hooks.popState = (bytes, url) => {
  histIdx = Math.min(histLen - 1, Math.max(0, histIdx + goDelta)); goDelta = 0;
  const old = cur[0]; setCurrent(url); state = bytes ? op.deserialize(bytes) : null; I.peers?.platform(); before.popState?.(bytes, url); entryChanged('traverse');
  fire(G, trusted(PopStateEvent, 'popstate', { state }));
  if (old !== cur[0] && noHash(old) === noHash(cur[0])) I.syncTarget?.(), fire(G, trusted(HashChangeEvent, 'hashchange', { oldURL: old, newURL: cur[0] }));
};
let navEntries = null, navApi = null;
class NavigationHistoryEntry extends EventTarget { #e; constructor(k, e) { illegal(k); super(); this.#e = e; } get key() { return this.#e.key; } get id() { return this.#e.id; } get url() { return this.#e.url; } get index() { return navEntries ? navEntries.indexOf(this) : -1; } get sameDocument() { return true; } getState() { return this.#e.state === undefined ? undefined : clone(this.#e.state); } static { this.set = (o, s) => { o.#e.state = s; }; } }
const setEntryState = NavigationHistoryEntry.set; delete NavigationHistoryEntry.set;
eventHandlers(NavigationHistoryEntry.prototype, ['dispose']);
const newEntry = (st, key) => new NavigationHistoryEntry(KEY, { key: key || G.crypto.randomUUID(), id: G.crypto.randomUUID(), url: cur[0], state: st });
const NavigateEvent = eventClass('NavigateEvent', { navigationType: 'push', destination: null, canIntercept: false, userInitiated: false, hashChange: false, signal: null, formData: null, downloadRequest: null, info: undefined, hasUAVisualTransition: false, sourceElement: null });
const NavigationCurrentEntryChangeEvent = eventClass('NavigationCurrentEntryChangeEvent', { navigationType: null, from: null });
const interceptOf = new WeakMap();
def(NavigateEvent.prototype, 'intercept', function intercept(options = {}) { const s = interceptOf.get(this); if (!s) throw ex('intercept() may only be called while the event is dispatched.', 'InvalidStateError'); if (!this.canIntercept) throw ex('A navigation with this URL cannot be intercepted.', 'SecurityError'); s.on = true; if (options?.handler) s.handlers.push(options.handler); });
def(NavigateEvent.prototype, 'scroll', function scroll() { });
let nextNavState;
function entryChanged(type) {
  if (!navApi) return;
  const from = navApi.currentEntry, st = nextNavState; nextNavState = undefined;
  if (type === 'push') { navEntries.length = navIndex + 1; navEntries.push(newEntry(st)); navIndex++; }
  else if (type === 'replace') navEntries[navIndex] = newEntry(st, from.key);
  else { const i = navEntries.findIndex(e => e.url === cur[0]); if (i >= 0) navIndex = i; else navEntries[navIndex] = newEntry(st); }
  fire(navApi, trusted(NavigationCurrentEntryChangeEvent, 'currententrychange', { navigationType: type, from }));
}
let navIndex = 0;
function navigateEvent(type, url, same, o, api) {
  if (!navApi) return null;
  const u = op.urlParse(url, undefined), s = { on: false, handlers: [] }, ctl = G.AbortController ? new G.AbortController() : null;
  const dest = { url, key: '', id: '', index: -1, sameDocument: same, getState: () => o.state };
  const e = trusted(NavigateEvent, 'navigate', { cancelable: true, navigationType: type, destination: dest, canIntercept: u[10] === cur[10], hashChange: same && !api && url !== cur[0], signal: ctl?.signal ?? null, info: o.info, sourceElement: o.source ?? null });
  interceptOf.set(e, s); const ok = fire(navApi, e); interceptOf.delete(e);
  if (!ok) { fire(navApi, trusted(ErrorEvent, 'navigateerror', { error: ex('Navigation was aborted', 'AbortError'), message: 'Navigation was aborted' })); return { done: true, canceled: true }; }
  if (!s.on) return { done: false };
  if (type !== 'reload' && !api) { op.historyPush(null, url, type === 'replace'); setCurrent(url); state = null; pushed(type === 'replace'); }
  const finished = Promise.all(s.handlers.map(h => { try { return h(); } catch (err) { return Promise.reject(err); } }));
  finished.then(() => fire(navApi, trusted(Event, 'navigatesuccess')), error => { fire(navApi, trusted(ErrorEvent, 'navigateerror', { error, message: describe(error) })); });
  return { done: true, finished };
}
class Navigation extends EventTarget {
  constructor(k) { illegal(k); super(); }
  get currentEntry() { return navEntries[navIndex]; } entries() { return [...navEntries]; }
  get transition() { return null; } get activation() { return null; }
  get canGoBack() { return navIndex > 0 || histIdx > 0; } get canGoForward() { return navIndex < navEntries.length - 1; }
  navigate(url, options = {}) {
    const full = resolve(url, 'navigate'), replace = options?.history === 'replace';
    nextNavState = options?.state === undefined ? undefined : clone(options.state);
    const r = navigateTo(full, replace, { state: nextNavState, info: options?.info }); nextNavState = undefined;
    if (r?.canceled) { const err = Promise.reject(ex('Navigation was aborted', 'AbortError')); err.catch(() => {}); return { committed: err, finished: err }; }
    const entry = this.currentEntry;
    if (r?.finished) return { committed: Promise.resolve(entry), finished: r.finished.then(() => entry) };
    if (cur[0] === full) return { committed: Promise.resolve(entry), finished: Promise.resolve(entry) };
    const never = new Promise(() => {}); return { committed: never, finished: never };
  }
  reload() { navigateReload(); const p = new Promise(() => {}); return { committed: p, finished: p }; }
  traverseTo(key) { const i = navEntries.findIndex(e => e.key === key); if (i < 0) { const p = Promise.reject(ex('Invalid key', 'InvalidStateError')); p.catch(() => {}); return { committed: p, finished: p }; } if (i !== navIndex) op.historyGo(i - navIndex); const p = Promise.resolve(navEntries[i]); return { committed: p, finished: p }; }
  back() { op.historyGo(-1); const p = Promise.resolve(this.currentEntry); return { committed: p, finished: p }; }
  forward() { op.historyGo(1); const p = Promise.resolve(this.currentEntry); return { committed: p, finished: p }; }
  updateCurrentEntry(options) { setEntryState(this.currentEntry, clone(options.state)); fire(this, trusted(NavigationCurrentEntryChangeEvent, 'currententrychange', { from: this.currentEntry })); }
}
eventHandlers(Navigation.prototype, ['navigate', 'navigatesuccess', 'navigateerror', 'currententrychange']);
expose(Navigation, NavigationHistoryEntry, NavigateEvent, NavigationCurrentEntryChangeEvent);

// ---- storage ----
const QUOTA = 5 * 1024 * 1024; // UTF-16 units, as Chrome counts
const storageKind = new WeakMap();
const sizes = Object.create(null);
const kindOf = s => { const k = storageKind.get(s); if (!k) throw new TypeError('Illegal invocation'); return k; };
const skeys = k => op.storage(k, 'keys') || [];
function sset(kind, key, value) {
  key = wellFormed(key); value = wellFormed(value);
  if (sizes[kind] === undefined) { let n = 0; for (const k of skeys(kind)) n += k.length + (op.storage(kind, 'get', k) ?? '').length; sizes[kind] = n; }
  const old = op.storage(kind, 'get', key), n = sizes[kind] + value.length - (old == null ? -key.length : old.length);
  if (n > QUOTA) throw ex(`Failed to execute 'setItem' on 'Storage': Setting the value of '${key}' exceeded the quota.`, 'QuotaExceededError');
  op.storage(kind, 'set', key, value); sizes[kind] = n;
}
hooks.storage = (kind, key, oldValue, newValue, url) => { sizes[kind] = undefined; fire(G, trusted(StorageEvent, 'storage', { key, oldValue, newValue, url, storageArea: makeStorage(kind) })); };
class Storage {
  constructor(k) { illegal(k); }
  get length() { return skeys(kindOf(this)).length; }
  key(index) { need(1, arguments, "key' on 'Storage"); return skeys(kindOf(this))[index >>> 0] ?? null; }
  getItem(key) { need(1, arguments, "getItem' on 'Storage"); return op.storage(kindOf(this), 'get', String(key)) ?? null; }
  setItem(key, value) { need(2, arguments, "setItem' on 'Storage"); sset(kindOf(this), String(key), String(value)); }
  removeItem(key) { need(1, arguments, "removeItem' on 'Storage"); const k = kindOf(this); op.storage(k, 'remove', String(key)); sizes[k] = undefined; }
  clear() { const k = kindOf(this); op.storage(k, 'clear'); sizes[k] = 0; }
}
expose(Storage);
function makeStorage(kind) {
  if (cur[10] === 'null') throw ex(`Failed to read the '${kind}Storage' property from 'Window': Access is denied for this document.`, 'SecurityError');
  return once('st' + kind, () => {
    const t = new Storage(KEY);
    const p = new Proxy(t, {
      get(o, k) { if (typeof k === 'symbol' || k in o) return Reflect.get(o, k, p); return op.storage(kind, 'get', k) ?? undefined; },
      set(o, k, v) { if (typeof k === 'symbol') return Reflect.set(o, k, v, o); sset(kind, k, String(v)); return true; },
      has(o, k) { return k in o || (typeof k === 'string' && op.storage(kind, 'get', k) != null); },
      deleteProperty(o, k) { if (typeof k === 'symbol') return delete o[k]; op.storage(kind, 'remove', k); sizes[kind] = undefined; return true; },
      ownKeys() { return [...new Set(skeys(kind))]; },
      getOwnPropertyDescriptor(o, k) { if (typeof k === 'symbol') return Reflect.getOwnPropertyDescriptor(o, k); const v = k in o ? null : op.storage(kind, 'get', k); return v == null ? undefined : { value: v, writable: true, enumerable: true, configurable: true }; },
      defineProperty(o, k, d) { if (typeof k === 'symbol') return Reflect.defineProperty(o, k, d); sset(kind, k, String(d.value)); return true; },
    });
    storageKind.set(t, kind); storageKind.set(p, kind);
    return p;
  });
}

// ---- message ports ----
// Private names are the same in every window of a page, so a port can talk to a peer in another window. The windows may be of
// different origins: only bytes and ports go through `home` of the other side, and no object of one window reaches script of the other.
let portLink, isPort, portDead, takePort;
const home = {};
class MessagePort extends EventTarget {
  #peer = null; #q = []; #on = false; #closed = false; #dead = false; #home = home;
  constructor(k) { illegal(k); super(); }
  static {
    portLink = (a, b) => { a.#peer = b; b.#peer = a; };
    isPort = v => typeof v === 'object' && v !== null && #home in v; portDead = p => p.#dead;
    home.push = (p, m) => { if (p.#closed) return; p.#q.push(m); if (p.#on) p.#next(); };
    home.receive = (p, bytes, ports) => { try { home.push(p, unpackMessage(bytes, ports)); } catch { } };
    home.drain = p => { const q = p.#q; p.#q = []; return q.map(m => packMessage(m.data, m.ports)); };
    // The port moves here: a new object takes over its messages and its peer.
    takePort = old => {
      const p = new MessagePort(KEY), peer = old.#peer;
      p.#closed = old.#closed; p.#peer = peer; if (peer) peer.#peer = p;
      if (old.#home === home) p.#q = old.#q; else { const l = old.#home.drain(old); for (let k = 0; k < l.length; k++) home.receive(p, l[k][0], l[k][1]); }
      old.#q = []; old.#peer = null; old.#closed = old.#dead = true; old.#on = false;
      return p;
    };
  }
  #next() { task(() => { if (this.#closed || this.#q.length === 0) return; const m = this.#q.shift(); fire(this, trusted(MessageEvent, 'message', m)); }); }
  postMessage(message, transfer) {
    need(1, arguments, "postMessage' on 'MessagePort");
    if (transfer && !Array.isArray(transfer) && typeof transfer[Symbol.iterator] !== 'function') transfer = transfer.transfer;
    if (transfer) { transfer = Array.from(transfer); if (transfer.includes(this)) throw ex('Port at index 0 contains the source port.', 'DataCloneError'); }
    const moved = transfer && new Map(), data = clone(message, transfer, moved), ports = portsOf(moved), peer = this.#peer; if (!peer || this.#closed) return;
    if (peer.#home === home) home.push(peer, { data, ports }); else { const [bytes, l] = packMessage(data, ports); peer.#home.receive(peer, bytes, l); }
  }
  start() { if (this.#on || this.#dead) return; this.#on = true; for (let n = this.#q.length; n > 0; n--) this.#next(); }
  close() { this.#closed = true; this.#q = []; }
}
// A message for a window of another origin: [bytes, ports], and back.
const packMessage = I.packMessage = (data, ports) => [I.pack ? I.pack(data, ports) : op.serialize([false, data]), ports];
const unpackMessage = I.unpackMessage = (bytes, ports) => { const l = []; for (let k = 0; k < ports.length; k++) l[k] = takePort(ports[k]); const v = op.deserialize(bytes); return { data: v[0] ? I.revive(v[1], l) : v[1], ports: Object.freeze(l) }; };
eventHandlers(MessagePort.prototype, ['message', 'messageerror', 'close']);
class MessageChannel { #a = new MessagePort(KEY); #b = new MessagePort(KEY); constructor() { portLink(this.#a, this.#b); } get port1() { return this.#a; } get port2() { return this.#b; } }
const channels = new Set();
class BroadcastChannel extends EventTarget {
  #name; #closed = false;
  constructor(name) { need(1, arguments, 'BroadcastChannel'); super(); this.#name = String(name); channels.add(this); }
  get name() { return this.#name; }
  postMessage(message) {
    need(1, arguments, "postMessage' on 'BroadcastChannel");
    if (this.#closed) throw ex("Failed to execute 'postMessage' on 'BroadcastChannel': Channel is closed", 'InvalidStateError');
    clone(message); const origin = cur[10];
    for (const c of channels) if (c !== this && c.#name === this.#name) { const data = clone(message); task(() => { if (!c.#closed) fire(c, trusted(MessageEvent, 'message', { data, origin })); }); }
  }
  close() { this.#closed = true; channels.delete(this); }
}
eventHandlers(BroadcastChannel.prototype, ['message', 'messageerror']);
expose(MessagePort, MessageChannel, BroadcastChannel);

// ---- navigator ----
let fp = null;
function fingerprint() {
  if (fp) return fp;
  const ua = env.userAgent || '', p = String(env.platform || '').toLowerCase();
  const os = /android/i.test(ua) ? 'android' : /iphone|ipad/i.test(ua) ? 'ios' : /windows/i.test(ua) ? 'windows' : /mac os x|macintosh/i.test(ua) ? 'macos' : /linux|x11/i.test(ua) ? 'linux' : /win/.test(p) ? 'windows' : /mac|darwin/.test(p) ? 'macos' : 'linux';
  const major = /(?:Chrome|Chromium|CriOS)\/(\d+)(\.[\d.]+)?/.exec(ua), seed = env.stealthSeed >>> 0;
  const gpus = {
    windows: [['Google Inc. (NVIDIA)', 'ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 SUPER (0x000021C4) Direct3D11 vs_5_0 ps_5_0, D3D11)'], ['Google Inc. (Intel)', 'ANGLE (Intel, Intel(R) UHD Graphics 630 (0x00003E9B) Direct3D11 vs_5_0 ps_5_0, D3D11)'], ['Google Inc. (AMD)', 'ANGLE (AMD, AMD Radeon RX 580 2048SP (0x00006FDF) Direct3D11 vs_5_0 ps_5_0, D3D11)']],
    macos: [['Google Inc. (Apple)', 'ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)'], ['Google Inc. (Apple)', 'ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)']],
    linux: [['Google Inc. (Intel)', 'ANGLE (Intel, Mesa Intel(R) UHD Graphics 620 (KBL GT2), OpenGL 4.6)'], ['Google Inc. (AMD)', 'ANGLE (AMD, AMD Radeon RX 6600 (radeonsi, navi23, LLVM 15.0.7, DRM 3.49), OpenGL 4.6)']],
    android: [['Qualcomm', 'Adreno (TM) 740']], ios: [['Apple Inc.', 'Apple GPU']],
  }[os];
  const gpu = gpus[seed % gpus.length], dev = env.device && env.device.platform === os ? env.device : null;
  let mix = seed; const draw = n => { mix = Math.imul(mix ^ mix >>> 15, 0x2c1b3c6d) + 0x9e3779b9 >>> 0; return (mix ^ mix >>> 13) % n; };
  const noise = seed ? 1 + draw(0x7fffffff) : 0, phone = !!env.mobile || os === 'android' || os === 'ios', level = seed ? (35 + draw(65)) / 100 : 1;
  return fp = {
    os, seed, mobile: !!env.mobile || os === 'android' || os === 'ios', major: major ? major[1] : null, full: major ? major[1] + (major[2] || '.0.0.0') : '',
    platform: { windows: 'Win32', macos: 'MacIntel', linux: 'Linux x86_64', android: 'Linux armv81', ios: 'iPhone' }[os],
    uaPlatform: { windows: 'Windows', macos: 'macOS', linux: 'Linux', android: 'Android', ios: 'iOS' }[os],
    platformVersion: { windows: '15.0.0', macos: '14.5.0', linux: '6.5.0', android: '14.0.0', ios: '17.5.0' }[os], model: dev?.model || '', screen: dev ? dev.screen : null, battery: { charging: !phone || !seed, level },
    architecture: os === 'macos' ? 'arm' : os === 'android' || os === 'ios' ? '' : 'x86',
    webglVendor: gpu[0], webglRenderer: gpu[1], deviceMemory: dev ? dev.memory_gb : 8,
    cores: env.hardwareConcurrency || 8, canvasNoise: noise,
  };
}
I.fingerprint = fingerprint;
const illegalClass = (name, proto = {}, Base) => {
  const C = Base ? { [name]: class extends Base { constructor(k) { illegal(k); super(); } } }[name] : { [name]: class { constructor(k) { illegal(k); } } }[name];
  const ds = Real.getOwnPropertyDescriptors(proto); for (const k of Reflect.ownKeys(ds)) ds[k].enumerable = typeof k === 'string'; Real.defineProperties(C.prototype, ds); expose(C); return C;
};
const PLUGIN_NAMES = ['PDF Viewer', 'Chrome PDF Viewer', 'Chromium PDF Viewer', 'Microsoft Edge PDF Viewer', 'WebKit built-in PDF'];
const listClass = (name, extra = {}) => illegalClass(name, { item(i) { return this[i >>> 0] ?? null; }, namedItem(n) { return this[n] ?? null; }, ...extra, [Symbol.iterator]: Array.prototype[Symbol.iterator] });
const Plugin = listClass('Plugin'), PluginArray = listClass('PluginArray', { refresh() { } }), MimeType = illegalClass('MimeType'), MimeTypeArray = listClass('MimeTypeArray');
const hide = (o, k, value) => Real.defineProperty(o, k, { value, configurable: true });
const plugins = () => once('plugins', () => {
  const mobile = fingerprint().mobile, arr = new PluginArray(KEY), mimes = new MimeTypeArray(KEY), types = mobile ? [] : ['application/pdf', 'text/pdf'];
  const ps = mobile ? [] : PLUGIN_NAMES.map(name => { const p = new Plugin(KEY); hide(p, 'name', name); hide(p, 'filename', 'internal-pdf-viewer'); hide(p, 'description', 'Portable Document Format'); hide(p, 'length', 2); return p; });
  const ms = types.map(type => { const m = new MimeType(KEY); hide(m, 'type', type); hide(m, 'suffixes', 'pdf'); hide(m, 'description', 'Portable Document Format'); hide(m, 'enabledPlugin', ps[0]); return m; });
  const fill = (o, items, key) => { items.forEach((x, i) => { Real.defineProperty(o, i, { value: x, enumerable: true, configurable: true }); hide(o, x[key], x); }); hide(o, 'length', items.length); };
  for (const p of ps) fill(p, ms, 'type'); fill(arr, ps, 'name'); fill(mimes, ms, 'type');
  return { arr, mimes };
});
const brands = full => { const f = fingerprint(), v = full ? f.full : f.major; return [{ brand: 'Chromium', version: v }, { brand: 'Google Chrome', version: v }, { brand: 'Not_A Brand', version: full ? '24.0.0.0' : '24' }]; };
const NavigatorUAData = illegalClass('NavigatorUAData', {
  get brands() { return brands(false); }, get mobile() { return fingerprint().mobile; }, get platform() { return fingerprint().uaPlatform; },
  async getHighEntropyValues(hints) {
    const f = fingerprint(), all = { architecture: f.architecture, bitness: f.architecture ? '64' : '', formFactors: [f.mobile ? 'Mobile' : 'Desktop'], fullVersionList: brands(true), model: f.model, platformVersion: f.platformVersion, uaFullVersion: f.full, wow64: false };
    const o = this.toJSON(); for (const h of hints) if (h in all) o[h] = all[h]; return o;
  },
  toJSON() { return { brands: this.brands, mobile: this.mobile, platform: this.platform }; },
});
const PermissionStatus = illegalClass('PermissionStatus', {}, EventTarget); eventHandlers(PermissionStatus.prototype, ['change']);
const PERMS = { geolocation: 'prompt', notifications: 'denied', camera: 'prompt', microphone: 'prompt', 'clipboard-read': 'prompt', 'clipboard-write': 'granted', 'persistent-storage': 'prompt', push: 'denied', midi: 'prompt', accelerometer: 'granted', gyroscope: 'granted', magnetometer: 'granted', 'screen-wake-lock': 'granted', 'background-sync': 'granted', 'payment-handler': 'granted', 'storage-access': 'granted' };
const Permissions = illegalClass('Permissions', { async query(desc) { const name = desc?.name; if (!Real.hasOwn(PERMS, name)) throw new TypeError(`Failed to execute 'query' on 'Permissions': Failed to read the 'name' property from 'PermissionDescriptor': The provided value '${name}' is not a valid enum value of type PermissionName.`); const s = new PermissionStatus(KEY); hide(s, 'name', name); hide(s, 'state', name === 'geolocation' && env.geolocation && G.isSecureContext ? 'granted' : PERMS[name]); return s; } });
let clip = '';
const Clipboard = illegalClass('Clipboard', { async writeText(text) { clip = String(text); op.changed(1); }, async readText() { return clip; }, read() { return unsupported('clipboard.read'); }, write() { return unsupported('clipboard.write'); } }, EventTarget);
const ServiceWorkerContainer = illegalClass('ServiceWorkerContainer', { register() { return unsupported('Service worker registration'); }, async getRegistration() { return undefined; }, async getRegistrations() { return []; }, startMessages() { }, get controller() { return null; }, get ready() { return once('swready', () => new Promise(() => {})); } }, EventTarget);
eventHandlers(ServiceWorkerContainer.prototype, ['controllerchange', 'message', 'messageerror']);
const MediaDevices = illegalClass('MediaDevices', { async enumerateDevices() { return []; }, async getUserMedia() { throw ex('Requested device not found', 'NotFoundError'); }, async getDisplayMedia() { throw ex('Permission denied', 'NotAllowedError'); }, getSupportedConstraints() { return { deviceId: true, echoCancellation: true, facingMode: true, frameRate: true, height: true, sampleRate: true, width: true }; } }, EventTarget);
eventHandlers(MediaDevices.prototype, ['devicechange']);
const NetworkInformation = illegalClass('NetworkInformation', { get effectiveType() { return '4g'; }, get downlink() { return 10; }, get rtt() { return 50; }, get saveData() { return false; } }, EventTarget);
eventHandlers(NetworkInformation.prototype, ['change']);
const StorageManager = illegalClass('StorageManager', { async estimate() { return { quota: 299977904946, usage: 0, usageDetails: {} }; }, async persist() { return false; }, async persisted() { return false; }, getDirectory() { return unsupported('storage.getDirectory'); } });
const GeolocationCoordinates = illegalClass('GeolocationCoordinates', { toJSON() { return { accuracy: this.accuracy, latitude: this.latitude, longitude: this.longitude, altitude: null, altitudeAccuracy: null, heading: null, speed: null }; } });
const GeolocationPosition = illegalClass('GeolocationPosition', { toJSON() { return { timestamp: this.timestamp, coords: this.coords.toJSON() }; } });
let geoWatch = 0;
const locate = (ok, fail) => {
  if (typeof ok !== 'function') throw new TypeError("Failed to execute 'getCurrentPosition' on 'Geolocation': parameter 1 is not of type 'Function'.");
  task(() => {
    const at = env.geolocation;
    if (!at || !G.isSecureContext) { if (typeof fail === 'function') fail({ code: 1, message: at ? 'Only secure origins are allowed (see: https://goo.gl/Y0ZkNV).' : 'User denied Geolocation', PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 }); return; }
    const c = new GeolocationCoordinates(KEY), p = new GeolocationPosition(KEY);
    for (const [k, v] of Object.entries({ latitude: at[0], longitude: at[1], accuracy: at[2], altitude: null, altitudeAccuracy: null, heading: null, speed: null })) hide(c, k, v);
    hide(p, 'coords', c); hide(p, 'timestamp', Math.floor(op.wall())); ok(p);
  });
};
const Geolocation = illegalClass('Geolocation', { getCurrentPosition(ok, fail) { locate(ok, fail); }, watchPosition(ok, fail) { locate(ok, fail); return ++geoWatch; }, clearWatch() { } });
const heldLocks = new Map();
const LockManager = illegalClass('LockManager', {
  async request(name, options, callback) {
    if (typeof options === 'function') { callback = options; options = {}; }
    name = String(name); const shared = options?.mode === 'shared', q = heldLocks.get(name);
    if (options?.ifAvailable && q && !(shared && q.shared)) return callback(null);
    const prev = q && !(shared && q.shared) ? q.done : q ? q.before : Promise.resolve();
    const run = prev.then(() => callback({ name, mode: shared ? 'shared' : 'exclusive' }));
    const entry = { shared, before: prev, done: Promise.allSettled(q ? [q.done, run] : [run]) }; heldLocks.set(name, entry); entry.done.then(() => { if (heldLocks.get(name) === entry) heldLocks.delete(name); });
    return run;
  },
  async query() { return { held: [...heldLocks].map(([name, l]) => ({ name, mode: l.shared ? 'shared' : 'exclusive', clientId: '' })), pending: [] }; },
});
const BatteryManager = illegalClass('BatteryManager', {}, EventTarget); eventHandlers(BatteryManager.prototype, ['chargingchange', 'chargingtimechange', 'dischargingtimechange', 'levelchange']);
let beaconSeq = 0;
const Navigator = illegalClass('Navigator', {
  get userAgent() { return env.userAgent; }, get appVersion() { return env.userAgent.replace(/^Mozilla\//, ''); }, get appName() { return 'Netscape'; }, get appCodeName() { return 'Mozilla'; },
  get product() { return 'Gecko'; }, get productSub() { return '20030107'; }, get vendor() { return fingerprint().os === 'ios' ? 'Apple Computer, Inc.' : 'Google Inc.'; }, get vendorSub() { return ''; },
  get platform() { return I.emulated?.platform || fingerprint().platform; }, get language() { return this.languages[0]; }, get languages() { return once('langs', () => Object.freeze(env.languages?.length ? [...env.languages] : ['en-US', 'en'])); },
  get onLine() { return true; }, get cookieEnabled() { return true; }, get doNotTrack() { return null; }, get webdriver() { return env.stealthSeed ? false : !!env.webdriver; },
  get hardwareConcurrency() { return fingerprint().cores; }, get deviceMemory() { return fingerprint().deviceMemory; }, get maxTouchPoints() { return I.emulated?.touch ?? (fingerprint().mobile ? 5 : 0); },
  get pdfViewerEnabled() { return !fingerprint().mobile; }, get plugins() { return plugins().arr; }, get mimeTypes() { return plugins().mimes; }, javaEnabled() { return false; },
  get userAgentData() { return fingerprint().major && fingerprint().os !== 'ios' ? once('uad', () => new NavigatorUAData(KEY)) : undefined; },
  get permissions() { return once('perm', () => new Permissions(KEY)); }, get clipboard() { return once('clip', () => new Clipboard(KEY)); },
  get serviceWorker() { return once('sw', () => new ServiceWorkerContainer(KEY)); }, get mediaDevices() { return once('md', () => new MediaDevices(KEY)); },
  get connection() { return once('conn', () => new NetworkInformation(KEY)); }, get storage() { return once('sm', () => new StorageManager(KEY)); },
  get geolocation() { return once('geo', () => new Geolocation(KEY)); }, get locks() { return once('locks', () => new LockManager(KEY)); },
  get userActivation() { return once('uact', () => ({ hasBeenActive: false, isActive: false })); }, get mediaSession() { return once('ms', () => ({ metadata: null, playbackState: 'none', setActionHandler() { }, setPositionState() { } })); },
  sendBeacon(url, data) {
    if (I.sendBeacon) return I.sendBeacon(url, data);
    need(1, arguments, "sendBeacon' on 'Navigator"); const u = resolve(url, 'sendBeacon'); let body = null, type = 'text/plain;charset=UTF-8';
    if (!/^https?:/.test(u)) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Beacons are only supported over HTTP(S).");
    const send = (b, t) => op.fetch(-1 - ++beaconSeq, u, 'POST', t ? ['content-type', t] : [], b, 'beacon', 'include', 'follow');
    if (data == null) { send(null, ''); return true; }
    if (typeof data === 'string') body = op.utf8Encode(wellFormed(data));
    else if (data instanceof URLSearchParams) { body = op.utf8Encode(data.toString()); type = 'application/x-www-form-urlencoded;charset=UTF-8'; }
    else if (ArrayBuffer.isView(data) || data instanceof ArrayBuffer) { body = bytesOf(data).slice(); type = ''; }
    else if (G.Response) { const r = new G.Response(data); const t = r.headers.get('content-type') || ''; r.arrayBuffer().then(b => send(new Uint8Array(b), t)); return true; }
    else body = op.utf8Encode(String(data));
    if (body.length > 65536) return false;
    send(body, type); return true;
  },
  vibrate() { return fingerprint().mobile; }, getBattery() { return once('battery', async () => { const b = new BatteryManager(KEY), f = fingerprint().battery; hide(b, 'charging', f.charging); hide(b, 'chargingTime', f.charging ? 0 : Infinity); hide(b, 'dischargingTime', f.charging ? Infinity : Math.round(f.level * 36000)); hide(b, 'level', f.level); return b; }); }, getGamepads() { return [null, null, null, null]; },
  registerProtocolHandler() { }, unregisterProtocolHandler() { }, requestMediaKeySystemAccess() { return unsupported('Encrypted media'); }, requestMIDIAccess() { return unsupported('MIDI'); },
});
const { Infinity } = G;

// ---- screen, viewport, scrolling ----
const ScreenOrientation = illegalClass('ScreenOrientation', { get type() { const e = I.emulated; if (e?.orientation) return e.orientation[0]; if (e?.screen) return e.screen[0] >= e.screen[1] ? 'landscape-primary' : 'portrait-primary'; return view.w >= view.h || !fingerprint().mobile ? 'landscape-primary' : 'portrait-primary'; }, get angle() { return I.emulated?.orientation?.[1] ?? 0; }, lock() { return unsupported('screen.orientation.lock'); }, unlock() { } }, EventTarget);
eventHandlers(ScreenOrientation.prototype, ['change']);
const desk = () => { if (I.emulated?.screen) return I.emulated.screen; const f = fingerprint(), s = f.screen; return f.mobile ? (s && view.w === s[0] ? [s[0], Math.max(s[1], view.h)] : [view.w, view.h]) : [Math.max(s ? s[0] : 1920, view.w), Math.max(s ? s[1] : 1080, view.h + 87)]; };
const Screen = illegalClass('Screen', { get width() { return desk()[0]; }, get height() { return desk()[1]; }, get availWidth() { return desk()[0]; }, get availHeight() { return desk()[1] - ({ windows: 48, macos: 25, linux: 27 }[fingerprint().os] || 0); }, get availLeft() { return 0; }, get availTop() { return fingerprint().os === 'macos' ? 25 : 0; }, get colorDepth() { return fingerprint().os === 'macos' ? 30 : 24; }, get pixelDepth() { return this.colorDepth; }, get isExtended() { return false; }, get orientation() { return once('orient', () => new ScreenOrientation(KEY)); } }, EventTarget);
const VisualViewport = illegalClass('VisualViewport', { get width() { return view.w; }, get height() { return view.h; }, get offsetLeft() { return 0; }, get offsetTop() { return 0; }, get pageLeft() { return scrollX; }, get pageTop() { return scrollY; }, get scale() { return 1; } }, EventTarget);
eventHandlers(VisualViewport.prototype, ['resize', 'scroll', 'scrollend']);
const BarProp = illegalClass('BarProp', { get visible() { return true; } });
let scrollQueued = false;
function scrollSet(x, y) {
  if (I.far !== undefined) { I.far('scrollTo', Number(x), Number(y)); return; }
  x = Number(x); y = Number(y); if (!Number.isFinite(x)) x = scrollX; if (!Number.isFinite(y)) y = scrollY;
  x = Math.max(0, x); y = Math.max(0, y);
  // The range ends where scrollWidth and scrollHeight say: pages compare the two to find the end. Content can stick out of
  // the box of <html>, so that box is no measure. Without layout the page size is unknown, so do not clamp then.
  try { const e = G.document?.documentElement; if ((x || y) && e?.getBoundingClientRect().height > 0) { if (x) x = Math.min(x, Math.max(0, e.scrollWidth - view.w)); if (y) y = Math.min(y, Math.max(0, e.scrollHeight - view.h)); } } catch {}
  if (x === scrollX && y === scrollY) return;
  scrollX = x; scrollY = y; op.scrollAt(-1, x, y); I.peers?.platform(); hooks.geometry();
  if (scrollQueued) return; scrollQueued = true;
  task(() => { scrollQueued = false; const d = G.document; if (d) { fire(d, trusted(Event, 'scroll', { bubbles: true })); fire(d, trusted(Event, 'scrollend', { bubbles: true })); } else fire(G, trusted(Event, 'scroll')); });
}
function scrollArgs(x, y, by, n) { if (n === 0) return; let l = x, t = y; if (n === 1) { if (x === null || typeof x !== 'object') { if (x == null) return; throw new TypeError("The provided value is not of type 'ScrollToOptions'."); } l = x.left; t = x.top; } l = l === undefined ? (by ? 0 : scrollX) : Number(l) || 0; t = t === undefined ? (by ? 0 : scrollY) : Number(t) || 0; scrollSet(by ? scrollX + l : l, by ? scrollY + t : t); }
// Something moved: a scroll, or a change of the document. 40-worlds.js tells the isolated worlds too.
hooks.geometry = () => { I.checkObservers(); };
// A check of the engine itself, no timer of the page. `idle`: the load does not wait for it.
I.soon = (fn, ms, idle) => { timers.set(op.timer(ms, false, true, idle), { fn, args: [], repeat: false, depth: 0, internal: true }); };
// The document changed while something is scrolled or an observer is there. A page that got shorter pulls the position back to its new end, with a
// scroll event: pages that load more at the end count on it. One check per frame is enough.
let checking = false;
hooks.moved = () => {
  hooks.geometry(); if (checking) return; checking = true;
  const id = op.timer(16, false, true); timers.set(id, { fn() { checking = false; scrollSet(scrollX, scrollY); I.html.keepScroll(); }, args: [], repeat: false, depth: 0, internal: true });
};
I.scrollTo = scrollSet; I.scrollPos = () => [scrollX, scrollY]; I.viewport = () => view;
// Scroll position, view size, address and history, as isolated worlds keep a copy of them.
I.platformState = () => [scrollX, scrollY, view.w, view.h, view.dpr, cur[0], cur[10], histLen, histIdx, state === null || state === undefined ? null : op.serialize(state), Object.entries(navTimes)];
I.setPlatformState = s => { scrollX = s[0]; scrollY = s[1]; view = { w: s[2], h: s[3], dpr: s[4] }; if (s[5] !== cur[0]) cur = op.urlParse(s[5], undefined) || cur; cur[10] = s[6]; I.url = cur[0]; histLen = s[7]; histIdx = s[8]; state = s[9] === null ? null : op.deserialize(s[9]); for (const [k, t] of s[10]) navTimes[k] = t; };
I.platform = {
  navigate: navigateTo, reload: () => navigateReload(), historyGo: goBy, scrollTo: scrollSet,
  historyState(bytes, url, replace) { stateChange(bytes === null ? null : op.deserialize(bytes), url, replace, replace ? 'replaceState' : 'pushState'); },
  message(bytes, origin, from) { const data = I.unpackValue(bytes); task(() => fire(G, trusted(MessageEvent, 'message', { data, origin, source: from < 0 ? G : I.callerWindow(from), ports: [] }))); },
};
hooks.resize = (w, h, dpr, mobile = !!env.mobile) => { view = { w, h, dpr: dpr || view.dpr }; if (mobile !== !!env.mobile) { env.mobile = mobile; fp = null; touchable(hasTouch()); } I.peers?.platform(); if (before.resize) before.resize(w, h, dpr); else fire(G, trusted(Event, 'resize')); if (lazy.vv) fire(lazy.vv, trusted(Event, 'resize')); for (const m of mediaLists) m(); };

// ---- matchMedia (only when the DOM file does not provide it) ----
const mediaLists = new Set();
function mediaMatches(q) {
  const f = fingerprint(), px = s => { const m = /^([\d.+-]+)\s*(px|em|rem|dppx|dpi|x)?$/.exec(s.trim()); return m ? m[1] * (m[2] === 'em' || m[2] === 'rem' ? 16 : m[2] === 'dpi' ? 1 / 96 : 1) : /^\d+\s*\/\s*\d+$/.test(s.trim()) ? s.split('/').reduce((a, b) => a / b) : NaN; };
  const nums = () => ({ width: view.w, height: view.h, 'device-width': desk()[0], 'device-height': desk()[1], resolution: view.dpr, 'device-pixel-ratio': view.dpr, 'aspect-ratio': view.w / view.h, color: 8, monochrome: 0, 'color-index': 0 });
  const words = { orientation: view.h >= view.w ? 'portrait' : 'landscape', 'prefers-color-scheme': 'light', 'prefers-reduced-motion': 'no-preference', 'prefers-reduced-data': 'no-preference', 'prefers-contrast': 'no-preference', 'prefers-reduced-transparency': 'no-preference', hover: f.mobile ? 'none' : 'hover', 'any-hover': f.mobile ? 'none' : 'hover', pointer: f.mobile ? 'coarse' : 'fine', 'any-pointer': f.mobile ? 'coarse' : 'fine', 'display-mode': 'browser', 'color-gamut': 'srgb', scripting: 'enabled', update: 'fast', 'forced-colors': 'none', 'inverted-colors': 'none', 'dynamic-range': 'standard' };
  const feature = s => {
    s = s.trim().toLowerCase(); let m = /^(?:-webkit-)?(min-|max-)?(?:-webkit-)?([\w-]+)\s*(?::\s*(.+))?$/.exec(s);
    if (m) { const n = nums()[m[2]]; if (n !== undefined) { if (m[3] === undefined) return n > 0; const v = px(m[3]); return m[1] === 'min-' ? n >= v : m[1] === 'max-' ? n <= v : Math.abs(n - v) < 1e-3; } const w = words[m[2]]; return w === undefined ? false : m[3] === undefined ? w !== 'none' && w !== 'no-preference' : w === m[3].trim(); }
    m = /^(.+?)\s*(<=|>=|<|>|=)\s*([^<>=]+)(?:\s*(<=|>=|<|>)\s*(.+))?$/.exec(s); if (!m) return false;
    const val = t => nums()[t.trim()] ?? px(t), cmp = (a, o, b) => o === '<' ? a < b : o === '>' ? a > b : o === '<=' ? a <= b : o === '>=' ? a >= b : a === b;
    return cmp(val(m[1]), m[2], val(m[3])) && (!m[4] || cmp(val(m[3]), m[4], val(m[5])));
  };
  const cond = s => { // not, and, or, nested parentheses
    s = s.trim(); const parts = []; let d = 0, start = 0, opw = '';
    for (let i = 0; i < s.length; i++) { if (s[i] === '(') d++; else if (s[i] === ')') d--; else if (!d) { const m = /^\s(and|or)\s/i.exec(s.slice(i)); if (m) { parts.push(s.slice(start, i)); opw = m[1].toLowerCase(); i += m[0].length - 1; start = i + 1; i--; if (s[start] === '(') i = start - 1; } } }
    if (parts.length) { parts.push(s.slice(start)); return opw === 'or' ? parts.some(cond) : parts.every(cond); }
    if (/^not\s*[\s(]/i.test(s)) return !cond(s.slice(3));
    if (s[0] === '(' && s.at(-1) === ')') { const inner = s.slice(1, -1).trim(); return /^(\(|not\b)/i.test(inner) ? cond(inner) : feature(inner); }
    return s === '' || /^(only\s+)?(all|screen)$/i.test(s);
  };
  if (!q.trim()) return true;
  let d = 0, from = 0; const list = []; for (let i = 0; i <= q.length; i++) { if (q[i] === '(') d++; else if (q[i] === ')') d--; else if (i === q.length || (q[i] === ',' && !d)) { list.push(q.slice(from, i)); from = i + 1; } }
  return list.some(cond);
}
I.mediaMatches = mediaMatches;
if (!has('matchMedia')) {
  class MediaQueryList extends EventTarget {
    #q; #last;
    constructor(k, q) { illegal(k); super(); this.#q = q; this.#last = mediaMatches(q); mediaLists.add(() => { const m = mediaMatches(q); if (m !== this.#last) { this.#last = m; fire(this, trusted(MediaQueryListEvent, 'change', { matches: m, media: q })); } }); }
    get media() { return this.#q; } get matches() { return mediaMatches(this.#q); }
    addListener(f) { if (f) this.addEventListener('change', f); } removeListener(f) { if (f) this.removeEventListener('change', f); }
  }
  const MediaQueryListEvent = pick('MediaQueryListEvent', { matches: false, media: '' });
  eventHandlers(MediaQueryList.prototype, ['change']); expose(MediaQueryList);
  windowFns.matchMedia = function matchMedia(query) { need(1, arguments, "matchMedia' on 'Window"); return new MediaQueryList(KEY, String(query).trim().replace(/\s+/g, ' ')); };
}

// ---- Notification ----
I.lib('Notification', () => {
class Notification extends EventTarget {
  #o; constructor(title, options = {}) { need(1, arguments, 'Notification'); super(); this.#o = { title: String(title), ...options }; task(() => fire(this, trusted(Event, 'error'))); }
  static get permission() { return 'denied'; } static get maxActions() { return 2; }
  static async requestPermission(callback) { if (typeof callback === 'function') callback('denied'); return 'denied'; }
  get title() { return this.#o.title; } get body() { return String(this.#o.body ?? ''); } get tag() { return String(this.#o.tag ?? ''); } get icon() { return String(this.#o.icon ?? ''); } get data() { return this.#o.data ?? null; } close() { }
}
eventHandlers(Notification.prototype, ['click', 'close', 'error', 'show']);

return { Notification };
});

// ---- indexedDB (in memory, one set of databases per page) ----
let databases = null; // set for each page
const idb = I.lib('IDBKeyRange IDBRequest IDBOpenDBRequest IDBTransaction IDBObjectStore IDBIndex IDBCursor IDBCursorWithValue IDBDatabase IDBFactory', () => {
const dataErr = m => ex(m || 'The parameter is not a valid key.', 'DataError');
function toKey(v, seen = new Set()) {
  if (typeof v === 'number') { if (isNaN(v)) throw dataErr(); return v; }
  if (typeof v === 'string') return v;
  if (v instanceof Date) { if (isNaN(v.getTime())) throw dataErr(); return new Date(v.getTime()); }
  if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) return bytesOf(v).slice().buffer;
  if (Array.isArray(v)) { if (seen.has(v)) throw dataErr(); seen.add(v); const out = Array.from(v, x => toKey(x, seen)); seen.delete(v); return out; }
  throw dataErr();
}
const rank = k => typeof k === 'number' ? 1 : k instanceof Date ? 2 : typeof k === 'string' ? 3 : k instanceof ArrayBuffer ? 4 : 5;
function cmp(a, b) {
  const ra = rank(a), rb = rank(b);
  if (ra !== rb) return ra < rb ? -1 : 1;
  if (ra === 4) { a = new Uint8Array(a); b = new Uint8Array(b); }
  if (ra >= 4) { const n = Math.min(a.length, b.length); for (let i = 0; i < n; i++) { const c = ra === 5 ? cmp(a[i], b[i]) : a[i] - b[i]; if (c) return c < 0 ? -1 : 1; } return a.length === b.length ? 0 : a.length < b.length ? -1 : 1; }
  if (ra === 2) { a = a.getTime(); b = b.getTime(); }
  return a < b ? -1 : a > b ? 1 : 0;
}
class IDBKeyRange {
  #r; constructor(k, l, u, lo, uo) { illegal(k); this.#r = [l, u, lo, uo]; }
  get lower() { return this.#r[0]; } get upper() { return this.#r[1]; } get lowerOpen() { return this.#r[2]; } get upperOpen() { return this.#r[3]; }
  static only(v) { need(1, arguments, "only' on 'IDBKeyRange"); v = toKey(v); return new IDBKeyRange(KEY, v, v, false, false); }
  static lowerBound(v, open = false) { return new IDBKeyRange(KEY, toKey(v), undefined, !!open, true); }
  static upperBound(v, open = false) { return new IDBKeyRange(KEY, undefined, toKey(v), true, !!open); }
  static bound(l, u, lo = false, uo = false) { l = toKey(l); u = toKey(u); const c = cmp(l, u); if (c > 0 || (c === 0 && (lo || uo))) throw dataErr('The lower key is greater than the upper key.'); return new IDBKeyRange(KEY, l, u, !!lo, !!uo); }
  includes(v) { v = toKey(v); const [l, u, lo, uo] = this.#r; if (l !== undefined) { const c = cmp(v, l); if (c < 0 || (c === 0 && lo)) return false; } if (u !== undefined) { const c = cmp(v, u); if (c > 0 || (c === 0 && uo)) return false; } return true; }
}
const toRange = (q, required) => { if (q === undefined || q === null) { if (required) throw dataErr('No key or key range specified.'); return null; } return q instanceof IDBKeyRange ? q : IDBKeyRange.only(q); };
const pathOk = p => typeof p === 'string' && (p === '' || p.split('.').every(s => /^[\p{ID_Start}$_][\p{ID_Continue}$\u200c\u200d]*$/u.test(s)));
function readPath(v, path) {
  if (Array.isArray(path)) { const out = []; for (const p of path) { const x = readPath(v, p); if (x === undefined) return undefined; out.push(x); } return out; }
  if (path === '') return v;
  for (const p of path.split('.')) { if (v === null || v === undefined) return undefined; if (typeof v !== 'object' && !(typeof v === 'string' && p === 'length')) return undefined; v = v[p]; }
  return v;
}
function writePath(v, path, key) { const ps = path.split('.'); for (const p of ps.slice(0, -1)) { if (!Real.hasOwn(v, p)) v[p] = {}; v = v[p]; if (typeof v !== 'object' || v === null) throw dataErr('Could not inject the generated key.'); } v[ps.at(-1)] = key; }
// Sorted record list. Store records: {k, v}. Index records: {k, p} ordered by k then p.
const order = (r, k, p) => cmp(r.k, k) || (p === undefined ? 0 : cmp(r.p, p));
function lowerIdx(list, k, p) { let a = 0, b = list.length; while (a < b) { const m = (a + b) >> 1; if (order(list[m], k, p) < 0) a = m + 1; else b = m; } return a; }
function span(list, range) {
  if (!range) return [0, list.length];
  let a = 0, b = list.length;
  if (range.lower !== undefined) { a = lowerIdx(list, range.lower); if (range.lowerOpen) while (a < list.length && cmp(list[a].k, range.lower) === 0) a++; }
  if (range.upper !== undefined) { b = lowerIdx(list, range.upper); if (!range.upperOpen) while (b < list.length && cmp(list[b].k, range.upper) === 0) b++; }
  return [a, Math.max(a, b)];
}
const indexKeys = (ix, v) => { let k; try { k = readPath(v, ix.keyPath); } catch { return []; } if (k === undefined) return []; if (ix.multiEntry && Array.isArray(k)) { const out = []; for (const x of k) try { const y = toKey(x); if (!out.some(z => cmp(z, y) === 0)) out.push(y); } catch {} return out; } try { return [toKey(k)]; } catch { return []; } };
function removeRecord(store, i, undo) {
  const [rec] = store.list.splice(i, 1);
  for (const ix of store.indexes.values()) for (const k of indexKeys(ix, rec.v)) { const j = lowerIdx(ix.list, k, rec.k); if (j < ix.list.length && order(ix.list[j], k, rec.k) === 0) ix.list.splice(j, 1); }
  undo?.push(() => insertRecord(store, rec));
}
function insertRecord(store, rec, undo) {
  store.list.splice(lowerIdx(store.list, rec.k), 0, rec);
  for (const ix of store.indexes.values()) for (const k of indexKeys(ix, rec.v)) ix.list.splice(lowerIdx(ix.list, k, rec.k), 0, { k, p: rec.k });
  undo?.push(() => { const i = lowerIdx(store.list, rec.k); if (i < store.list.length && cmp(store.list[i].k, rec.k) === 0) removeRecord(store, i); });
}
const conflict = (ix, rec) => ix.unique && indexKeys(ix, rec.v).some(k => { for (let j = lowerIdx(ix.list, k); j < ix.list.length && cmp(ix.list[j].k, k) === 0; j++) if (cmp(ix.list[j].p, rec.k) !== 0) return true; return false; });
const constraint = m => ex(m, 'ConstraintError');
const names = l => { l = [...l].sort(); Real.defineProperties(l, { contains: { value(n) { return l.includes(String(n)); } }, item: { value(i) { return l[i] ?? null; } } }); return l; };
// Events bubble request -> transaction -> database.
function fireIdb(target, type, bubbles, cancelable, chain, e = trusted(Event, type, { bubbles, cancelable })) {
  let threw = false;
  const onErr = () => { threw = true; };
  Real.defineProperty(e, 'target', { value: target, configurable: true });
  let stopped = false; const sp = e.stopPropagation; def(e, 'stopPropagation', function () { stopped = true; sp.call(e); });
  G.addEventListener('error', onErr);
  try { fire(target, e); if (bubbles) for (const t of chain) { if (stopped) break; fire(t, e); } } finally { G.removeEventListener('error', onErr); }
  return { ok: !e.defaultPrevented, threw };
}
class IDBRequest extends EventTarget {
  #s = { done: false, result: undefined, error: null, source: null, tx: null };
  constructor(k, source, tx) { illegal(k); super(); this.#s.source = source; this.#s.tx = tx; }
  static { reqState = r => r.#s; }
  get result() { if (!this.#s.done) throw ex("Failed to read the 'result' property from 'IDBRequest': The request has not finished.", 'InvalidStateError'); return this.#s.result; }
  get error() { if (!this.#s.done) throw ex("Failed to read the 'error' property from 'IDBRequest': The request has not finished.", 'InvalidStateError'); return this.#s.error; }
  get source() { return this.#s.source; } get transaction() { return this.#s.tx; } get readyState() { return this.#s.done ? 'done' : 'pending'; }
}
var reqState; // assigned by the static block above
eventHandlers(IDBRequest.prototype, ['success', 'error']);
class IDBOpenDBRequest extends IDBRequest { }
eventHandlers(IDBOpenDBRequest.prototype, ['blocked', 'upgradeneeded']);
class IDBTransaction extends EventTarget {
  #t;
  constructor(k, db, scope, mode, durability) { illegal(k); super(); this.#t = { tx: this, db, scope, mode, durability, queue: [], undo: [], done: false, started: false, error: null, stores: new Map(), commit: false, open: null, scheduled: false }; }
  static { txState = t => t.#t; }
  get db() { return this.#t.db; } get mode() { return this.#t.mode; } get durability() { return this.#t.durability; } get error() { return this.#t.error; }
  get objectStoreNames() { return names(this.#t.mode === 'versionchange' ? dbState(this.#t.db).data.stores.keys() : this.#t.scope); }
  objectStore(name) {
    name = String(name); const t = this.#t; if (t.done) throw ex('The transaction has finished.', 'InvalidStateError');
    const s = dbState(t.db).data.stores.get(name);
    if (!s || (t.mode !== 'versionchange' && !t.scope.includes(name))) throw ex(`Failed to execute 'objectStore' on 'IDBTransaction': The specified object store was not found.`, 'NotFoundError');
    let o = t.stores.get(s); if (!o) t.stores.set(s, o = new IDBObjectStore(KEY, s, this)); return o;
  }
  abort() { const t = this.#t; if (t.done) throw ex('The transaction has already finished.', 'InvalidStateError'); abortTx(t, null); }
  commit() { const t = this.#t; if (t.done || t.commit) throw ex('The transaction has already finished.', 'InvalidStateError'); t.commit = true; schedule(t); }
}
var txState, dbState;
eventHandlers(IDBTransaction.prototype, ['abort', 'complete', 'error']);
const liveTx = t => { if (t.done || t.commit) throw ex('The transaction has finished.', 'TransactionInactiveError'); };
function request(t, source, run) { liveTx(t); const r = new IDBRequest(KEY, source, t.tx); t.queue.push({ r, run }); schedule(t); return r; }
function schedule(t) { if (t.scheduled || t.done) return; t.scheduled = true; task(() => { t.scheduled = false; step(t); }); }
const overlaps = (a, b) => a.mode === 'versionchange' || b.mode === 'versionchange' || ((a.mode !== 'readonly' || b.mode !== 'readonly') && a.scope.some(s => b.scope.includes(s)));
function step(t) {
  if (t.done) return;
  const data = dbState(t.db).data;
  if (!t.started) { for (const o of data.txs) { if (o === t) break; if (overlaps(o, t)) return; } t.started = true; }
  const job = t.queue.shift();
  if (!job) return finish(t);
  const s = reqState(job.r); let error = null;
  try { s.result = job.run(); } catch (e) { error = e; s.result = undefined; }
  s.done = true; s.error = error;
  const res = error ? fireIdb(job.r, 'error', true, true, [t.tx, t.db]) : fireIdb(job.r, 'success', false, false, []);
  if (!t.done) { if (res.threw) abortTx(t, ex('Uncaught exception in event handler.', 'AbortError')); else if (error && res.ok) abortTx(t, error); else schedule(t); }
}
function release(t) { const data = dbState(t.db).data; data.txs = data.txs.filter(o => o !== t); for (const o of data.txs) if (!o.started) schedule(o); }
function finish(t) { t.done = true; release(t); fireIdb(t.tx, 'complete', false, false, []); t.open?.(null); if (dbState(t.db).closed) data_closed(t.db); }
function abortTx(t, error) {
  t.done = true; t.error = error;
  for (let i = t.undo.length - 1; i >= 0; i--) t.undo[i]();
  const pending = t.queue; t.queue = [];
  task(() => {
    for (const { r } of pending) { const s = reqState(r); s.done = true; s.error = ex('The transaction was aborted.', 'AbortError'); fireIdb(r, 'error', true, true, [t.tx, t.db]); }
    release(t); fireIdb(t.tx, 'abort', true, false, [t.db]); t.open?.(error || ex('The transaction was aborted.', 'AbortError'));
  });
}
const writable = t => { liveTx(t); if (t.mode === 'readonly') throw ex('The transaction is read-only.', 'ReadOnlyError'); };
const upgrading = t => { if (t.mode !== 'versionchange') throw ex('The database is not running a version change transaction.', 'InvalidStateError'); liveTx(t); };
const limitOf = n => n === undefined ? Infinity : (n >>> 0) || Infinity;
const getAllArgs = (q, n) => q !== null && typeof q === 'object' && !(q instanceof IDBKeyRange) && !(q instanceof Date) && !Array.isArray(q) && !(q instanceof ArrayBuffer) && !ArrayBuffer.isView(q) ? [toRange(q.query), limitOf(q.count), q.direction || 'next'] : [toRange(q), limitOf(n), 'next'];
const slice = (list, [range, n, dir]) => { const [a, b] = span(list, range); const l = dir.startsWith('prev') ? list.slice(a, b).reverse() : list.slice(a, b); return l.length > n ? l.slice(0, n) : l; };
class IDBObjectStore {
  #s; #tx; #t; #ix = new Map();
  constructor(k, s, tx) { illegal(k); this.#s = s; this.#tx = tx; this.#t = txState(tx); }
  static { storeState = o => o.#s; }
  #alive() { if (this.#s.deleted) throw ex('The object store has been deleted.', 'InvalidStateError'); }
  get name() { return this.#s.name; }
  set name(v) { v = String(v); upgrading(this.#t); const m = dbState(this.#t.db).data.stores; if (v === this.#s.name) return; if (m.has(v)) throw constraint('An object store with the specified name already exists.'); const old = this.#s.name; m.delete(old); m.set(v, this.#s); this.#s.name = v; this.#t.undo.push(() => { m.delete(v); m.set(old, this.#s); this.#s.name = old; }); }
  get keyPath() { return this.#s.keyPath; } get autoIncrement() { return this.#s.auto; } get transaction() { return this.#tx; } get indexNames() { return names(this.#s.indexes.keys()); }
  #put(value, key, overwrite) {
    this.#alive(); writable(this.#t); const s = this.#s; const copy = clone(value);
    if (key !== undefined) { if (s.keyPath !== null) throw dataErr('The object store uses in-line keys and the key parameter was provided.'); key = toKey(key); }
    else if (s.keyPath !== null) { const k = readPath(copy, s.keyPath); if (k !== undefined) key = toKey(k); else if (!s.auto) throw dataErr("Evaluating the object store's key path did not yield a value."); else if (copy === null || typeof copy !== 'object') throw dataErr('Could not inject the generated key.'); }
    else if (!s.auto) throw dataErr('The object store uses out-of-line keys and has no key generator and the key parameter was not provided.');
    const t = this.#t;
    return request(t, this, () => {
      let k = key; const was = s.next;
      if (k === undefined) { if (s.next > 2 ** 53) throw constraint('Key generator overflow.'); k = s.next++; if (s.keyPath !== null) writePath(copy, s.keyPath, k); t.undo.push(() => { s.next = was; }); }
      else if (s.auto && typeof k === 'number' && k >= s.next) { s.next = Math.floor(k) + 1; t.undo.push(() => { s.next = was; }); }
      const rec = { k, v: copy }, i = lowerIdx(s.list, k), exists = i < s.list.length && cmp(s.list[i].k, k) === 0;
      if (exists && !overwrite) throw constraint('Key already exists in the object store.');
      for (const ix of s.indexes.values()) if (conflict(ix, rec)) throw constraint(`Unable to add key to index '${ix.name}': at least one key does not satisfy the uniqueness requirements.`);
      if (exists) removeRecord(s, i, t.undo);
      insertRecord(s, rec, t.undo); return k;
    });
  }
  add(value, key) { need(1, arguments, "add' on 'IDBObjectStore"); return this.#put(value, key, false); }
  put(value, key) { need(1, arguments, "put' on 'IDBObjectStore"); return this.#put(value, key, true); }
  delete(query) { need(1, arguments, "delete' on 'IDBObjectStore"); this.#alive(); writable(this.#t); const r = toRange(query, true), s = this.#s, t = this.#t; return request(t, this, () => { const [a, b] = span(s.list, r); for (let i = b - 1; i >= a; i--) removeRecord(s, i, t.undo); }); }
  clear() { this.#alive(); writable(this.#t); const s = this.#s, t = this.#t; return request(t, this, () => { const old = s.list, ixs = [...s.indexes.values()].map(ix => [ix, ix.list]); s.list = []; for (const [ix] of ixs) ix.list = []; t.undo.push(() => { s.list = old; for (const [ix, l] of ixs) ix.list = l; }); }); }
  #read(f) { this.#alive(); return request(this.#t, this, f); }
  get(query) { need(1, arguments, "get' on 'IDBObjectStore"); const r = toRange(query, true); return this.#read(() => { const [a, b] = span(this.#s.list, r); return a < b ? clone(this.#s.list[a].v) : undefined; }); }
  getKey(query) { need(1, arguments, "getKey' on 'IDBObjectStore"); const r = toRange(query, true); return this.#read(() => { const [a, b] = span(this.#s.list, r); return a < b ? clone(this.#s.list[a].k) : undefined; }); }
  getAll(query, count) { const q = getAllArgs(query, count); return this.#read(() => slice(this.#s.list, q).map(x => clone(x.v))); }
  getAllKeys(query, count) { const q = getAllArgs(query, count); return this.#read(() => slice(this.#s.list, q).map(x => clone(x.k))); }
  count(query) { const r = toRange(query); return this.#read(() => { const [a, b] = span(this.#s.list, r); return b - a; }); }
  openCursor(query, direction = 'next') { this.#alive(); return openCursor(this.#t, this, this.#s, null, toRange(query), direction, true); }
  openKeyCursor(query, direction = 'next') { this.#alive(); return openCursor(this.#t, this, this.#s, null, toRange(query), direction, false); }
  createIndex(name, keyPath, options = {}) {
    need(2, arguments, "createIndex' on 'IDBObjectStore"); this.#alive(); const t = this.#t, s = this.#s; upgrading(t); name = String(name);
    if (s.indexes.has(name)) throw constraint('An index with the specified name already exists.');
    keyPath = Array.isArray(keyPath) ? keyPath.map(String) : String(keyPath);
    if (Array.isArray(keyPath) ? !keyPath.length || !keyPath.every(pathOk) : !pathOk(keyPath)) throw ex('The keyPath argument contains an invalid key path.', 'SyntaxError');
    if (Array.isArray(keyPath) && options?.multiEntry) throw ex('The keyPath argument was an array and the multiEntry option is true.', 'InvalidAccessError');
    const ix = { name, keyPath, unique: !!options?.unique, multiEntry: !!options?.multiEntry, list: [] };
    s.indexes.set(name, ix); t.undo.push(() => s.indexes.delete(name));
    t.queue.push({ r: new IDBRequest(KEY, null, t.tx), run: () => { const l = []; for (const r of s.list) for (const k of indexKeys(ix, r.v)) l.push({ k, p: r.k }); l.sort((a, b) => order(a, b.k, b.p)); if (ix.unique) for (let i = 1; i < l.length; i++) if (cmp(l[i - 1].k, l[i].k) === 0) throw constraint(`Unable to add key to index '${name}': at least one key does not satisfy the uniqueness requirements.`); ix.list = l; } });
    schedule(t); return this.index(name);
  }
  deleteIndex(name) { this.#alive(); upgrading(this.#t); name = String(name); const s = this.#s, ix = s.indexes.get(name); if (!ix) throw ex('The specified index was not found.', 'NotFoundError'); s.indexes.delete(name); ix.deleted = true; this.#t.undo.push(() => { s.indexes.set(name, ix); ix.deleted = false; }); }
  index(name) { this.#alive(); if (this.#t.done) throw ex('The transaction has finished.', 'InvalidStateError'); const ix = this.#s.indexes.get(String(name)); if (!ix) throw ex("Failed to execute 'index' on 'IDBObjectStore': The specified index was not found.", 'NotFoundError'); let o = this.#ix.get(ix); if (!o) this.#ix.set(ix, o = new IDBIndex(KEY, ix, this)); return o; }
}
var storeState;
class IDBIndex {
  #i; #o; #s; #t;
  constructor(k, ix, store) { illegal(k); this.#i = ix; this.#o = store; this.#s = storeState(store); this.#t = txState(store.transaction); }
  get name() { return this.#i.name; } get keyPath() { return this.#i.keyPath; } get unique() { return this.#i.unique; } get multiEntry() { return this.#i.multiEntry; } get objectStore() { return this.#o; }
  #read(f) { if (this.#i.deleted || this.#s.deleted) throw ex('The index has been deleted.', 'InvalidStateError'); return request(this.#t, this, f); }
  #val(r) { return clone(this.#s.list[lowerIdx(this.#s.list, r.p)].v); }
  get(query) { need(1, arguments, "get' on 'IDBIndex"); const r = toRange(query, true); return this.#read(() => { const [a, b] = span(this.#i.list, r); return a < b ? this.#val(this.#i.list[a]) : undefined; }); }
  getKey(query) { need(1, arguments, "getKey' on 'IDBIndex"); const r = toRange(query, true); return this.#read(() => { const [a, b] = span(this.#i.list, r); return a < b ? clone(this.#i.list[a].p) : undefined; }); }
  getAll(query, count) { const q = getAllArgs(query, count); return this.#read(() => slice(this.#i.list, q).map(x => this.#val(x))); }
  getAllKeys(query, count) { const q = getAllArgs(query, count); return this.#read(() => slice(this.#i.list, q).map(x => clone(x.p))); }
  count(query) { const r = toRange(query); return this.#read(() => { const [a, b] = span(this.#i.list, r); return b - a; }); }
  openCursor(query, direction = 'next') { return openCursor(this.#t, this, this.#s, this.#i, toRange(query), direction, true); }
  openKeyCursor(query, direction = 'next') { return openCursor(this.#t, this, this.#s, this.#i, toRange(query), direction, false); }
}
class IDBCursor {
  #c; constructor(k, c) { illegal(k); this.#c = c; }
  static { curState = o => o.#c; }
  get source() { return this.#c.source; } get direction() { return this.#c.dir; } get key() { return this.#c.key; } get primaryKey() { return this.#c.pk; } get request() { return this.#c.req; }
  #go(f) { const c = this.#c; liveTx(c.t); if (!c.ready) throw ex('The cursor is being iterated or has iterated past its end.', 'InvalidStateError'); c.ready = false; const s = reqState(c.req); s.done = false; c.t.queue.push({ r: c.req, run: f }); schedule(c.t); }
  continue(key) { const c = this.#c; if (key !== undefined) { key = toKey(key); const d = cmp(key, c.key); if (c.dir.startsWith('next') ? d <= 0 : d >= 0) throw dataErr('The parameter is not past the current cursor position.'); } this.#go(() => moveCursor(c, 1, key)); }
  continuePrimaryKey(key, pk) { const c = this.#c; if (!c.ix || c.dir.endsWith('unique')) throw ex('The cursor source is not an index or the direction is unique.', 'InvalidAccessError'); key = toKey(key); pk = toKey(pk); this.#go(() => moveCursor(c, 1, key, pk)); }
  advance(count) { count = Math.trunc(Number(count)); if (!(count > 0)) throw new TypeError("Failed to execute 'advance' on 'IDBCursor': A count argument with value 0 (zero) was supplied, must be greater than 0."); this.#go(() => moveCursor(this.#c, count)); }
  update(value) { need(1, arguments, "update' on 'IDBCursor"); const c = this.#c, st = c.ix ? c.source.objectStore : c.source; writable(c.t); if (!c.ready || !c.values) throw ex('The cursor has no value.', 'InvalidStateError'); if (c.store.keyPath !== null) { const k = readPath(value, c.store.keyPath); if (k === undefined || cmp(toKey(k), c.pk)) throw dataErr("The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key."); return st.put(value); } return st.put(value, c.pk); }
  delete() { const c = this.#c; writable(c.t); if (!c.ready || !c.values) throw ex('The cursor has no value.', 'InvalidStateError'); return (c.ix ? c.source.objectStore : c.source).delete(c.pk); }
}
var curState;
class IDBCursorWithValue extends IDBCursor { get value() { return curState(this).value; } }
function openCursor(t, source, store, ix, range, dir, values) {
  if (!['next', 'nextunique', 'prev', 'prevunique'].includes(dir)) throw new TypeError(`The provided value '${dir}' is not a valid enum value of type IDBCursorDirection.`);
  const c = { t, source, store, ix, range, dir, values, key: undefined, pk: undefined, value: undefined, ready: false, req: null, obj: null };
  c.obj = new (values ? IDBCursorWithValue : IDBCursor)(KEY, c); c.req = request(t, source, () => moveCursor(c, 1)); return c.req;
}
function moveCursor(c, n, toK, toP) {
  const list = c.ix ? c.ix.list : c.store.list, pkOf = r => c.ix ? r.p : r.k, fwd = c.dir.startsWith('next'), uniq = c.dir.endsWith('unique');
  let found = null;
  while (n-- > 0) {
    const [a, b] = span(list, c.range); let i;
    if (c.key === undefined) i = fwd ? a : b - 1;
    else if (fwd) { i = lowerIdx(list, c.key, c.ix ? c.pk : undefined); while (i < b && (uniq ? cmp(list[i].k, c.key) <= 0 : cmp(list[i].k, c.key) === 0 && cmp(pkOf(list[i]), c.pk) <= 0)) i++; if (i < a) i = a; }
    else { i = lowerIdx(list, c.key, c.ix && !uniq ? c.pk : undefined) - 1; if (i >= b) i = b - 1; }
    if (toK !== undefined) while (i >= a && i < b) { const d = cmp(list[i].k, toK), p = toP === undefined || d !== 0 ? 0 : cmp(pkOf(list[i]), toP); if (fwd ? d > 0 || (d === 0 && p >= 0) : d < 0 || (d === 0 && p <= 0)) break; i += fwd ? 1 : -1; }
    if (!(i >= a && i < b)) { c.ready = false; c.key = c.pk = c.value = undefined; return null; }
    if (uniq && !fwd) i = Math.max(a, lowerIdx(list, list[i].k));
    found = list[i]; c.key = found.k; c.pk = pkOf(found);
  }
  c.key = clone(found.k); c.pk = clone(pkOf(found));
  if (c.values) c.value = clone(c.ix ? c.store.list[lowerIdx(c.store.list, found.p)].v : found.v);
  c.ready = true; return c.obj;
}
class IDBDatabase extends EventTarget {
  #d; constructor(k, data) { illegal(k); super(); this.#d = { data, closed: false }; data.conns.add(this); }
  static { dbState = d => d.#d; }
  get name() { return this.#d.data.name; } get version() { return this.#d.data.version; } get objectStoreNames() { return names(this.#d.data.stores.keys()); }
  transaction(scope, mode = 'readonly', options) {
    need(1, arguments, "transaction' on 'IDBDatabase"); const d = this.#d;
    if (d.data.txs.some(t => t.mode === 'versionchange' && t.db === this)) throw ex('A version change transaction is running.', 'InvalidStateError');
    if (d.closed) throw ex('The database connection is closing.', 'InvalidStateError');
    scope = typeof scope === 'string' ? [scope] : [...new Set(Array.from(scope, String))];
    for (const s of scope) if (!d.data.stores.has(s)) throw ex("Failed to execute 'transaction' on 'IDBDatabase': One of the specified object stores was not found.", 'NotFoundError');
    if (!scope.length) throw ex('The storeNames parameter was empty.', 'InvalidAccessError');
    if (mode !== 'readonly' && mode !== 'readwrite') throw new TypeError(`The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`);
    const tx = new IDBTransaction(KEY, this, scope, mode, options?.durability || 'default'); d.data.txs.push(txState(tx)); schedule(txState(tx)); return tx;
  }
  #up() { const t = this.#d.data.txs.find(t => t.mode === 'versionchange' && t.db === this); if (!t) throw ex('The database is not running a version change transaction.', 'InvalidStateError'); liveTx(t); return t; }
  createObjectStore(name, options = {}) {
    need(1, arguments, "createObjectStore' on 'IDBDatabase"); const t = this.#up(), m = this.#d.data.stores; name = String(name);
    let keyPath = options?.keyPath ?? null; const auto = !!options?.autoIncrement;
    if (keyPath !== null) { keyPath = Array.isArray(keyPath) ? keyPath.map(String) : String(keyPath); if (Array.isArray(keyPath) ? !keyPath.length || !keyPath.every(pathOk) : !pathOk(keyPath)) throw ex('The keyPath option is not a valid key path.', 'SyntaxError'); }
    if (m.has(name)) throw constraint(`Failed to execute 'createObjectStore' on 'IDBDatabase': An object store with the specified name already exists.`);
    if (auto && (keyPath === '' || Array.isArray(keyPath))) throw ex('The autoIncrement option was set but the keyPath option was empty or an array.', 'InvalidAccessError');
    m.set(name, { name, keyPath, auto, next: 1, list: [], indexes: new Map(), deleted: false }); t.undo.push(() => m.delete(name)); return t.tx.objectStore(name);
  }
  deleteObjectStore(name) { const t = this.#up(), m = this.#d.data.stores; name = String(name); const s = m.get(name); if (!s) throw ex('The specified object store was not found.', 'NotFoundError'); m.delete(name); s.deleted = true; t.undo.push(() => { m.set(name, s); s.deleted = false; }); }
  close() { this.#d.closed = true; data_closed(this); }
}
eventHandlers(IDBDatabase.prototype, ['abort', 'close', 'error', 'versionchange']);
function data_closed(db) { const { data } = dbState(db); if (data.txs.some(t => t.db === db)) return; data.conns.delete(db); if (!data.conns.size) for (const f of data.waiting.splice(0)) f(); }
class IDBFactory {
  constructor(k) { illegal(k); }
  #queue(name, f) { const q = databases.queues.get(name) || Promise.resolve(); const p = q.then(() => new Promise(done => task(() => f(done)))); databases.queues.set(name, p); }
  #exclusive(data, version, oldVersion, req, go) {
    for (const c of [...data.conns]) if (!dbState(c).closed) fireIdb(c, 'versionchange', false, false, [], trusted(IDBVersionChangeEvent, 'versionchange', { oldVersion, newVersion: version }));
    if (!data.conns.size) return go();
    task(() => { if (!data.conns.size) return go(); fireIdb(req, 'blocked', false, false, [], trusted(IDBVersionChangeEvent, 'blocked', { oldVersion, newVersion: version })); if (!data.conns.size) go(); else data.waiting.push(go); });
  }
  open(name, version) {
    need(1, arguments, "open' on 'IDBFactory"); name = String(name);
    if (version !== undefined) { version = Math.trunc(Number(version)); if (!(version >= 1 && version <= Number.MAX_SAFE_INTEGER)) throw new TypeError("Failed to execute 'open' on 'IDBFactory': The version provided must not be 0."); }
    if (cur[10] === 'null') throw ex("Failed to execute 'open' on 'IDBFactory': access to the Indexed Database API is denied in this context.", 'SecurityError');
    const req = new IDBOpenDBRequest(KEY, null, null), s = reqState(req);
    this.#queue(name, done => {
      const fail = error => { s.done = true; s.result = undefined; s.error = error; s.tx = null; fireIdb(req, 'error', true, true, []); done(); };
      let data = databases.map.get(name); const fresh = !data;
      if (fresh) databases.map.set(name, data = { name, version: 0, stores: new Map(), conns: new Set(), txs: [], waiting: [] });
      const old = data.version, next = version ?? (old || 1);
      if (next < old) return fail(ex(`The requested version (${next}) is less than the existing version (${old}).`, 'VersionError'));
      const ok = db => { s.done = true; s.result = db; s.error = null; s.tx = null; fireIdb(req, 'success', false, false, []); done(); };
      if (next === old) return ok(new IDBDatabase(KEY, data));
      this.#exclusive(data, next, old, req, () => {
        const db = new IDBDatabase(KEY, data), tx = new IDBTransaction(KEY, db, [], 'versionchange', 'default'), t = txState(tx);
        data.version = next; data.txs.push(t); t.started = true; t.undo.push(() => { data.version = old; });
        t.open = error => { if (error) { dbState(db).closed = true; data.conns.delete(db); if (fresh) databases.map.delete(name); return fail(ex('The connection was aborted.', 'AbortError')); } task(() => dbState(db).closed ? fail(ex('The connection was closed.', 'AbortError')) : ok(db)); };
        s.done = true; s.result = db; s.tx = tx;
        const r = fireIdb(req, 'upgradeneeded', false, false, [], trusted(IDBVersionChangeEvent, 'upgradeneeded', { oldVersion: old, newVersion: next }));
        if (r.threw && !t.done) abortTx(t, ex('Uncaught exception in event handler.', 'AbortError')); else schedule(t);
      });
    });
    return req;
  }
  deleteDatabase(name) {
    need(1, arguments, "deleteDatabase' on 'IDBFactory"); name = String(name); const req = new IDBOpenDBRequest(KEY, null, null), s = reqState(req);
    this.#queue(name, done => {
      const data = databases.map.get(name), old = data ? data.version : 0;
      const ok = () => { databases.map.delete(name); s.done = true; s.result = undefined; fireIdb(req, 'success', false, false, [], trusted(IDBVersionChangeEvent, 'success', { oldVersion: old, newVersion: null })); done(); };
      if (data) this.#exclusive(data, null, old, req, ok); else ok();
    });
    return req;
  }
  async databases() { return [...databases.map.values()].filter(d => d.version).map(d => ({ name: d.name, version: d.version })); }
  cmp(a, b) { need(2, arguments, "cmp' on 'IDBFactory"); return cmp(toKey(a), toKey(b)); }
}
return { IDBKeyRange, IDBRequest, IDBOpenDBRequest, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBDatabase, IDBFactory };
});

// ---- caches (in memory) ----
const cacheApi = I.lib('Cache CacheStorage', () => {
const toRequest = r => r instanceof G.Request ? r : new G.Request(r);
const cacheHit = (q, o, item) => {
  if (!o?.ignoreMethod && q.method !== 'GET') return false;
  let a = noHash(q.url), b = noHash(item.req.url); if (o?.ignoreSearch) { a = a.split('?')[0]; b = b.split('?')[0]; } if (a !== b) return false;
  const vary = o?.ignoreVary ? null : item.res.headers.get('vary'); return !vary || vary.split(',').every(h => { h = h.trim(); return h !== '*' && q.headers.get(h) === item.req.headers.get(h); });
};
class Cache {
  #l = []; constructor(k) { illegal(k); }
  #find(r, o) { if (r === undefined) return [...this.#l]; const q = toRequest(r); return this.#l.filter(i => cacheHit(q, o, i)); }
  async match(request, options) { return this.#find(request, options)[0]?.res.clone(); }
  async matchAll(request, options) { return this.#find(request, options).map(i => i.res.clone()); }
  async put(request, response) {
    const req = toRequest(request); if (req.method !== 'GET' || !/^https?:/.test(req.url)) throw new TypeError("Failed to execute 'put' on 'Cache': Request method or scheme is unsupported");
    if (response.status === 206) throw new TypeError("Failed to execute 'put' on 'Cache': Partial response (status code 206) is unsupported"); if (response.bodyUsed) throw new TypeError("Failed to execute 'put' on 'Cache': Response body is already used");
    const body = [101, 204, 205, 304].includes(response.status) ? null : await response.arrayBuffer(), res = new G.Response(body, { status: response.status, statusText: response.statusText, headers: response.headers });
    if (response.url) hide(res, 'url', response.url);
    this.#l = this.#l.filter(i => !cacheHit(req, null, i)); this.#l.push({ req, res });
  }
  async add(request) { return this.addAll([request]); }
  async addAll(requests) { const list = Array.from(requests, toRequest), all = await Promise.all(list.map(r => G.fetch(r))); if (all.some(r => !r.ok)) throw new TypeError("Failed to execute 'addAll' on 'Cache': Request failed"); for (let i = 0; i < list.length; i++) await this.put(list[i], all[i]); }
  async delete(request, options) { const hit = new Set(this.#find(request, options)); this.#l = this.#l.filter(i => !hit.has(i)); return hit.size > 0; }
  async keys(request, options) { return this.#find(request, options).map(i => i.req); }
}
class CacheStorage {
  #m = new Map(); constructor(k) { illegal(k); }
  async open(name) { name = String(name); let c = this.#m.get(name); if (!c) this.#m.set(name, c = new Cache(KEY)); return c; }
  async has(name) { return this.#m.has(String(name)); } async delete(name) { return this.#m.delete(String(name)); } async keys() { return [...this.#m.keys()]; }
  async match(request, options) { for (const [n, c] of this.#m) { if (options?.cacheName !== undefined && n !== options.cacheName) continue; const r = await c.match(request, options); if (r) return r; } return undefined; }
}

return { Cache, CacheStorage };
});

// ---- native looking functions ----
// Built-in functions are known by the script they come from (op.builtin): a list of them would cost memory in every page.
const isNativeCode = Function.prototype.toString;
let marked = null; // proxies have no script
I.markNative = f => { (marked ??= new WeakSet()).add(f); };
I.setLanguages = l => { env.languages = l; lazy.langs = undefined; };
const toStr = { toString() { return typeof this === 'function' && (op.builtin(this) || marked?.has(this)) ? `function ${this.name || ''}() { [native code] }` : Reflect.apply(isNativeCode, this, []); } }.toString;

// ---- Window ----
const Window = { Window: class extends EventTarget { constructor(k) { illegal(k); super(); } static { def(this, 'TEMPORARY', 0); def(this, 'PERSISTENT', 1); } } }.Window;
expose(Window);
// Elements with an id are readable as window.<id>. This object sits last in the lookup chain.
const windowProperties = new Proxy(Object.create(EventTarget.prototype), {
  get(t, k, r) { if (typeof k === 'string' && !(k in t)) { const e = named(k); if (e) return e; } return Reflect.get(t, k, r); },
  has(t, k) { return k in t || (typeof k === 'string' && !!named(k)); },
  getOwnPropertyDescriptor(t, k) { const e = typeof k === 'string' && !(k in t) ? named(k) : null; return e ? { value: e, writable: true, enumerable: false, configurable: true } : Reflect.getOwnPropertyDescriptor(t, k); },
  set(t, k, v, r) { return Reflect.defineProperty(r, k, { value: v, writable: true, enumerable: true, configurable: true }); },
  setPrototypeOf(t, p) { return p === Object.getPrototypeOf(t); },
});
const named = k => { if (!env || !k || !Real.hasOwn(G, 'document')) return null; const d = G.document; if (!d || !d.getElementById) return null; if (I.frameAt && /^\d+$/.test(k)) return I.frameAt(+k); const f = op.childNamed(k); if (f >= 0 && I.frameWindow) return I.frameWindow(I.wrap(f)); try { return d.getElementById(k); } catch { return null; } };
I.setWindowProto = () => { try { Object.setPrototypeOf(G, Window.prototype); } catch {} };
try { Object.setPrototypeOf(Window.prototype, windowProperties); } catch {}
I.setWindowProto();
if (!Real.hasOwn(G, 'addEventListener')) for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) {
  const f = EventTarget.prototype[k];
  def(Window.prototype, k, { [k](type, listener, options) { return Reflect.apply(f, this ?? G, arguments); } }[k]);
}
for (const k in windowFns) Real.defineProperty(G, k, { value: windowFns[k], writable: true, enumerable: true, configurable: true });
const GLOBAL_EVENTS = 'abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel canplay canplaythrough change click close contentvisibilityautostatechange contextmenu copy cuechange cut dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup mousewheel paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerrawupdate pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting webkitanimationend webkittransitionend wheel afterprint beforeprint beforeunload hashchange languagechange message messageerror offline online pagehide pagereveal pageshow pageswap popstate rejectionhandled storage unhandledrejection unload'.split(' ');
eventHandlers(G, GLOBAL_EVENTS);
const attr = (k, get, set, configurable = true) => Real.defineProperty(G, k, { get: Real.getOwnPropertyDescriptor({ get [k]() { return get(); } }, k).get, set: set === null ? undefined : Real.getOwnPropertyDescriptor({ set [k](v) { set ? set(v) : Real.defineProperty(G, k, { value: v, writable: true, enumerable: true, configurable: true }); } }, k).set, enumerable: true, configurable });
Real.defineProperty(G, 'window', { get: Real.getOwnPropertyDescriptor({ get window() { return G; } }, 'window').get, enumerable: true, configurable: true });
Real.defineProperty(G, 'top', { get: Real.getOwnPropertyDescriptor({ get top() { return I.topWindow ? I.topWindow() : G; } }, 'top').get, enumerable: true, configurable: true });
attr('self', () => G); attr('parent', () => G); attr('frames', () => G);
if (!has('length')) attr('length', () => G.document?.querySelectorAll ? G.document.querySelectorAll('iframe,frame').length : 0);
attr('frameElement', () => null, null); let opener = null; attr('opener', () => opener, v => { opener = v; });
attr('closed', () => I.windowGone?.() ?? false, null); attr('name', () => windowName, v => { windowName = String(v); op.frameName(windowName); }); let status = ''; attr('status', () => status, v => { status = String(v); });
Real.defineProperty(G, 'location', { get: Real.getOwnPropertyDescriptor({ get location() { return once('location', makeLocation); } }, 'location').get, set: Real.getOwnPropertyDescriptor({ set location(v) { once('location', makeLocation).href = v; } }, 'location').set, enumerable: true, configurable: true });
I.location = () => once('location', makeLocation);
attr('history', () => once('history', () => new History(KEY)), null);
attr('navigation', () => { if (!navApi) { navApi = new Navigation(KEY); navEntries = [newEntry()]; navIndex = 0; } return navApi; });
attr('navigator', () => once('navigator', () => new Navigator(KEY)), null); attr('clientInformation', () => G.navigator);
attr('localStorage', () => makeStorage('local'), null); attr('sessionStorage', () => makeStorage('session'), null);
attr('performance', () => performance); attr('crypto', () => once('crypto', () => new (webCrypto().Crypto)(KEY)), null);
attr('indexedDB', () => once('idb', () => new (idb().IDBFactory)(KEY)), null); attr('caches', () => { if (cur[10] === 'null') throw ex("Failed to read the 'caches' property from 'Window': Access is denied for this document.", 'SecurityError'); return once('caches', () => new (cacheApi().CacheStorage)(KEY)); }, null);
attr('screen', () => once('screen', () => new Screen(KEY))); attr('visualViewport', () => once('vv', () => new VisualViewport(KEY)));
attr('origin', () => cur[10]); attr('isSecureContext', () => cur[1] === 'https:' || cur[1] === 'file:' || /^(localhost|127\.\d+\.\d+\.\d+|\[::1\]|.*\.localhost)$/.test(cur[5]), null); attr('crossOriginIsolated', () => false, null); attr('originAgentCluster', () => false, null);
attr('innerWidth', () => view.w); attr('innerHeight', () => view.h); attr('outerWidth', () => view.w); attr('outerHeight', () => fingerprint().mobile ? view.h : view.h + 87); attr('devicePixelRatio', () => view.dpr);
attr('scrollX', () => scrollX); attr('scrollY', () => scrollY); attr('pageXOffset', () => scrollX); attr('pageYOffset', () => scrollY);
for (const k of ['screenX', 'screenY', 'screenLeft', 'screenTop']) attr(k, () => 0);
for (const k of ['locationbar', 'menubar', 'personalbar', 'scrollbars', 'statusbar', 'toolbar']) attr(k, () => once(k, () => new BarProp(KEY)));
const chrome = { app: { isInstalled: false, InstallState: { DISABLED: 'disabled', INSTALLED: 'installed', NOT_INSTALLED: 'not_installed' }, RunningState: { CANNOT_RUN: 'cannot_run', READY_TO_RUN: 'ready_to_run', RUNNING: 'running' }, getDetails() { return null; }, getIsInstalled() { return false; }, runningState() { return 'cannot_run'; } },
  csi() { return { startE: Math.round(timeOrigin), onloadT: Math.round(timeOrigin + (navTimes.loadEventEnd || 0)), pageT: op.now(), tran: 15 }; },
  loadTimes() { const s = timeOrigin / 1000; return { requestTime: s, startLoadTime: s, commitLoadTime: s, finishDocumentLoadTime: s + (navTimes.domContentLoadedEventEnd || 0) / 1000, finishLoadTime: s + (navTimes.loadEventEnd || 0) / 1000, firstPaintTime: 0, firstPaintAfterLoadTime: 0, navigationType: 'Other', wasFetchedViaSpdy: true, wasNpnNegotiated: true, npnNegotiatedProtocol: 'h2', wasAlternateProtocolAvailable: false, connectionInfo: 'h2' }; } };

def(Function.prototype, 'toString', toStr);
for (const k of Real.getOwnPropertyNames(G)) { const d = Real.getOwnPropertyDescriptor(G, k); if (typeof d.value === 'function' && d.value.prototype && /^class|^\s*\w+ extends/.test(Reflect.apply(isNativeCode, d.value, []))) platformObjects.add(d.value.prototype); }

I.platformClass = C => { platformObjects.add(C.prototype); }; I.earlyClasses?.splice(0).forEach(I.platformClass);

// Only touch devices have ontouch* attributes.
const touchAttrs = [];
for (const o of [G, G.Document?.prototype, G.Element?.prototype]) for (const k of ['ontouchstart', 'ontouchend', 'ontouchmove', 'ontouchcancel']) { const d = o && Real.getOwnPropertyDescriptor(o, k); if (d) { touchAttrs.push([o, k, d]); delete o[k]; } }
const initBefore = hooks.init;
hooks.init = e => {
  if (!e.worker) for (const k of ['window', 'top', 'location']) Real.defineProperty(G, k, { configurable: false }); // a worker removes them
  env = e; view = { w: e.width || 1280, h: e.height || 720, dpr: e.dpr || 1 };
  cur = op.urlParse(e.url, undefined) || op.urlParse('about:blank', undefined); if (e.frameOrigin) cur[10] = e.frameOrigin; I.url = cur[0]; I.env = e; windowName = e.frameName || '';
  const h = e.history; histLen = Math.max(1, h?.length || 1); histIdx = histLen - 1;
  state = h?.state ? (h.state instanceof Uint8Array ? op.deserialize(h.state) : h.state) : null;
  timeOrigin = op.wall() - op.now(); performance = new Performance(KEY); databases = { map: new Map(), queues: new Map() };
  if (!e.worker && /Chrome\//.test(e.userAgent || '') && !Real.hasOwn(G, 'chrome')) Real.defineProperty(G, 'chrome', { value: chrome, writable: true, enumerable: true, configurable: false });
  initBefore?.(e);
  if (e.emulate) I.emulated = e.emulate; touchable(hasTouch());
};
const hasTouch = () => I.emulated?.touch === undefined ? fingerprint().mobile : I.emulated.touch > 0;
const touchable = on => { for (const [o, k, d] of touchAttrs) if (Real.hasOwn(o, k) !== on) { if (on) Real.defineProperty(o, k, d); else delete o[k]; } };
// What a DevTools client pretends: { platform, touch, screen, orientation, focus: false = another tab is in front }
hooks.emulate = e => { const was = I.emulated?.focus === false; I.emulated = e; touchable(hasTouch()); if (was !== (e.focus === false)) fire(G, trusted(Event, was ? 'focus' : 'blur')); };
// Record the load phases for performance.timing without owning the DOM hooks.
I.platformReady = () => {
  const wrap = (name, before, after) => { const f = hooks[name]; if (!f) return; hooks[name] = function (...a) { const now = op.now(); before(now, a); try { return f.apply(this, a); } finally { after?.(op.now()); } }; };
  wrap('readyState', (t, a) => { 
    // Pages without scripts get their context after loading: only "complete" arrives.
    if (a[0] === 'complete' && navTimes.domInteractive === undefined) for (const k of ['domInteractive', 'domContentLoadedEventStart', 'domContentLoadedEventEnd', 'loadEventStart', 'loadEventEnd']) navTimes[k] = t;
    navTimes[a[0] === 'complete' ? 'domComplete' : 'domInteractive'] = t;
  });
  wrap('domContentLoaded', t => { navTimes.domContentLoadedEventStart = t; }, t => { navTimes.domContentLoadedEventEnd = t; });
  wrap('load', t => { navTimes.loadEventStart = t; }, t => { navTimes.loadEventEnd = t; });
};
I.platformReady();
