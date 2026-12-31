// Network and data classes: streams, Blob, FormData, fetch, XHR, WebSocket, EventSource, Worker, MessagePort.
// Natives are read from rl.op at call time only; nothing here touches per-page state while the snapshot is built.
'use strict';
// The real functions: some classes are made while the page runs, and pages replace these (zone.js)
const { defineProperty, defineProperties, getOwnPropertyDescriptors, getOwnPropertyDescriptor, getOwnPropertyNames, hasOwn } = globalThis.Object, Real = { defineProperty, defineProperties, getOwnPropertyDescriptors, getOwnPropertyDescriptor, getOwnPropertyNames, hasOwn };
// Pages replace globals (zone.js, core-js); keep the originals.
const { Object, Array, Map, Set, WeakMap, Promise, Symbol, JSON, Math, Date, Number, String, Error, TypeError, RangeError, RegExp, Reflect,
  Uint8Array, ArrayBuffer } = globalThis;
const op = rl.op, hooks = rl.hooks, I = rl.i;
const KEY = Symbol('internal');
const noop = () => {};
const EMPTY = new Uint8Array(0);
const EventTargetBase = globalThis.EventTarget;

const domError = (msg, name) => new (I.DOMException || globalThis.DOMException)(msg, name);
const quiet = p => { p.then(undefined, noop); return p; };
function defer() {
  const d = { promise: null, resolve: null, reject: null };
  d.promise = new Promise((a, b) => { d.resolve = a; d.reject = b; });
  return d;
}
const resolved = v => { const d = defer(); d.resolve(v); return d; };
const rejected = e => { const d = defer(); d.reject(e); quiet(d.promise); return d; };

const bootTimeout = globalThis.setTimeout, bootClear = globalThis.clearTimeout;
const later = (fn, ms) => (bootTimeout || globalThis.setTimeout)(fn, ms || 0);
const cancelLater = id => (bootClear || globalThis.clearTimeout)(id);
const task = fn => { if (I.task) I.task(fn); else later(fn, 0); };

/** For a class whose name on window is made by I.lib */
function pub(name, cls, consts) {
  for (const target of [cls.prototype, cls]) {
    for (const k of Real.getOwnPropertyNames(target)) {
      if (k === 'constructor' || k === 'prototype' || k === 'name' || k === 'length') continue;
      const d = Real.getOwnPropertyDescriptor(target, k);
      if (d.configurable && !d.enumerable) { d.enumerable = true; Real.defineProperty(target, k, d); }
    }
  }
  if (consts) for (const k in consts) {
    const d = { value: consts[k], enumerable: true };
    Real.defineProperty(cls, k, d); Real.defineProperty(cls.prototype, k, d);
  }
  Real.defineProperty(cls.prototype, Symbol.toStringTag, { value: name, configurable: true });
  return cls;
}
function expose(name, cls, consts) { pub(name, cls, consts); Real.defineProperty(globalThis, name, { value: cls, writable: true, configurable: true }); return cls; }

// Trusted events and on<event> attributes come from 10-dom.js.
const { Event, ProgressEvent, MessageEvent, CloseEvent, ErrorEvent } = globalThis;
const fire = (target, type, init, Class = Event) => I.fireEvent(target, type, init, Class);
const handlers = (cls, names) => I.defineHandlers(cls.prototype, names);
const progress = (target, type, loaded, total) =>
  fire(target, type, { lengthComputable: total > 0, loaded, total }, ProgressEvent);

function toBytes(v) {
  if (v instanceof Uint8Array) return v;
  if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  return new Uint8Array(v);
}
const isBuffer = v => ArrayBuffer.isView(v) || v instanceof ArrayBuffer ||
  (typeof SharedArrayBuffer !== 'undefined' && v instanceof SharedArrayBuffer);
function concat(chunks, total) {
  if (chunks.length === 1) return chunks[0];
  if (chunks.length === 0) return EMPTY;
  if (total === undefined) { total = 0; for (const c of chunks) total += c.byteLength; }
  const out = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) { out.set(c, at); at += c.byteLength; }
  return out;
}
const ownBuffer = b => b.byteOffset === 0 && b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer;
const utf8 = s => op.utf8Encode(s);
const text = b => b.byteLength ? op.decode('utf-8', b, false, false) : '';
function latin1(b) {
  let s = '';
  for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode.apply(null, b.subarray(i, i + 8192));
  return s;
}
function fromLatin1(s) {
  const b = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) b[i] = s.charCodeAt(i);
  return b;
}

// ---------------------------------------------------------------- ReadableStream
let rsOf, isRS;

function rsNew() {
  return { state: 'readable', err: undefined, reader: null, queue: [], qsize: 0, hwm: 1, sizeFn: null, reqs: [], byte: false,
    auto: 0, started: false, closing: false, pulling: false, again: false, disturbed: false, pullFn: null, cancelFn: null, ctrl: null };
}
const rsDesired = s => s.state === 'errored' ? null : s.state === 'closed' ? 0 : s.hwm - s.qsize;
function rsStart(s, start) {
  const r = start ? start(s.ctrl) : undefined;
  Promise.resolve(r).then(() => { s.started = true; rsPull(s); }, e => rsError(s, e));
}
function rsPull(s) {
  if (s.state !== 'readable' || !s.started || s.closing || !s.pullFn || !(s.reqs.length > 0 || rsDesired(s) > 0)) return;
  if (s.pulling) { s.again = true; return; }
  s.pulling = true;
  let p;
  try { p = s.pullFn(s.ctrl); } catch (e) { rsError(s, e); return; }
  Promise.resolve(p).then(() => { s.pulling = false; if (s.again) { s.again = false; rsPull(s); } }, e => rsError(s, e));
}
function rsEnqueue(s, chunk) {
  if (s.closing || s.state !== 'readable') throw new TypeError('Cannot enqueue a chunk into a stream that is closed or errored');
  if (s.byte) {
    s.queue.push({ v: chunk, n: chunk.byteLength }); s.qsize += chunk.byteLength;
    rsFill(s);
  } else if (s.reqs.length) s.reqs.shift().ok(chunk);
  else {
    let n = 1;
    if (s.sizeFn) {
      try {
        n = Number(s.sizeFn(chunk));
        if (!(n >= 0) || n === Infinity) throw new RangeError('The chunk size must be a finite, non-negative number');
      } catch (e) { rsError(s, e); throw e; }
    }
    s.queue.push({ v: chunk, n }); s.qsize += n;
  }
  rsPull(s);
}
function viewDone(req) { return new req.view.constructor(req.view.buffer, req.view.byteOffset, req.filled / (req.view.BYTES_PER_ELEMENT || 1)); }
/// Byte streams: hands queued bytes to waiting reads.
function rsFill(s) {
  while (s.reqs.length && s.queue.length) {
    const req = s.reqs[0];
    if (!req.view) {
      const { v } = s.queue.shift(); s.qsize -= v.byteLength; s.reqs.shift(); req.ok(v);
      continue;
    }
    const dst = new Uint8Array(req.view.buffer, req.view.byteOffset, req.view.byteLength);
    while (s.queue.length && req.filled < dst.length) {
      const head = s.queue[0].v, n = Math.min(head.byteLength, dst.length - req.filled);
      dst.set(head.subarray(0, n), req.filled);
      req.filled += n; s.qsize -= n;
      if (n === head.byteLength) s.queue.shift(); else s.queue[0].v = head.subarray(n);
    }
    if (!rsFinishView(s, req)) break;
  }
  if (s.closing && !s.queue.length) rsClose(s);
}
function rsFinishView(s, req) {
  const el = req.view.BYTES_PER_ELEMENT || 1;
  if (req.filled < req.min) return false;
  const extra = req.filled % el;
  if (extra) {
    const at = req.view.byteOffset + req.filled - extra;
    s.queue.unshift({ v: new Uint8Array(req.view.buffer.slice(at, at + extra)), n: extra });
    s.qsize += extra; req.filled -= extra;
  }
  s.reqs.shift(); req.ok(viewDone(req));
  return true;
}
function rsClose(s) {
  if (s.state !== 'readable') return;
  s.state = 'closed'; s.queue = []; s.qsize = 0; s.pullFn = null;
  const reqs = s.reqs; s.reqs = [];
  for (const r of reqs) r.end(r.view && !r.auto ? (r.filled = 0, viewDone(r)) : undefined);
  s.reader?.closed.resolve();
}
function rsCloseRequest(s) {
  if (s.closing || s.state !== 'readable') throw new TypeError('Cannot close a stream that is already closed or errored');
  if (s.queue.length) s.closing = true; else rsClose(s);
}
function rsError(s, e) {
  if (s.state !== 'readable') return;
  s.state = 'errored'; s.err = e; s.queue = []; s.qsize = 0; s.pullFn = null;
  const reqs = s.reqs; s.reqs = [];
  for (const r of reqs) r.fail(e);
  s.reader?.closed.reject(e);
}
function rsRead(s, req) {
  s.disturbed = true;
  if (s.state === 'errored') return req.fail(s.err);
  if (s.state === 'closed') return req.end(req.view && !req.auto ? (req.filled = 0, viewDone(req)) : undefined);
  if (s.byte) {
    if (!req.view && s.auto && !s.queue.length) { req.view = new Uint8Array(s.auto); req.filled = 0; req.min = 1; req.auto = true; }
    s.reqs.push(req);
    rsFill(s);
  } else if (s.queue.length) {
    const c = s.queue.shift(); s.qsize = Math.max(0, s.qsize - c.n);
    if (s.closing && !s.queue.length) rsClose(s); else rsPull(s);
    return req.ok(c.v);
  } else s.reqs.push(req);
  rsPull(s);
}
function rsCancel(s, reason) {
  s.disturbed = true;
  if (s.state === 'closed') return Promise.resolve();
  if (s.state === 'errored') return Promise.reject(s.err);
  const fn = s.cancelFn;
  rsClose(s);
  try { return Promise.resolve(fn ? fn(reason) : undefined).then(noop); } catch (e) { return Promise.reject(e); }
}
function rsLock(s) {
  if (s.reader) throw new TypeError('This stream is already locked to a reader');
  const r = { s, closed: s.state === 'closed' ? resolved() : s.state === 'errored' ? rejected(s.err) : defer() };
  quiet(r.closed.promise);
  return s.reader = r;
}
function rsRelease(r) {
  const s = r.s;
  if (!s) return;
  const e = new TypeError('The reader was released');
  const reqs = s.reqs; s.reqs = [];
  if (s.state === 'readable') r.closed.reject(e); else r.closed = rejected(e);
  quiet(r.closed.promise);
  s.reader = null; r.s = null;
  for (const q of reqs) q.fail(e);
}
/// Reads a whole stream into one Uint8Array.
function rsDrain(s) {
  rsLock(s);
  return new Promise((resolve, reject) => {
    const parts = [];
    const next = () => rsRead(s, req);
    const req = {
      ok(c) {
        if (!(c instanceof Uint8Array)) { const e = new TypeError('Body stream chunks must be Uint8Array'); reject(e); quiet(rsCancel(s, e)); return; }
        parts.push(c); Promise.resolve().then(next);
      },
      end() { resolve(concat(parts)); },
      fail: reject,
    };
    next();
  });
}
function rsInternal({ pull, cancel, hwm = 0, byte = false }) {
  const s = rsNew();
  s.byte = byte; s.hwm = hwm; s.pullFn = pull || null; s.cancelFn = cancel || null; s.started = true;
  s.ctrl = byte ? new ReadableByteStreamController(KEY, s) : new ReadableStreamDefaultController(KEY, s);
  return s;
}
function rsTee(s) {
  const r = rsLock(s);
  const gone = [false, false], reasons = [];
  const canceled = defer();
  let reading = false, again = false;
  const live = () => out.filter((_, i) => !gone[i]);
  const pull = () => {
    if (reading) { again = true; return; }
    reading = true;
    rsRead(s, {
      ok(c) {
        Promise.resolve().then(() => {
          reading = false;
          out.forEach((b, i) => { if (!gone[i] && b.state === 'readable') rsEnqueue(b, i && s.byte ? c.slice() : c); });
          if (again) { again = false; pull(); }
        });
      },
      end() { reading = false; for (const b of live()) if (b.state === 'readable' && !b.closing) rsCloseRequest(b); canceled.resolve(); },
      fail() { reading = false; },
    });
  };
  const mk = i => rsInternal({
    pull, hwm: s.byte ? 0 : 1, byte: s.byte,
    cancel(reason) {
      gone[i] = true; reasons[i] = reason;
      if (gone[0] && gone[1]) rsCancel(s, reasons).then(canceled.resolve, canceled.reject);
      return canceled.promise;
    },
  });
  const out = [mk(0), mk(1)];
  r.closed.promise.then(undefined, e => { for (const b of live()) rsError(b, e); canceled.resolve(); });
  if (!s.byte) for (const b of out) Promise.resolve().then(() => rsPull(b));
  return out.map(b => new ReadableStream(KEY, b));
}
const readReq = (resolve, reject) => ({
  ok: value => resolve({ value, done: false }), end: value => resolve({ value, done: true }), fail: reject, view: null, filled: 0, min: 0, auto: false,
});

class ReadableStreamDefaultController {
  #s;
  constructor(k, s) { if (k !== KEY) throw new TypeError('Illegal constructor'); this.#s = s; }
  get desiredSize() { return rsDesired(this.#s); }
  enqueue(chunk) { rsEnqueue(this.#s, chunk); }
  close() { rsCloseRequest(this.#s); }
  error(e) { rsError(this.#s, e); }
}
class ReadableStreamBYOBRequest {
  #s; #req;
  constructor(k, s, req) { if (k !== KEY) throw new TypeError('Illegal constructor'); this.#s = s; this.#req = req; }
  get view() {
    const q = this.#req;
    return q ? new Uint8Array(q.view.buffer, q.view.byteOffset + q.filled, q.view.byteLength - q.filled) : null;
  }
  respond(n) {
    const q = this.#req;
    if (!q) throw new TypeError('This BYOB request has been invalidated');
    n = Number(n);
    if (this.#s.state === 'readable') {
      if (!(n > 0)) throw new TypeError('bytesWritten must be greater than 0 while the stream is readable');
      if (q.filled + n > q.view.byteLength) throw new RangeError('bytesWritten out of range');
      q.filled += n;
      if (this.#s.reqs[0] === q) rsFinishView(this.#s, q);
      rsFill(this.#s);
    }
    this.#req = null;
    rsPull(this.#s);
  }
  respondWithNewView(v) {
    const q = this.#req;
    if (!q) throw new TypeError('This BYOB request has been invalidated');
    if (!ArrayBuffer.isView(v)) throw new TypeError('view must be an ArrayBufferView');
    const want = this.view;
    if (v.byteLength > want.byteLength) throw new RangeError('view is too large');
    if (v.buffer !== q.view.buffer) want.set(toBytes(v));
    this.respond(v.byteLength);
  }
}
class ReadableByteStreamController {
  #s; #cur = null; #curReq = null;
  constructor(k, s) { if (k !== KEY) throw new TypeError('Illegal constructor'); this.#s = s; }
  get byobRequest() {
    const q = this.#s.reqs[0];
    if (!q || !q.view) return null;
    if (this.#curReq !== q || !this.#cur.view) { this.#curReq = q; this.#cur = new ReadableStreamBYOBRequest(KEY, this.#s, q); }
    return this.#cur;
  }
  get desiredSize() { return rsDesired(this.#s); }
  enqueue(chunk) {
    if (!ArrayBuffer.isView(chunk)) throw new TypeError('chunk must be an ArrayBufferView');
    if (chunk.byteLength === 0) throw new TypeError('chunk must not be empty');
    rsEnqueue(this.#s, toBytes(chunk));
  }
  close() { rsCloseRequest(this.#s); }
  error(e) { rsError(this.#s, e); }
}

class ReadableStreamDefaultReader {
  #r;
  constructor(stream) {
    if (!isRS(stream)) throw new TypeError('parameter 1 is not of type ReadableStream');
    this.#r = rsLock(rsOf(stream));
  }
  get closed() { return this.#r.closed.promise; }
  read() {
    const s = this.#r.s;
    if (!s) return Promise.reject(new TypeError('This reader has been released'));
    return new Promise((a, b) => rsRead(s, readReq(a, b)));
  }
  cancel(reason) {
    return this.#r.s ? rsCancel(this.#r.s, reason) : Promise.reject(new TypeError('This reader has been released'));
  }
  releaseLock() { rsRelease(this.#r); }
}
class ReadableStreamBYOBReader {
  #r;
  constructor(stream) {
    if (!isRS(stream)) throw new TypeError('parameter 1 is not of type ReadableStream');
    if (!rsOf(stream).byte) throw new TypeError('Cannot use a BYOB reader with a non-byte stream');
    this.#r = rsLock(rsOf(stream));
  }
  get closed() { return this.#r.closed.promise; }
  read(view, options) {
    const s = this.#r.s;
    if (!s) return Promise.reject(new TypeError('This reader has been released'));
    if (!ArrayBuffer.isView(view)) return Promise.reject(new TypeError('view must be an ArrayBufferView'));
    if (!view.byteLength) return Promise.reject(new TypeError('view must not be empty'));
    const el = view.BYTES_PER_ELEMENT || 1, min = (options?.min ?? 1) * el;
    if (!(min > 0)) return Promise.reject(new TypeError('min must be greater than 0'));
    if (min > view.byteLength) return Promise.reject(new RangeError('min is larger than the view'));
    return new Promise((a, b) => {
      const req = readReq(a, b), at = view.byteOffset, n = el === 1 && !view.BYTES_PER_ELEMENT ? view.byteLength : view.length;
      req.view = new view.constructor(view.buffer.transfer(), at, n);
      req.min = min;
      rsRead(s, req);
    });
  }
  cancel(reason) {
    return this.#r.s ? rsCancel(this.#r.s, reason) : Promise.reject(new TypeError('This reader has been released'));
  }
  releaseLock() { rsRelease(this.#r); }
}

function strategy(q, dflt) {
  let hwm = q?.highWaterMark;
  const size = q?.size;
  if (size !== undefined && typeof size !== 'function') throw new TypeError('size must be a function');
  if (hwm === undefined) hwm = dflt;
  hwm = Number(hwm);
  if (!(hwm >= 0)) throw new RangeError('highWaterMark must be a non-negative number');
  return { hwm, size: size ? c => size(c) : null };
}
const method = (o, k) => {
  const f = o?.[k];
  if (f === undefined || f === null) return null;
  if (typeof f !== 'function') throw new TypeError(k + ' must be a function');
  return (...a) => f.apply(o, a);
};
const asyncProto = Object.getPrototypeOf(Object.getPrototypeOf((async function* () {})()));
class ReadableStream {
  #s;
  static {
    rsOf = o => o.#s;
    isRS = o => typeof o === 'object' && o !== null && #s in o;
  }
  constructor(source, queuing) {
    if (source === KEY) { this.#s = queuing; return; }
    if (source === null) throw new TypeError('source must be an object');
    const s = this.#s = rsNew();
    const type = source?.type;
    if (type !== undefined && String(type) !== 'bytes') throw new TypeError('Invalid source type');
    s.byte = type !== undefined;
    const st = strategy(queuing, s.byte ? 0 : 1);
    if (s.byte && st.size) throw new RangeError('A byte stream cannot have a size function');
    s.hwm = st.hwm; s.sizeFn = st.size;
    if (s.byte && source.autoAllocateChunkSize !== undefined) {
      s.auto = Number(source.autoAllocateChunkSize);
      if (!(s.auto > 0)) throw new TypeError('autoAllocateChunkSize must be greater than 0');
    }
    s.pullFn = method(source, 'pull'); s.cancelFn = method(source, 'cancel');
    s.ctrl = s.byte ? new ReadableByteStreamController(KEY, s) : new ReadableStreamDefaultController(KEY, s);
    rsStart(s, method(source, 'start'));
  }
  static from(iterable) {
    const f = iterable?.[Symbol.asyncIterator] ?? iterable?.[Symbol.iterator];
    if (typeof f !== 'function') throw new TypeError('The object is not iterable');
    const it = f.call(iterable);
    const s = rsInternal({
      async pull(c) { const r = await it.next(); if (r.done) c.close(); else c.enqueue(await r.value); },
      async cancel(reason) { if (it.return) await it.return(reason); },
    });
    return new ReadableStream(KEY, s);
  }
  get locked() { return this.#s.reader !== null; }
  cancel(reason) {
    if (this.#s.reader) return Promise.reject(new TypeError('Cannot cancel a locked stream'));
    return rsCancel(this.#s, reason);
  }
  getReader(options) {
    const mode = options?.mode;
    if (mode === undefined) return new ReadableStreamDefaultReader(this);
    if (String(mode) !== 'byob') throw new TypeError('Invalid reader mode');
    return new ReadableStreamBYOBReader(this);
  }
  pipeThrough(pair, options) {
    if (!isRS(pair?.readable) || !isWS(pair?.writable)) throw new TypeError('pipeThrough needs a { writable, readable } pair');
    if (this.locked || pair.writable.locked) throw new TypeError('Cannot pipe a locked stream');
    quiet(pipe(this.#s, wsOf(pair.writable), options));
    return pair.readable;
  }
  pipeTo(dest, options) {
    if (!isWS(dest)) return Promise.reject(new TypeError('parameter 1 is not of type WritableStream'));
    if (this.locked || dest.locked) return Promise.reject(new TypeError('Cannot pipe a locked stream'));
    return pipe(this.#s, wsOf(dest), options);
  }
  tee() { return rsTee(this.#s); }
  values(options) {
    const s = this.#s, keep = !!options?.preventCancel, r = rsLock(s);
    let done = false, tail = Promise.resolve();
    const chain = fn => tail = tail.then(fn, fn);
    return Object.setPrototypeOf({
      next: () => chain(() => done ? { value: undefined, done: true } : new Promise((a, b) => rsRead(s, readReq(
        v => { if (v.done) { done = true; rsRelease(r); } a(v); }, e => { done = true; rsRelease(r); b(e); })))),
      return: value => chain(() => {
        if (done) return { value, done: true };
        done = true;
        const p = keep ? Promise.resolve() : rsCancel(s, value);
        rsRelease(r);
        return p.then(() => ({ value, done: true }));
      }),
    }, asyncProto);
  }
}
Real.defineProperty(ReadableStream.prototype, Symbol.asyncIterator, { value: ReadableStream.prototype.values, writable: true, configurable: true });

// ---------------------------------------------------------------- WritableStream
let wsOf, isWS;
function wsNew() {
  return { state: 'writable', err: undefined, writer: null, queue: [], qsize: 0, hwm: 1, sizeFn: null, started: false, inflight: false,
    closeD: null, abortD: null, bp: false, writeFn: null, closeFn: null, abortFn: null, ctrl: null, ac: null };
}
const wsDesired = s => s.state === 'errored' || s.state === 'erroring' ? null : s.state === 'closed' ? 0 : s.hwm - s.qsize;
function wsBackpressure(s) {
  if (s.state !== 'writable' || s.closeD) return;
  const bp = s.hwm - s.qsize <= 0;
  if (bp !== s.bp && s.writer) { if (bp) s.writer.ready = defer(); else s.writer.ready.resolve(); }
  s.bp = bp;
}
function wsWrite(s, chunk) {
  let n = 1;
  if (s.sizeFn && s.state === 'writable' && !s.closeD) {
    try {
      n = Number(s.sizeFn(chunk));
      if (!(n >= 0) || n === Infinity) throw new RangeError('The chunk size must be a finite, non-negative number');
    } catch (e) { wsStartErroring(s, e); return Promise.reject(e); }
  }
  if (s.state === 'errored' || s.state === 'erroring') return Promise.reject(s.err);
  if (s.closeD || s.state === 'closed') return Promise.reject(new TypeError('Cannot write to a closing or closed stream'));
  const d = defer();
  s.queue.push({ v: chunk, n, d }); s.qsize += n;
  wsBackpressure(s); wsAdvance(s);
  return d.promise;
}
function wsAdvance(s) {
  if (!s.started || s.inflight) return;
  if (s.state === 'erroring') return wsFinishErroring(s);
  if (s.state !== 'writable') return;
  const isClose = !s.queue.length;
  if (isClose && !s.closeD) return;
  s.inflight = true;
  const item = s.queue[0];
  let p;
  try { p = isClose ? s.closeFn?.() : s.writeFn?.(item.v, s.ctrl); } catch (e) { p = Promise.reject(e); }
  Promise.resolve(p).then(() => {
    s.inflight = false;
    if (isClose) {
      s.state = 'closed'; s.closeD.resolve(); s.abortD?.resolve(); s.abortD = null;
      s.writer?.closed.resolve();
      return;
    }
    s.queue.shift(); s.qsize = Math.max(0, s.qsize - item.n); item.d.resolve();
    wsBackpressure(s); wsAdvance(s);
  }, e => {
    s.inflight = false;
    if (isClose) { s.closeD.reject(e); s.closeD = null; if (s.abortD) { s.abortD.reject(e); s.abortD = null; } }
    else { s.queue.shift(); item.d.reject(e); }
    if (s.state === 'writable') wsStartErroring(s, e); else wsFinishErroring(s);
  });
}
function wsStartErroring(s, e) {
  if (s.state !== 'writable') return;
  s.state = 'erroring'; s.err = e;
  if (s.writer) {
    if (s.bp) s.writer.ready.reject(e); else s.writer.ready = rejected(e);
    quiet(s.writer.ready.promise);
  }
  if (s.started && !s.inflight) wsFinishErroring(s);
}
function wsFinishErroring(s) {
  if (s.state !== 'erroring') return;
  s.state = 'errored';
  const q = s.queue; s.queue = []; s.qsize = 0;
  for (const it of q) it.d.reject(s.err);
  const end = () => {
    if (s.closeD) { s.closeD.reject(s.err); quiet(s.closeD.promise); s.closeD = null; }
    if (s.writer) { s.writer.closed.reject(s.err); quiet(s.writer.closed.promise); }
  };
  const a = s.abortD; s.abortD = null;
  if (!a) return end();
  if (a.was) { a.reject(s.err); return end(); }
  let p;
  try { p = s.abortFn?.(a.reason); } catch (e) { p = Promise.reject(e); }
  Promise.resolve(p).then(() => { a.resolve(); end(); }, e => { a.reject(e); end(); });
}
function wsAbort(s, reason) {
  if (s.state === 'closed' || s.state === 'errored') return Promise.resolve();
  s.ac?.abort(reason);
  if (s.state === 'closed' || s.state === 'errored') return Promise.resolve();
  if (s.abortD) return s.abortD.promise;
  const a = defer(); a.was = s.state === 'erroring'; a.reason = a.was ? undefined : reason;
  s.abortD = a;
  if (!a.was) wsStartErroring(s, reason);
  return a.promise;
}
function wsClose(s) {
  if (s.closeD || s.state === 'closed' || s.state === 'errored') return Promise.reject(new TypeError('Cannot close a stream that is closing, closed or errored'));
  if (s.writer && s.bp && s.state === 'writable') s.writer.ready.resolve();
  const d = s.closeD = defer();
  wsAdvance(s);
  return d.promise;
}
function wsLock(s) {
  if (s.writer) throw new TypeError('This stream is already locked to a writer');
  const w = { s, ready: null, closed: null };
  if (s.state === 'writable') { w.ready = !s.closeD && s.bp ? defer() : resolved(); w.closed = defer(); }
  else if (s.state === 'erroring') { w.ready = rejected(s.err); w.closed = defer(); }
  else if (s.state === 'closed') { w.ready = resolved(); w.closed = resolved(); }
  else { w.ready = rejected(s.err); w.closed = rejected(s.err); }
  quiet(w.closed.promise);
  return s.writer = w;
}
function wsRelease(w) {
  if (!w.s) return;
  const e = new TypeError('The writer was released');
  w.ready.reject(e); w.closed.reject(e);
  w.ready = rejected(e); w.closed = rejected(e);
  w.s.writer = null; w.s = null;
}
function wsSetup(s, start) {
  s.bp = s.hwm <= 0;
  const r = start ? start(s.ctrl) : undefined;
  Promise.resolve(r).then(() => { s.started = true; wsAdvance(s); }, e => { s.started = true; wsStartErroring(s, e); wsAdvance(s); });
}
function wsInternal({ write, close, abort, hwm = 1, size = null }) {
  const s = wsNew();
  s.writeFn = write; s.closeFn = close; s.abortFn = abort; s.hwm = hwm; s.sizeFn = size;
  s.ctrl = new WritableStreamDefaultController(KEY, s);
  return s;
}

class WritableStreamDefaultController {
  #s;
  constructor(k, s) { if (k !== KEY) throw new TypeError('Illegal constructor'); this.#s = s; }
  get signal() { return (this.#s.ac ||= new globalThis.AbortController()).signal; }
  error(e) { wsStartErroring(this.#s, e); }
}
class WritableStreamDefaultWriter {
  #w;
  constructor(stream) {
    if (!isWS(stream)) throw new TypeError('parameter 1 is not of type WritableStream');
    this.#w = wsLock(wsOf(stream));
  }
  get closed() { return this.#w.closed.promise; }
  get ready() { return this.#w.ready.promise; }
  get desiredSize() { if (!this.#w.s) throw new TypeError('This writer has been released'); return wsDesired(this.#w.s); }
  write(chunk) { return this.#w.s ? wsWrite(this.#w.s, chunk) : Promise.reject(new TypeError('This writer has been released')); }
  close() { return this.#w.s ? wsClose(this.#w.s) : Promise.reject(new TypeError('This writer has been released')); }
  abort(reason) { return this.#w.s ? wsAbort(this.#w.s, reason) : Promise.reject(new TypeError('This writer has been released')); }
  releaseLock() { wsRelease(this.#w); }
}
class WritableStream {
  #s;
  static { wsOf = o => o.#s; isWS = o => typeof o === 'object' && o !== null && #s in o; }
  constructor(sink, queuing) {
    if (sink === KEY) { this.#s = queuing; return; }
    if (sink === null) throw new TypeError('sink must be an object');
    if (sink?.type !== undefined) throw new RangeError('Invalid sink type');
    const st = strategy(queuing, 1);
    const s = this.#s = wsInternal({ write: method(sink, 'write'), close: method(sink, 'close'), abort: method(sink, 'abort'), hwm: st.hwm, size: st.size });
    wsSetup(s, method(sink, 'start'));
  }
  get locked() { return this.#s.writer !== null; }
  abort(reason) { return this.#s.writer ? Promise.reject(new TypeError('Cannot abort a locked stream')) : wsAbort(this.#s, reason); }
  close() { return this.#s.writer ? Promise.reject(new TypeError('Cannot close a locked stream')) : wsClose(this.#s); }
  getWriter() { return new WritableStreamDefaultWriter(this); }
}

function pipe(s, d, options) {
  const signal = options?.signal, keepOpen = !!options?.preventClose, noAbort = !!options?.preventAbort, noCancel = !!options?.preventCancel;
  if (signal !== undefined && !(signal instanceof globalThis.AbortSignal)) return Promise.reject(new TypeError('signal must be an AbortSignal'));
  const r = rsLock(s), w = wsLock(d);
  s.disturbed = true;
  return new Promise((resolve, reject) => {
    let ending = false, last = Promise.resolve();
    const finish = (bad, e) => {
      wsRelease(w); rsRelease(r);
      signal?.removeEventListener('abort', onAbort);
      if (bad) reject(e); else resolve();
    };
    const shutdown = (action, bad, e) => {
      if (ending) return;
      ending = true;
      const go = () => action ? action().then(() => finish(bad, e), e2 => finish(true, e2)) : finish(bad, e);
      if (d.state === 'writable' && !d.closeD) last.then(go, go); else go();
    };
    const onAbort = () => {
      const e = signal.reason;
      shutdown(() => Promise.all([
        noAbort || d.state !== 'writable' ? undefined : wsAbort(d, e),
        noCancel || s.state !== 'readable' ? undefined : rsCancel(s, e)]), true, e);
    };
    const srcFailed = e => shutdown(noAbort ? null : () => wsAbort(d, e), true, e);
    const dstFailed = e => shutdown(noCancel ? null : () => rsCancel(s, e), true, e);
    if (signal) { if (signal.aborted) return onAbort(); signal.addEventListener('abort', onAbort); }
    if (s.state === 'errored') return srcFailed(s.err);
    if (d.state === 'errored' || d.state === 'erroring') return dstFailed(d.err);
    if (d.closeD || d.state === 'closed') return dstFailed(new TypeError('The destination stream is closed'));
    r.closed.promise.then(undefined, e => { if (!ending) srcFailed(e); });
    w.closed.promise.then(undefined, e => { if (!ending) dstFailed(e); });
    const req = {
      ok(c) { last = quiet(wsWrite(d, c)); Promise.resolve().then(step); },
      end() { shutdown(keepOpen ? null : () => d.closeD || d.state === 'closed' ? Promise.resolve() : wsClose(d), false); },
      fail(e) { if (!ending) srcFailed(e); },
    };
    const step = () => {
      if (ending) return;
      if (d.state !== 'writable') { if (d.state !== 'closed') dstFailed(d.err); return; }
      if (d.bp) w.ready.promise.then(step, noop); else rsRead(s, req);
    };
    step();
  });
}

// ---------------------------------------------------------------- TransformStream
class TransformStreamDefaultController {
  #t;
  constructor(k, t) { if (k !== KEY) throw new TypeError('Illegal constructor'); this.#t = t; }
  get desiredSize() { return rsDesired(this.#t.r); }
  enqueue(chunk) {
    const t = this.#t;
    try { rsEnqueue(t.r, chunk); } catch (e) { tsFail(t, e); throw t.r.err ?? e; }
    if (!(rsDesired(t.r) > 0) && !t.r.reqs.length && !t.wait) t.wait = defer();
  }
  error(e) { tsFail(this.#t, e); }
  terminate() {
    const t = this.#t;
    if (t.r.state === 'readable' && !t.r.closing) rsCloseRequest(t.r);
    wsStartErroring(t.w, new TypeError('The transform stream was terminated'));
    t.wait?.resolve(); t.wait = null;
  }
}
function tsFail(t, e) { rsError(t.r, e); wsStartErroring(t.w, e); t.wait?.resolve(); t.wait = null; }
class TransformStream {
  #r; #w;
  constructor(transformer, wq, rq) {
    if (transformer === null) throw new TypeError('transformer must be an object');
    if (transformer?.readableType !== undefined || transformer?.writableType !== undefined) throw new RangeError('Invalid transformer type');
    const ws = strategy(wq, 1), rs = strategy(rq, 0);
    const transform = method(transformer, 'transform') || ((c, ctl) => ctl.enqueue(c));
    const flush = method(transformer, 'flush'), cancel = method(transformer, 'cancel'), start = method(transformer, 'start');
    const t = { r: null, w: null, wait: defer() };
    const ctrl = new TransformStreamDefaultController(KEY, t);
    t.r = rsInternal({
      hwm: rs.hwm, pull() { t.wait?.resolve(); t.wait = null; },
      async cancel(reason) { try { await cancel?.(reason); } finally { wsStartErroring(t.w, reason); t.wait?.resolve(); t.wait = null; } },
    });
    t.r.sizeFn = rs.size; t.r.started = false;
    t.w = wsInternal({
      hwm: ws.hwm, size: ws.size,
      async write(chunk) {
        while (t.wait && t.w.state === 'writable') await t.wait.promise;
        if (t.w.state !== 'writable') throw t.w.err;
        try { await transform(chunk, ctrl); } catch (e) { tsFail(t, e); throw e; }
      },
      async close() {
        try { await flush?.(ctrl); } catch (e) { tsFail(t, e); throw e; }
        if (t.r.state === 'errored') throw t.r.err;
        if (t.r.state === 'readable' && !t.r.closing) rsCloseRequest(t.r);
      },
      async abort(reason) { try { await cancel?.(reason); } finally { rsError(t.r, reason); } },
    });
    const started = start ? start(ctrl) : undefined;
    wsSetup(t.w, () => started);
    rsStart(t.r, () => started);
    this.#r = new ReadableStream(KEY, t.r); this.#w = new WritableStream(KEY, t.w);
  }
  get readable() { return this.#r; }
  get writable() { return this.#w; }
}
class CountQueuingStrategy {
  #h;
  constructor(init) { if (init?.highWaterMark === undefined) throw new TypeError('highWaterMark is required'); this.#h = Number(init.highWaterMark); }
  get highWaterMark() { return this.#h; }
  get size() { return countSize; }
}
class ByteLengthQueuingStrategy {
  #h;
  constructor(init) { if (init?.highWaterMark === undefined) throw new TypeError('highWaterMark is required'); this.#h = Number(init.highWaterMark); }
  get highWaterMark() { return this.#h; }
  get size() { return byteSize; }
}
const countSize = { size: () => 1 }.size, byteSize = { size: c => c.byteLength }.size;
expose('ReadableStream', ReadableStream); expose('ReadableStreamDefaultReader', ReadableStreamDefaultReader);
expose('ReadableStreamBYOBReader', ReadableStreamBYOBReader); expose('ReadableStreamDefaultController', ReadableStreamDefaultController);
expose('ReadableByteStreamController', ReadableByteStreamController); expose('ReadableStreamBYOBRequest', ReadableStreamBYOBRequest);
expose('WritableStream', WritableStream); expose('WritableStreamDefaultWriter', WritableStreamDefaultWriter);
expose('WritableStreamDefaultController', WritableStreamDefaultController);
expose('TransformStream', TransformStream); expose('TransformStreamDefaultController', TransformStreamDefaultController);
// The whole input is collected first and handled at the end of the stream.
const zipStream = (format, pack, name) => {
  format = String(format);
  if (format !== 'gzip' && format !== 'deflate' && format !== 'deflate-raw') throw new TypeError(`Failed to construct '${name}': Unsupported compression format: '${format}'`);
  const parts = []; let size = 0;
  return new TransformStream({
    transform(x) {
      const b = x instanceof ArrayBuffer ? new Uint8Array(x) : ArrayBuffer.isView(x) ? new Uint8Array(x.buffer, x.byteOffset, x.byteLength) : null;
      if (!b) throw new TypeError('The chunk is not a BufferSource.');
      parts.push(b.slice()); size += b.length;
    },
    flush(c) { const all = new Uint8Array(size); let n = 0; for (const p of parts) { all.set(p, n); n += p.length; } const o = op.zip(format, all, pack); if (o.length) c.enqueue(o); },
  });
};
class CompressionStream { #t; constructor(format) { this.#t = zipStream(format, true, 'CompressionStream'); } get readable() { return this.#t.readable; } get writable() { return this.#t.writable; } }
class DecompressionStream { #t; constructor(format) { this.#t = zipStream(format, false, 'DecompressionStream'); } get readable() { return this.#t.readable; } get writable() { return this.#t.writable; } }
expose('CompressionStream', CompressionStream); expose('DecompressionStream', DecompressionStream);
expose('CountQueuingStrategy', CountQueuingStrategy); expose('ByteLengthQueuingStrategy', ByteLengthQueuingStrategy);

if (!globalThis.TextDecoderStream) expose('TextDecoderStream', class TextDecoderStream {
  #d; #t;
  constructor(label = 'utf-8', options) {
    const d = this.#d = new globalThis.TextDecoder(label, options);
    this.#t = new TransformStream({
      transform(c, ctl) { if (!isBuffer(c)) throw new TypeError('chunk must be a buffer'); const s = d.decode(c, { stream: true }); if (s) ctl.enqueue(s); },
      flush(ctl) { const s = d.decode(); if (s) ctl.enqueue(s); },
    });
  }
  get encoding() { return this.#d.encoding; }
  get fatal() { return this.#d.fatal; }
  get ignoreBOM() { return this.#d.ignoreBOM; }
  get readable() { return this.#t.readable; }
  get writable() { return this.#t.writable; }
});
if (!globalThis.TextEncoderStream) expose('TextEncoderStream', class TextEncoderStream {
  #t;
  constructor() {
    let high = '';
    this.#t = new TransformStream({
      transform(c, ctl) {
        let s = high + String(c); high = '';
        const last = s.charCodeAt(s.length - 1);
        if (last >= 0xD800 && last <= 0xDBFF) { high = s.slice(-1); s = s.slice(0, -1); }
        if (s) ctl.enqueue(utf8(s));
      },
      flush(ctl) { if (high) ctl.enqueue(new Uint8Array([0xEF, 0xBF, 0xBD])); },
    });
  }
  get encoding() { return 'utf-8'; }
  get readable() { return this.#t.readable; }
  get writable() { return this.#t.writable; }
});

// ---------------------------------------------------------------- Blob, File, FileReader
let blobBytes, isBlob;
const cleanType = t => { t = String(t); return /[^\x20-\x7e]/.test(t) ? '' : t.toLowerCase(); };
class Blob {
  #parts; #size; #type;
  static {
    isBlob = o => typeof o === 'object' && o !== null && #parts in o;
    blobBytes = o => { if (o.#parts.length !== 1) o.#parts = [concat(o.#parts, o.#size)]; return o.#parts[0]; };
  }
  constructor(parts, options) {
    if (parts === KEY) { this.#parts = [options.bytes]; this.#size = options.bytes.byteLength; this.#type = options.type; return; }
    const list = [];
    let size = 0;
    if (parts !== undefined) {
      if (parts === null || typeof parts !== 'object' || typeof parts[Symbol.iterator] !== 'function') throw new TypeError('The provided value cannot be converted to a sequence');
      for (const p of parts) {
        let b;
        if (isBlob(p)) b = blobBytes(p);
        else if (isBuffer(p)) b = toBytes(p).slice();
        else {
          let s = String(p);
          if (options?.endings === 'native') s = s.replace(/\r\n?/g, '\n');
          b = utf8(s);
        }
        if (b.byteLength) { list.push(b); size += b.byteLength; }
      }
    }
    this.#parts = list; this.#size = size;
    this.#type = options?.type === undefined ? '' : cleanType(options.type);
  }
  get size() { return this.#size; }
  get type() { return this.#type; }
  slice(start = 0, end = this.#size, type = '') {
    const n = this.#size, at = v => { v = Math.trunc(Number(v)) || 0; return v < 0 ? Math.max(n + v, 0) : Math.min(v, n); };
    const a = at(start), b = Math.max(a, at(end));
    return new Blob(KEY, { bytes: blobBytes(this).subarray(a, b), type: cleanType(type) });
  }
  stream() { return new ReadableStream(KEY, bodyStream(bodyFrom(blobBytes(this).slice()))); }
  text() { return Promise.resolve(text(blobBytes(this))); }
  arrayBuffer() { return Promise.resolve(blobBytes(this).slice().buffer); }
  bytes() { return Promise.resolve(blobBytes(this).slice()); }
}
class File extends Blob {
  #name; #modified;
  constructor(parts, name, options) {
    if (arguments.length < 2) throw new TypeError('2 arguments required');
    super(parts, options);
    if (parts === KEY) { this.#name = options.name; this.#modified = options.modified ?? Date.now(); return; }
    this.#name = String(name);
    this.#modified = options?.lastModified === undefined ? Date.now() : Math.trunc(Number(options.lastModified)) || 0;
  }
  get name() { return this.#name; }
  get lastModified() { return this.#modified; }
  get lastModifiedDate() { return new Date(this.#modified); }
  get webkitRelativePath() { return ''; }
}
class FileList {
  #n;
  constructor(k, files) {
    if (k !== KEY) throw new TypeError('Illegal constructor');
    this.#n = files.length;
    for (let i = 0; i < files.length; i++) this[i] = files[i];
  }
  get length() { return this.#n; }
  item(i) { return this[i >>> 0] ?? null; }
}
Real.defineProperty(FileList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });

class FileReader extends EventTargetBase {
  #state = 0; #result = null; #error = null; #run = 0;
  get readyState() { return this.#state; }
  get result() { return this.#result; }
  get error() { return this.#error; }
  #read(blob, convert) {
    if (!isBlob(blob)) throw new TypeError('parameter 1 is not of type Blob');
    if (this.#state === 1) throw domError('The object is already busy reading Blobs.', 'InvalidStateError');
    this.#state = 1; this.#result = null; this.#error = null;
    const run = ++this.#run, n = blob.size;
    task(() => {
      if (run !== this.#run) return;
      progress(this, 'loadstart', 0, n);
      if (run !== this.#run) return;
      if (n) progress(this, 'progress', n, n);
      if (run !== this.#run) return;
      let ok = true;
      try { this.#result = convert(blobBytes(blob)); } catch (e) { ok = false; this.#error = domError(String(e?.message || e), 'NotReadableError'); }
      this.#state = 2;
      progress(this, ok ? 'load' : 'error', ok ? n : 0, n);
      if (this.#state !== 1) progress(this, 'loadend', n, n);
    });
  }
  readAsText(blob, label) {
    this.#read(blob, b => {
      const enc = (label && op.encodingName(String(label))) || op.encodingName(/charset=["']?([^;"']+)/i.exec(blob.type)?.[1] || 'utf-8') || 'utf-8';
      return b.byteLength ? op.decode(enc, b, false, false) : '';
    });
  }
  readAsArrayBuffer(blob) { this.#read(blob, b => b.slice().buffer); }
  readAsBinaryString(blob) { this.#read(blob, latin1); }
  readAsDataURL(blob) { this.#read(blob, b => 'data:' + (blob.type || 'application/octet-stream') + ';base64,' + op.btoa(latin1(b))); }
  abort() {
    if (this.#state !== 1) { this.#result = null; return; }
    this.#run++; this.#state = 2; this.#result = null;
    this.#error = domError('The operation was aborted.', 'AbortError');
    progress(this, 'abort', 0, 0);
    if (this.#state !== 1) progress(this, 'loadend', 0, 0);
  }
}
handlers(FileReader, ['loadstart', 'progress', 'load', 'abort', 'error', 'loadend']);
expose('Blob', Blob); expose('File', File); expose('FileList', FileList);
expose('FileReader', FileReader, { EMPTY: 0, LOADING: 1, DONE: 2 });
I.blobBytes = blobBytes; I.isBlob = isBlob;
I.makeBlob = (bytes, type) => new Blob(KEY, { bytes, type: type || '' });
I.makeFile = (bytes, name, type, modified) => new File(KEY, '', { bytes, name, type: type || '', modified });
I.makeFileList = files => new FileList(KEY, files);
// Files a client chose from the disk
I.diskFile = (name, type, modified, bytes) => new File(KEY, '', { bytes, type, name, modified });

const objectUrls = I.objectUrls = new Map();
function newUuid() {
  const b = new Uint8Array(16);
  const r = op.random(b);
  const v = r instanceof Uint8Array ? r : b;
  v[6] = v[6] & 15 | 64; v[8] = v[8] & 63 | 128;
  const h = Array.from(v, x => x.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}
I.createObjectURL = blob => {
  if (!isBlob(blob)) throw new TypeError("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.");
  const url = `blob:${globalThis.location?.origin ?? 'null'}/${newUuid()}`;
  objectUrls.set(url, blob); I.far?.('objectUrl', url, blobBytes(blob), blob.type);
  return url;
};
I.revokeObjectURL = url => { objectUrls.delete(String(url).split('#')[0]); I.far?.('revokeUrl', String(url)); };
I.addObjectURL = (url, bytes, type) => { objectUrls.set(url, new Blob(KEY, { bytes, type })); };
if (globalThis.URL) for (const k of ['createObjectURL', 'revokeObjectURL']) {
  const f = I[k];
  Real.defineProperty(globalThis.URL, k, { value: { [k](v) { return f(v); } }[k], writable: true, enumerable: true, configurable: true });
}

// ---------------------------------------------------------------- FormData
let fdList, isFD;
const wf = s => String(s).toWellFormed();
function fdValue(v, name, given) {
  if (!isBlob(v)) return wf(v);
  if (v instanceof File && !given) return v;
  return new File(KEY, '', { bytes: blobBytes(v), type: v.type, name: given ? String(name) : v instanceof File ? v.name : 'blob', modified: v.lastModified });
}
class FormData {
  #e = [];
  static { fdList = o => o.#e; isFD = o => typeof o === 'object' && o !== null && #e in o; }
  constructor(form, submitter) {
    if (form === undefined) return;
    if (form === null || typeof form !== 'object' || form.localName !== 'form') throw new TypeError("Failed to construct 'FormData': parameter 1 is not of type 'HTMLFormElement'.");
    if (!I.formEntries) throw domError('Reading form elements is not supported here', 'NotSupportedError');
    for (const [k, v] of I.formEntries(form, submitter ?? null)) this.#e.push([wf(k), fdValue(v)]);
  }
  append(name, value, filename) {
    if (arguments.length > 2 && !isBlob(value)) throw new TypeError('parameter 2 is not of type Blob');
    this.#e.push([wf(name), fdValue(value, filename, filename !== undefined)]);
  }
  set(name, value, filename) {
    if (arguments.length > 2 && !isBlob(value)) throw new TypeError('parameter 2 is not of type Blob');
    name = wf(name);
    const v = fdValue(value, filename, filename !== undefined), i = this.#e.findIndex(e => e[0] === name);
    if (i < 0) { this.#e.push([name, v]); return; }
    this.#e[i][1] = v;
    this.#e = this.#e.filter((e, j) => j <= i || e[0] !== name);
  }
  get(name) { name = wf(name); for (const e of this.#e) if (e[0] === name) return e[1]; return null; }
  getAll(name) { name = wf(name); return this.#e.filter(e => e[0] === name).map(e => e[1]); }
  has(name) { name = wf(name); return this.#e.some(e => e[0] === name); }
  delete(name) { name = wf(name); this.#e = this.#e.filter(e => e[0] !== name); }
  forEach(fn, self) { for (const [k, v] of this) fn.call(self, v, k, this); }
  *entries() { for (let i = 0; i < this.#e.length; i++) yield [this.#e[i][0], this.#e[i][1]]; }
  *keys() { for (let i = 0; i < this.#e.length; i++) yield this.#e[i][0]; }
  *values() { for (let i = 0; i < this.#e.length; i++) yield this.#e[i][1]; }
}
Real.defineProperty(FormData.prototype, Symbol.iterator, { value: FormData.prototype.entries, writable: true, configurable: true });
expose('FormData', FormData);

/// entries: [[name, string|File], ..] -> { bytes, type }
function encodeMultipart(entries) {
  const boundary = '----WebKitFormBoundary' + newUuid().replace(/-/g, '').slice(0, 16);
  const esc = s => s.replace(/\r\n?|\n/g, '%0D%0A').replace(/"/g, '%22');
  const parts = [];
  let head = '';
  for (const [k, v] of entries) {
    head += `--${boundary}\r\nContent-Disposition: form-data; name="${esc(k)}"`;
    if (typeof v === 'string') { head += `\r\n\r\n${v.replace(/\r\n?|\n/g, '\r\n')}\r\n`; continue; }
    head += `; filename="${esc(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}\r\n\r\n`;
    parts.push(utf8(head), blobBytes(v)); head = '\r\n';
  }
  parts.push(utf8(head + `--${boundary}--\r\n`));
  return { bytes: concat(parts), type: 'multipart/form-data; boundary=' + boundary };
}
I.encodeMultipart = v => encodeMultipart(isFD(v) ? fdList(v) : v);
function parseMultipart(bytes, boundary) {
  const s = latin1(bytes), fd = new FormData(), list = fdList(fd), sep = '--' + boundary;
  const bad = () => new TypeError('Could not parse the body as form data');
  const dec = x => text(fromLatin1(x));
  let at = s.indexOf(sep);
  if (at < 0) throw bad();
  for (;;) {
    at += sep.length;
    if (s.startsWith('--', at)) return fd;
    if (!s.startsWith('\r\n', at)) throw bad();
    const mid = s.indexOf('\r\n\r\n', at), end = mid < 0 ? -1 : s.indexOf('\r\n' + sep, mid + 2);
    if (end < 0) throw bad();
    const head = s.slice(at + 2, mid);
    const param = p => { const m = new RegExp(`;\\s*${p}="([^"]*)"`, 'i').exec(head); return m && dec(m[1]).replace(/%0D%0A/gi, '\r\n').replace(/%22/g, '"'); };
    const name = param('name'), file = param('filename');
    if (name === null) throw bad();
    const body = bytes.subarray(Math.min(mid + 4, end), end);
    if (file === null) list.push([name, text(body)]);
    else list.push([name, new File(KEY, '', { bytes: body.slice(), name: file, type: /content-type:\s*([^\r\n]+)/i.exec(head)?.[1] ?? 'text/plain' })]);
    at = end + 2;
  }
}

// ---------------------------------------------------------------- Headers
const TOKEN = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/;
const FORBIDDEN = new Set(['accept-charset', 'accept-encoding', 'access-control-request-headers', 'access-control-request-method', 'connection',
  'content-length', 'cookie', 'cookie2', 'date', 'dnt', 'expect', 'host', 'keep-alive', 'origin', 'referer', 'set-cookie', 'te', 'trailer',
  'transfer-encoding', 'upgrade', 'via']);
const forbidden = n => FORBIDDEN.has(n) || n.startsWith('proxy-') || n.startsWith('sec-');
function headerName(n) {
  n = String(n);
  if (!TOKEN.test(n)) throw new TypeError('Invalid header name: ' + n);
  return n.toLowerCase();
}
function headerValue(v) {
  v = String(v).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
  if (/[\0\r\n]/.test(v) || /[^\x00-\xff]/.test(v)) throw new TypeError('Invalid header value');
  return v;
}
function flatGet(h, name) {
  let out = null;
  for (let i = 0; i < h.length; i += 2) if (h[i] === name) out = out === null ? h[i + 1] : out + ', ' + h[i + 1];
  return out;
}
/// Lowercases the names of a flat [name, value, ..] list in place.
function lowerNames(h) { for (let i = 0; i < h.length; i += 2) h[i] = h[i].toLowerCase(); return h; }
let hdrFlat;
class Headers {
  #h; #guard;
  static { hdrFlat = o => typeof o === 'object' && o !== null && #h in o ? o.#h : null; }
  constructor(init, flat, guard) {
    if (init === KEY) { this.#h = flat; this.#guard = guard; return; }
    this.#h = []; this.#guard = '';
    if (init !== undefined) fillHeaders(this, init);
  }
  #blocked(name) {
    if (this.#guard === 'immutable') throw new TypeError('Headers are immutable');
    return this.#guard === 'request' && forbidden(name);
  }
  append(name, value) {
    name = headerName(name); value = headerValue(value);
    if (!this.#blocked(name)) this.#h.push(name, value);
  }
  set(name, value) {
    name = headerName(name); value = headerValue(value);
    if (this.#blocked(name)) return;
    const h = this.#h;
    let first = -1;
    for (let i = 0; i < h.length;) {
      if (h[i] !== name) i += 2;
      else if (first < 0) { first = i; h[i + 1] = value; i += 2; } else h.splice(i, 2);
    }
    if (first < 0) h.push(name, value);
  }
  delete(name) {
    name = headerName(name);
    if (this.#blocked(name)) return;
    for (let i = this.#h.length - 2; i >= 0; i -= 2) if (this.#h[i] === name) this.#h.splice(i, 2);
  }
  get(name) { return flatGet(this.#h, headerName(name)); }
  has(name) { name = headerName(name); for (let i = 0; i < this.#h.length; i += 2) if (this.#h[i] === name) return true; return false; }
  getSetCookie() { const out = []; for (let i = 0; i < this.#h.length; i += 2) if (this.#h[i] === 'set-cookie') out.push(this.#h[i + 1]); return out; }
  #sorted() {
    const names = new Set(), out = [];
    for (let i = 0; i < this.#h.length; i += 2) names.add(this.#h[i]);
    for (const n of [...names].sort()) {
      if (n === 'set-cookie') for (const v of this.getSetCookie()) out.push([n, v]);
      else out.push([n, flatGet(this.#h, n)]);
    }
    return out;
  }
  forEach(fn, self) { for (const [k, v] of this.#sorted()) fn.call(self, v, k, this); }
  *entries() { yield* this.#sorted(); }
  *keys() { for (const e of this.#sorted()) yield e[0]; }
  *values() { for (const e of this.#sorted()) yield e[1]; }
}
Real.defineProperty(Headers.prototype, Symbol.iterator, { value: Headers.prototype.entries, writable: true, configurable: true });
expose('Headers', Headers);
function fillHeaders(h, init) {
  if (init === null || (typeof init !== 'object' && typeof init !== 'function')) throw new TypeError('The provided value is not of type HeadersInit');
  const flat = hdrFlat(init);
  if (flat) { for (let i = 0; i < flat.length; i += 2) h.append(flat[i], flat[i + 1]); return; }
  if (typeof init[Symbol.iterator] === 'function') {
    for (const pair of init) {
      const p = [...pair];
      if (p.length !== 2) throw new TypeError('Header pairs must have exactly two items');
      h.append(p[0], p[1]);
    }
    return;
  }
  for (const k of Reflect.ownKeys(init)) {
    if (!Real.getOwnPropertyDescriptor(init, k)?.enumerable) continue;
    if (typeof k === 'symbol') throw new TypeError('Header names cannot be symbols');
    h.append(k, init[k]);
  }
}

// ---------------------------------------------------------------- Bodies
// A body keeps raw chunks. A ReadableStream is built only when the page asks for one.
// { chunks, str, done, err, failed, wait, stream, view = page's ReadableStream, used, shared = chunks also belong to another object, req }
function newBody(req) {
  return { chunks: [], str: undefined, done: false, failed: false, err: undefined, wait: null, stream: null, view: null, used: false, shared: false, req };
}
function bodyFrom(bytes) { const b = newBody(null); if (bytes.byteLength) b.chunks.push(bytes); b.done = true; return b; }
function bodyChunk(b, c) {
  if (b.stream) { if (b.stream.state === 'readable' && c.byteLength) rsEnqueue(b.stream, b.shared ? c.slice() : c); } else b.chunks.push(c);
}
function bodyDone(b) {
  b.done = true;
  if (b.stream) { if (b.stream.state === 'readable' && !b.stream.closing) rsCloseRequest(b.stream); }
  if (b.wait) { const w = b.wait; b.wait = null; w.ok(); }
}
function bodyFail(b, e) {
  if (b.done || b.failed) return;
  b.failed = true; b.err = e; b.chunks = [];
  if (b.stream) rsError(b.stream, e);
  if (b.wait) { const w = b.wait; b.wait = null; w.fail(e); }
}
/// The stream core for a body, created on first use.
function bodyStream(b) {
  if (b.stream) return b.stream;
  const req = b.req;
  const s = b.stream = rsInternal({ byte: true, cancel: () => { req?.drop(); } });
  if (b.used) s.disturbed = true;
  if (b.failed) { rsError(s, b.err); return s; }
  if (b.str !== undefined) { b.chunks = b.str ? [utf8(b.str)] : []; b.str = undefined; }
  for (const c of b.chunks) if (c.byteLength) rsEnqueue(s, b.shared ? c.slice() : c);
  b.chunks = [];
  if (b.done && !b.used) rsCloseRequest(s);
  return s;
}
const bodyUsed = b => b !== null && (b.used || (b.stream !== null && b.stream.disturbed));
const bodyLocked = b => b.stream !== null && b.stream.reader !== null;
function bodyClone(b) {
  if (b.stream) {
    if (b.req && !b.done && !b.failed) { // network chunks keep going to the original stream
      const src = newBody(b.req);
      src.stream = b.stream; src.shared = b.shared;
      b.req.bodies[b.req.bodies.indexOf(b)] = src;
    }
    const [x, y] = rsTee(b.stream).map(rsOf);
    b.stream = x; b.view = null; b.req = null;
    const c = newBody(null); c.stream = y;
    return c;
  }
  const c = newBody(b.req);
  c.shared = b.shared = true;
  c.chunks = b.chunks.slice(); c.str = b.str; c.done = b.done; c.failed = b.failed; c.err = b.err;
  if (!b.done && !b.failed) b.req?.bodies.push(c);
  return c;
}
/// Marks the body as used and gives its bytes to `done`; `done`'s return value settles the promise.
function consume(b, convert, isText) {
  if (b === null) return new Promise(r => r(convert(isText ? '' : EMPTY)));
  if (bodyUsed(b) || bodyLocked(b)) return Promise.reject(new TypeError('body stream already read'));
  if (b.stream) return rsDrain(b.stream).then(x => convert(isText ? text(x) : x));
  b.used = true;
  const take = () => {
    if (b.str !== undefined) { const s = b.str; b.str = undefined; return convert(isText ? s : utf8(s)); }
    const chunks = b.chunks; b.chunks = [];
    const all = concat(chunks);
    return convert(isText ? text(all) : b.shared && chunks.length === 1 ? all.slice() : all);
  };
  if (b.failed) return Promise.reject(b.err);
  if (b.done) return new Promise(r => r(take()));
  return new Promise((resolve, reject) => {
    b.wait = { ok() { try { resolve(take()); } catch (e) { reject(e); } }, fail: reject };
  });
}
/// BodyInit -> { body, type }
function extractBody(v) {
  if (typeof v === 'string') { const b = newBody(null); b.str = v.isWellFormed() ? v : v.toWellFormed(); b.done = true; return { body: b, type: 'text/plain;charset=UTF-8' }; }
  if (isRS(v)) {
    if (v.locked || rsOf(v).disturbed) throw new TypeError('The stream is locked or was already read');
    const b = newBody(null); b.stream = rsOf(v); b.view = v;
    return { body: b, type: null };
  }
  if (isBlob(v)) { const b = bodyFrom(blobBytes(v)); b.shared = true; return { body: b, type: v.type || null }; }
  if (isBuffer(v)) return { body: bodyFrom(toBytes(v).slice()), type: null };
  if (isFD(v)) { const m = encodeMultipart(fdList(v)); return { body: bodyFrom(m.bytes), type: m.type }; }
  const USP = globalThis.URLSearchParams;
  if (USP && v instanceof USP) { const r = extractBody(v.toString()); r.type = 'application/x-www-form-urlencoded;charset=UTF-8'; return r; }
  return extractBody(String(v));
}
I.extractBody = v => { const r = extractBody(v); return { bytes: r.body.str !== undefined ? utf8(r.body.str) : r.body.stream ? null : concat(r.body.chunks), type: r.type }; };

const parseJson = s => JSON.parse(s);
const bodyMixin = (proto, bodyOf, typeOf) => {
  const def = (k, f) => Real.defineProperty(proto, k, { value: { [k]() { try { return f(this); } catch (e) { return Promise.reject(e); } } }[k], writable: true, enumerable: true, configurable: true });
  def('json', o => consume(bodyOf(o), parseJson, true));
  def('text', o => consume(bodyOf(o), x => x, true));
  def('arrayBuffer', o => consume(bodyOf(o), b => ownBuffer(b), false));
  def('bytes', o => consume(bodyOf(o), b => new Uint8Array(ownBuffer(b)), false));
  def('blob', o => consume(bodyOf(o), bytes => new Blob(KEY, { bytes, type: cleanType(typeOf(o) ?? '') }), false));
  def('formData', o => {
    const type = typeOf(o) ?? '';
    return consume(bodyOf(o), bytes => {
      if (/^multipart\/form-data/i.test(type)) {
        const m = /boundary=(?:"([^"]+)"|([^;\s]+))/i.exec(type);
        if (m) return parseMultipart(bytes, m[1] ?? m[2]);
      } else if (/^application\/x-www-form-urlencoded/i.test(type)) {
        const fd = new FormData();
        for (const [k, v] of new globalThis.URLSearchParams(text(bytes))) fd.append(k, v);
        return fd;
      }
      throw new TypeError('Could not parse the body as form data');
    }, false);
  });
  Real.defineProperty(proto, 'bodyUsed', { get() { return bodyUsed(bodyOf(this)); }, enumerable: true, configurable: true });
  Real.defineProperty(proto, 'body', {
    get() { const b = bodyOf(this); return b === null ? null : b.view ||= new ReadableStream(KEY, bodyStream(b)); }, enumerable: true, configurable: true,
  });
};

// ---------------------------------------------------------------- Request and Response
const baseUrl = () => I.baseURL ? I.baseURL() : globalThis.document?.baseURI ?? globalThis.location?.href;
const ownOrigin = () => globalThis.location?.origin ?? 'null';
/// -> array from op.urlParse ([0] href, [1] protocol, [10] origin)
function resolveUrl(u, what) {
  const p = op.urlParse(u, baseUrl());
  if (!p) throw new TypeError(`Failed to ${what}: Failed to parse URL from ${u}`);
  return p;
}
const oneOf = (v, list, what) => { v = String(v); if (!list.includes(v)) throw new TypeError(`The provided value '${v}' is not a valid enum value of type ${what}.`); return v; };
function normMethod(m) {
  m = String(m);
  if (!TOKEN.test(m)) throw new TypeError(`'${m}' is not a valid HTTP method.`);
  const u = m.toUpperCase();
  if (u === 'CONNECT' || u === 'TRACE' || u === 'TRACK') throw new TypeError(`'${m}' HTTP method is unsupported.`);
  return u === 'GET' || u === 'POST' || u === 'PUT' || u === 'DELETE' || u === 'HEAD' || u === 'OPTIONS' ? u : m;
}
let rqOf, isRQ;
/// Plain request state from fetch()/Request() arguments. Headers stay a flat array.
function makeRequest(input, init, what) {
  let q;
  if (isRQ(input)) {
    const o = rqOf(input);
    q = { ...o, headers: o.headers.slice(), hobj: null };
    if (init?.body === undefined || init?.body === null) {
      if (bodyUsed(o.body) || (o.body && bodyLocked(o.body))) throw new TypeError(`Failed to ${what}: Cannot construct a Request with a Request object that has already been used.`);
      if (o.body) q.from = o;
    }
  } else {
    const p = resolveUrl(String(input), what);
    if (p[2] || p[3]) throw new TypeError(`Failed to ${what}: Request cannot be constructed from a URL that includes credentials: ${input}`);
    q = { url: p[0], proto: p[1], origin: p[10], method: 'GET', headers: [], hobj: null, body: null, mode: 'cors', credentials: 'same-origin', redirect: 'follow',
      cache: 'default', referrer: 'about:client', referrerPolicy: '', integrity: '', keepalive: false, signal: null, from: null };
  }
  if (init === undefined || init === null) return q;
  if (typeof init !== 'object' && typeof init !== 'function') throw new TypeError(`Failed to ${what}: The provided value is not of type 'RequestInit'.`);
  let v;
  if ((v = init.method) !== undefined) q.method = normMethod(v);
  if ((v = init.mode) !== undefined) {
    q.mode = oneOf(v, ['same-origin', 'no-cors', 'cors', 'navigate'], 'RequestMode');
    if (q.mode === 'navigate') throw new TypeError(`Failed to ${what}: Cannot construct a Request with a RequestInit whose mode member is set as 'navigate'.`);
  }
  if ((v = init.credentials) !== undefined) q.credentials = oneOf(v, ['omit', 'same-origin', 'include'], 'RequestCredentials');
  if ((v = init.redirect) !== undefined) q.redirect = oneOf(v, ['follow', 'error', 'manual'], 'RequestRedirect');
  if ((v = init.cache) !== undefined) q.cache = oneOf(v, ['default', 'no-store', 'reload', 'no-cache', 'force-cache', 'only-if-cached'], 'RequestCache');
  if ((v = init.referrer) !== undefined) q.referrer = v === '' ? '' : op.urlParse(String(v), baseUrl())?.[0] ?? 'about:client';
  if ((v = init.referrerPolicy) !== undefined) q.referrerPolicy = String(v);
  if ((v = init.integrity) !== undefined) q.integrity = String(v);
  if ((v = init.keepalive) !== undefined) q.keepalive = !!v;
  if ((v = init.signal) !== undefined) {
    if (v !== null && !(v instanceof globalThis.AbortSignal)) throw new TypeError(`Failed to ${what}: member signal is not of type 'AbortSignal'.`);
    q.signal = v;
  }
  if ((v = init.headers) !== undefined) { const flat = []; fillHeaders(new Headers(KEY, flat, 'request'), v); q.headers = flat; }
  if ((v = init.body) !== undefined && v !== null) {
    if (q.method === 'GET' || q.method === 'HEAD') throw new TypeError(`Failed to ${what}: Request with GET/HEAD method cannot have body.`);
    const { body, type } = extractBody(v);
    if (body.stream && !body.done && init.duplex !== 'half') throw new TypeError(`Failed to ${what}: The \`duplex\` member must be specified for a request with a streaming body`);
    q.body = body; q.from = null;
    if (type && flatGet(q.headers, 'content-type') === null) q.headers.push('content-type', type);
  }
  return q;
}
/// Takes the body over from the source Request, which counts as used afterwards.
function claimBody(q) {
  if (!q.from) return;
  const b = q.from.body;
  if (b.stream) { const c = newBody(null); c.stream = rsNewFrom(b.stream); q.body = c; }
  else { q.body = { ...b, view: null }; b.used = true; b.chunks = []; b.str = undefined; }
  q.from = null;
}
function rsNewFrom(s) {
  // moves the source behind an identity pipe so the original stays locked and disturbed
  const t = new TransformStream();
  quiet(pipe(s, wsOf(t.writable)));
  return rsOf(t.readable);
}
class Request {
  #q;
  static { rqOf = o => o.#q; isRQ = o => typeof o === 'object' && o !== null && #q in o; }
  constructor(input, init) {
    if (input === KEY) { this.#q = init; return; }
    if (!arguments.length) throw new TypeError("Failed to construct 'Request': 1 argument required, but only 0 present.");
    this.#q = makeRequest(input, init, "construct 'Request'");
    claimBody(this.#q);
  }
  get method() { return this.#q.method; }
  get url() { return this.#q.url; }
  get headers() { return this.#q.hobj ||= new Headers(KEY, this.#q.headers, 'request'); }
  get destination() { return ''; }
  get referrer() { return this.#q.referrer; }
  get referrerPolicy() { return this.#q.referrerPolicy; }
  get mode() { return this.#q.mode; }
  get credentials() { return this.#q.credentials; }
  get cache() { return this.#q.cache; }
  get redirect() { return this.#q.redirect; }
  get integrity() { return this.#q.integrity; }
  get keepalive() { return this.#q.keepalive; }
  get signal() { return this.#q.signal ||= new globalThis.AbortController().signal; }
  get duplex() { return 'half'; }
  get isHistoryNavigation() { return false; }
  clone() {
    const q = this.#q;
    if (bodyUsed(q.body) || (q.body && bodyLocked(q.body))) throw new TypeError("Failed to execute 'clone' on 'Request': Request body is already used");
    return new Request(KEY, { ...q, headers: q.headers.slice(), hobj: null, body: q.body && bodyClone(q.body) });
  }
}
bodyMixin(Request.prototype, o => rqOf(o).body, o => flatGet(rqOf(o).headers, 'content-type'));
expose('Request', Request);

let rpOf, isRP;
const NULL_BODY = new Set([101, 103, 204, 205, 304]);
class Response {
  // { status, statusText, url, headers (flat), low, hobj, guard, body, type, redirected }
  #p;
  static { rpOf = o => o.#p; isRP = o => typeof o === 'object' && o !== null && #p in o; }
  constructor(body, init) {
    if (body === KEY) { this.#p = init; return; }
    const status = init?.status === undefined ? 200 : Math.trunc(Number(init.status));
    if (!(status >= 200 && status <= 599)) throw new RangeError(`Failed to construct 'Response': The status provided (${init.status}) is outside the range [200, 599].`);
    const statusText = init?.statusText === undefined ? '' : String(init.statusText);
    if (/[^\t\x20-\x7e\x80-\xff]/.test(statusText)) throw new TypeError("Failed to construct 'Response': Invalid statusText");
    const p = this.#p = { status, statusText, url: '', headers: [], low: true, hobj: null, guard: 'response', body: null, type: 'default', redirected: false };
    if (init?.headers !== undefined) fillHeaders(this.headers, init.headers);
    if (body !== undefined && body !== null) {
      if (NULL_BODY.has(status)) throw new TypeError("Failed to construct 'Response': Response with null body status cannot have body");
      const x = extractBody(body);
      p.body = x.body;
      if (x.type && flatGet(p.headers, 'content-type') === null) p.headers.push('content-type', x.type);
    }
  }
  static error() { return new Response(KEY, { status: 0, statusText: '', url: '', headers: [], low: true, hobj: null, guard: 'immutable', body: null, type: 'error', redirected: false }); }
  static redirect(url, status = 302) {
    const u = resolveUrl(String(url), "execute 'redirect' on 'Response'")[0];
    if (![301, 302, 303, 307, 308].includes(status)) throw new RangeError("Failed to execute 'redirect' on 'Response': Invalid status code");
    return new Response(KEY, { status, statusText: '', url: '', headers: ['location', u], low: true, hobj: null, guard: 'immutable', body: null, type: 'default', redirected: false });
  }
  static json(data, init) {
    const s = JSON.stringify(data);
    if (s === undefined) throw new TypeError("Failed to execute 'json' on 'Response': The data is not JSON serializable");
    const r = new Response(s, init);
    if (init?.headers === undefined || !new Headers(init.headers).has('content-type')) r.headers.set('content-type', 'application/json');
    return r;
  }
  get type() { return this.#p.type; }
  get url() { return this.#p.url; }
  get redirected() { return this.#p.redirected; }
  get status() { return this.#p.status; }
  get ok() { return this.#p.status >= 200 && this.#p.status < 300; }
  get statusText() { return this.#p.statusText; }
  get headers() {
    const p = this.#p;
    if (!p.hobj) p.hobj = new Headers(KEY, respHeaders(p), p.guard);
    return p.hobj;
  }
  clone() {
    const p = this.#p;
    if (bodyUsed(p.body) || (p.body && bodyLocked(p.body))) throw new TypeError("Failed to execute 'clone' on 'Response': Response body is already used");
    return new Response(KEY, { ...p, headers: respHeaders(p).slice(), hobj: null, body: p.body && bodyClone(p.body) });
  }
}
/// Network headers arrive raw; clean them up on first use.
function respHeaders(p) {
  if (!p.low) {
    p.low = true;
    const h = lowerNames(p.headers), out = [];
    for (let i = 0; i < h.length; i += 2) if (h[i] !== 'set-cookie' && h[i] !== 'set-cookie2') out.push(h[i], h[i + 1]);
    p.headers = out;
  }
  return p.headers;
}
bodyMixin(Response.prototype, o => rpOf(o).body, o => flatGet(respHeaders(rpOf(o)), 'content-type'));
expose('Response', Response);

// ---------------------------------------------------------------- fetch
let nextReq = 1;
const reqs = new Map();
hooks.response = (id, status, statusText, url, headers, cross) => { reqs.get(id)?.onResponse(status, statusText, url, headers, cross); };
hooks.chunk = (id, bytes) => { reqs.get(id)?.onChunk(bytes); };
hooks.done = id => { const r = reqs.get(id); if (r) { reqs.delete(id); r.onDone(); } };
hooks.fail = (id, message) => { const r = reqs.get(id); if (r) { reqs.delete(id); r.onFail(message); } };
const noHash = u => { const i = u.indexOf('#'); return i < 0 ? u : u.slice(0, i); };

class FetchJob {
  constructor(q, resolve, reject) {
    this.q = q; this.resolve = resolve; this.reject = reject; this.id = 0; this.bodies = null; this.dropped = 0; this.onAbort = null; this.over = false;
    if (q.signal) { this.onAbort = () => this.abort(q.signal.reason); q.signal.addEventListener('abort', this.onAbort); }
  }
  unlink() { this.over = true; if (this.onAbort) { this.q.signal.removeEventListener('abort', this.onAbort); this.onAbort = null; } }
  abort(reason) {
    if (this.over) return;
    this.unlink();
    if (this.id && reqs.delete(this.id)) op.abort(this.id);
    if (this.q.body?.stream && this.q.body.stream.state === 'readable') quiet(rsCancel(this.q.body.stream, reason));
    if (this.bodies) for (const b of this.bodies) bodyFail(b, reason); else this.reject(reason);
  }
  /// One consumer canceled its stream; the transfer stops when nobody is left.
  drop() {
    if (this.over || ++this.dropped < this.bodies.length) return;
    this.unlink();
    if (reqs.delete(this.id)) op.abort(this.id);
  }
  onResponse(status, statusText, url, headers, tainted) {
    const q = this.q;
    const p = { status, statusText, url: noHash(url || q.url), headers, low: false, hobj: null, guard: 'immutable', body: null, type: 'basic', redirected: false };
    p.redirected = p.url !== noHash(q.url);
    if (status >= 300 && status < 400 && status !== 304 && status !== 300 && q.redirect !== 'follow') {
      if (q.redirect === 'error') { reqs.delete(this.id); op.abort(this.id); this.unlink(); this.reject(new TypeError('Failed to fetch')); return; }
      p.type = 'opaqueredirect'; p.status = 0; p.statusText = ''; p.headers = []; p.redirected = false; this.bodies = [];
    } else {
      const own = ownOrigin();
      const cross = tainted || (p.redirected ? op.urlParse(p.url)?.[10] !== own : q.origin !== own && q.proto !== 'data:' && q.proto !== 'blob:');
      if (cross && q.mode === 'no-cors') { p.type = 'opaque'; p.status = 0; p.statusText = ''; p.headers = []; p.url = ''; p.redirected = false; this.bodies = []; }
      else {
        if (cross) p.type = 'cors';
        if (q.method === 'HEAD' || NULL_BODY.has(status)) this.bodies = [];
        else this.bodies = [p.body = newBody(this)];
      }
    }
    this.resolve(new Response(KEY, p));
  }
  onChunk(c) { const bs = this.bodies; if (bs) for (let i = 0; i < bs.length; i++) bodyChunk(bs[i], c); }
  onDone() { this.unlink(); if (this.bodies) for (const b of this.bodies) bodyDone(b); else this.reject(new TypeError('Failed to fetch')); }
  onFail(message) {
    this.unlink();
    const e = new TypeError(this.bodies ? 'network error' : 'Failed to fetch');
    if (message) Real.defineProperty(e, 'cause', { value: message, writable: true, configurable: true });
    if (this.bodies) for (const b of this.bodies) bodyFail(b, e); else this.reject(e);
  }
  send(bytes) {
    const q = this.q;
    if (this.over) return;
    const h = q.headers;
    const own = flatGet(h, 'cache-control') === null;
    if ((q.cache === 'no-store' || q.cache === 'reload') && flatGet(h, 'cache-control') === null) h.push('cache-control', 'no-cache', 'pragma', 'no-cache');
    else if (q.cache === 'no-cache' && flatGet(h, 'cache-control') === null) h.push('cache-control', 'max-age=0');
    this.id = nextReq++;
    reqs.set(this.id, this);
    op.fetch(this.id, noHash(q.url), q.method, h, bytes, 'fetch', q.credentials, q.redirect, own ? q.mode + '+own' : q.mode);
  }
  local(bytes, type) {
    this.onResponse(200, 'OK', this.q.url, ['content-type', type, 'content-length', String(bytes.byteLength)]);
    if (bytes.byteLength) this.onChunk(bytes);
    this.onDone();
  }
}
/// data: URL -> { bytes, type } or null
function parseDataUrl(url) {
  url = noHash(url);
  const comma = url.indexOf(',');
  if (comma < 0) return null;
  let type = url.slice(5, comma).trim();
  const raw = url.slice(comma + 1), src = utf8(raw), out = new Uint8Array(src.length);
  let n = 0;
  const hex = c => c >= 48 && c <= 57 ? c - 48 : c >= 65 && c <= 70 ? c - 55 : c >= 97 && c <= 102 ? c - 87 : -1;
  for (let i = 0; i < src.length; i++) {
    const a = src[i] === 37 && i + 2 < src.length ? hex(src[i + 1]) : -1, b = a < 0 ? -1 : hex(src[i + 2]);
    if (b < 0) out[n++] = src[i]; else { out[n++] = a * 16 + b; i += 2; }
  }
  let bytes = out.subarray(0, n);
  if (/;\s*base64$/i.test(type)) {
    type = type.replace(/;\s*base64$/i, '');
    try { bytes = fromLatin1(op.atob(latin1(bytes))); } catch { return null; }
  }
  if (type.startsWith(';')) type = 'text/plain' + type;
  return { bytes, type: type || 'text/plain;charset=US-ASCII' };
}
I.parseDataUrl = parseDataUrl;
function startFetch(q, resolve, reject) {
  if (q.signal?.aborted) return reject(q.signal.reason);
  const job = new FetchJob(q, resolve, reject);
  const bad = () => { job.unlink(); reject(new TypeError('Failed to fetch')); };
  if ((q.proto === 'data:' || q.proto === 'blob:') && !op.cspAllows(8, -1, q.url)) return bad();
  if (q.proto === 'data:') { const d = parseDataUrl(q.url); return d ? job.local(d.bytes, d.type) : bad(); }
  if (q.proto === 'blob:') {
    const b = objectUrls.get(noHash(q.url));
    return b && q.method === 'GET' ? job.local(blobBytes(b).slice(), b.type) : bad();
  }
  if (q.proto !== 'http:' && q.proto !== 'https:' && q.proto !== 'file:') return bad();
  if (q.mode === 'same-origin' && q.origin !== ownOrigin()) return bad();
  const b = q.body;
  if (b === null) job.send(null);
  else if (b.stream) consume(b, x => x, false).then(x => job.send(x), e => { if (!job.over) { job.unlink(); reject(e); } });
  else { b.used = true; job.send(b.str !== undefined ? utf8(b.str) : concat(b.chunks)); }
}
const fetchFn = {
  fetch(input, init = undefined) {
    return new Promise((resolve, reject) => {
      const q = makeRequest(input, init, "execute 'fetch' on 'Window'");
      if (q.from) claimBody(q);
      startFetch(q, resolve, reject);
    });
  },
}.fetch;
Real.defineProperty(globalThis, 'fetch', { value: fetchFn, writable: true, enumerable: true, configurable: true });
I.fetch = fetchFn;
/// Loads the file of an element (kind "image" or "media") -> { status, headers, bytes, readable } or null when there is no answer.
/// crossorigin = value of the attribute; range = [from, to] asks for a part and reads no more than that.
I.loadFile = (kind, url, crossorigin, range) => new Promise(done => {
  const p = op.urlParse(url), chunks = [], max = range ? range[1] - range[0] + 1 : Infinity;
  const whole = (bytes, type) => done({ status: 200, headers: ['content-type', type], bytes: range ? bytes.subarray(range[0], range[1] + 1) : bytes, readable: true });
  if ((p?.[1] === 'data:' || p?.[1] === 'blob:') && !op.cspAllows(kind === 'image' ? 6 : 7, -1, url)) return done(null);
  if (p?.[1] === 'data:') { const d = parseDataUrl(url); return d ? whole(d.bytes, d.type) : done(null); }
  if (p?.[1] === 'blob:') { const b = objectUrls.get(noHash(url)); return b ? whole(blobBytes(b), b.type) : done(null); }
  if (p?.[1] !== 'http:' && p?.[1] !== 'https:') return done(null);
  const id = nextReq++, r = { status: 0, headers: [], bytes: null, readable: false }; let n = 0;
  const end = () => { r.bytes = concat(chunks); if (r.bytes.byteLength > max) r.bytes = r.bytes.subarray(0, max); done(r); };
  reqs.set(id, {
    onResponse(status, text, u, headers, cross) { r.status = status; r.headers = headers; r.readable = crossorigin !== null || !(cross || p[10] !== ownOrigin()); },
    onChunk(b) { chunks.push(b); n += b.byteLength; if (n >= max && reqs.delete(id)) { op.abort(id); end(); } },
    onDone: end, onFail() { done(null); },
  });
  op.fetch(id, noHash(url), 'GET', range ? ['range', `bytes=${range.join('-')}`] : [], null, kind, crossorigin === null || crossorigin.toLowerCase() === 'use-credentials' ? 'include' : 'same-origin', 'follow', crossorigin === null ? 'no-cors' : 'cors');
});
/// navigator.sendBeacon(url, data) -> bool
I.sendBeacon = (url, data) => {
  const p = op.urlParse(String(url), baseUrl());
  if (!p || (p[1] !== 'http:' && p[1] !== 'https:')) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': Beacons are only supported over HTTP(S).");
  let bytes = null;
  const h = [];
  if (data !== undefined && data !== null) {
    const x = I.extractBody(data);
    if (!x.bytes) throw new TypeError("Failed to execute 'sendBeacon' on 'Navigator': streams are not allowed");
    bytes = x.bytes;
    if (bytes.byteLength > 65536) return false;
    if (x.type) h.push('content-type', x.type);
  }
  op.fetch(nextReq++, noHash(p[0]), 'POST', h, bytes, 'beacon', 'include', 'follow', 'no-cors');
  return true;
};

// ---------------------------------------------------------------- XMLHttpRequest
class XMLHttpRequestEventTarget extends EventTargetBase {
  constructor(k) { if (k !== KEY) throw new TypeError('Illegal constructor'); super(); }
}
handlers(XMLHttpRequestEventTarget, ['loadstart', 'progress', 'abort', 'error', 'load', 'timeout', 'loadend']);
class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
const XT = ['', 'arraybuffer', 'blob', 'document', 'json', 'text'];
class XMLHttpRequest extends XMLHttpRequestEventTarget {
  #state = 0; #method; #url; #headers = []; #sent = false; #id = 0; #upload = null; #type = ''; #timeout = 0; #timer = 0; #cred = false; #mime = null;
  #status = 0; #statusText = ''; #rurl = ''; #rheaders = null; #chunks = []; #loaded = 0; #total = 0; #cache; #textAt = -1; #text = ''; #failed = false;
  #upBytes = 0; #upDone = true; #started = 0;
  constructor() { super(KEY); }
  get readyState() { return this.#state; }
  get timeout() { return this.#timeout; }
  set timeout(v) { this.#timeout = v >>> 0; if (this.#sent) this.#arm(); }
  get withCredentials() { return this.#cred; }
  set withCredentials(v) {
    if (this.#state > 1 || this.#sent) throw domError('The value may only be set if the object\'s state is UNSENT or OPENED.', 'InvalidStateError');
    this.#cred = !!v;
  }
  get upload() { return this.#upload ||= new XMLHttpRequestUpload(KEY); }
  get responseType() { return this.#type; }
  set responseType(v) {
    if (this.#state >= 3) throw domError("The response type cannot be set if the object's state is LOADING or DONE.", 'InvalidStateError');
    v = String(v);
    if (XT.includes(v)) this.#type = v;
  }
  get status() { return this.#status; }
  get statusText() { return this.#statusText; }
  get responseURL() { return this.#rurl; }
  #set(state) { this.#state = state; fire(this, 'readystatechange'); }
  #arm() {
    if (this.#timer) { cancelLater(this.#timer); this.#timer = 0; }
    if (this.#timeout && this.#sent) this.#timer = later(() => { this.#timer = 0; this.#stop('timeout'); }, Math.max(0, this.#timeout - (Date.now() - this.#started)));
  }
  #reset() {
    if (this.#timer) { cancelLater(this.#timer); this.#timer = 0; }
    if (this.#id) { if (reqs.delete(this.#id)) op.abort(this.#id); this.#id = 0; }
    this.#status = 0; this.#statusText = ''; this.#rurl = ''; this.#rheaders = null; this.#chunks = []; this.#loaded = 0; this.#total = 0;
    this.#cache = undefined; this.#textAt = -1; this.#text = ''; this.#failed = false;
  }
  open(method, url, async = true, user = null, password = null) {
    if (arguments.length < 2) throw new TypeError("Failed to execute 'open' on 'XMLHttpRequest': 2 arguments required, but only " + arguments.length + ' present.');
    let m;
    try { m = normMethod(method); } catch (e) { throw domError(e.message, /unsupported/.test(e.message) ? 'SecurityError' : 'SyntaxError'); }
    const p = op.urlParse(String(url), baseUrl());
    if (!p) throw domError("Failed to execute 'open' on 'XMLHttpRequest': Invalid URL", 'SyntaxError');
    if (!async) throw domError('Synchronous XMLHttpRequest is not supported', 'NotSupportedError');
    this.#reset();
    this.#sent = false; this.#method = m; this.#url = p; this.#headers = [];
    if (user !== null && user !== undefined) this.#headers.push('authorization', 'Basic ' + op.btoa(latin1(utf8(`${user}:${password ?? ''}`))));
    if (this.#state !== 1) this.#set(1);
  }
  setRequestHeader(name, value) {
    if (this.#state !== 1 || this.#sent) throw domError("Failed to execute 'setRequestHeader' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
    try { name = headerName(name); value = headerValue(value); } catch (e) { throw domError(e.message, 'SyntaxError'); }
    if (forbidden(name)) return;
    const h = this.#headers;
    for (let i = 0; i < h.length; i += 2) if (h[i] === name) { h[i + 1] += ', ' + value; return; }
    h.push(name, value);
  }
  send(body = null) {
    if (this.#state !== 1 || this.#sent) throw domError("Failed to execute 'send' on 'XMLHttpRequest': The object's state must be OPENED.", 'InvalidStateError');
    let bytes = null;
    const h = this.#headers;
    if (body !== null && this.#method !== 'GET' && this.#method !== 'HEAD') {
      let type;
      if (typeof body === 'object' && body.nodeType === 9) {
        bytes = utf8(new globalThis.XMLSerializer().serializeToString(body)); type = 'text/html;charset=UTF-8';
      } else ({ bytes, type } = I.extractBody(isRS(body) ? String(body) : body));
      if (type && flatGet(h, 'content-type') === null) h.push('content-type', type);
    }
    this.#sent = true; this.#started = Date.now(); this.#upBytes = bytes ? bytes.byteLength : 0; this.#upDone = !this.#upBytes;
    if (flatGet(h, 'accept') === null) h.push('accept', '*/*');
    const id = this.#id = nextReq++;
    progress(this, 'loadstart', 0, 0);
    if (!this.#upDone && this.#upload) progress(this.#upload, 'loadstart', 0, this.#upBytes);
    if (this.#id !== id || !this.#sent) return;
    this.#arm();
    const p = this.#url, me = this;
    reqs.set(id, {
      onResponse: (a, b, c, d) => me.#onResponse(a, b, c, d), onChunk: c => me.#onChunk(c), onDone: () => me.#onDone(),
      onFail: () => { me.#id = 0; me.#stop('error'); },
    });
    if (p[1] === 'data:' || p[1] === 'blob:') {
      const may = op.cspAllows(8, -1, p[0]), blob = may && p[1] === 'blob:' ? objectUrls.get(noHash(p[0])) : null;
      const d = !may ? null : blob ? { bytes: blobBytes(blob), type: blob.type } : p[1] === 'data:' ? parseDataUrl(p[0]) : null;
      task(() => {
        if (!reqs.has(id)) return;
        if (!d) return hooks.fail(id, 'not found');
        hooks.response(id, 200, 'OK', p[0], ['content-type', d.type, 'content-length', String(d.bytes.byteLength)]);
        if (d.bytes.byteLength) hooks.chunk(id, d.bytes);
        hooks.done(id);
      });
    } else op.fetch(id, noHash(p[0]), this.#method, h, bytes, 'xhr', this.#cred ? 'include' : 'same-origin', 'follow', 'cors');
  }
  #uploaded() {
    if (this.#upDone) return;
    this.#upDone = true;
    const u = this.#upload, n = this.#upBytes;
    if (u) for (const t of ['progress', 'load', 'loadend']) progress(u, t, n, n);
  }
  #onResponse(status, statusText, url, headers) {
    const id = this.#id;
    this.#uploaded();
    if (this.#id !== id) return;
    this.#status = status; this.#statusText = statusText; this.#rurl = noHash(url || this.#url[0]); this.#rheaders = lowerNames(headers);
    const enc = flatGet(headers, 'content-encoding');
    this.#total = enc && enc !== 'identity' ? 0 : Number(flatGet(headers, 'content-length')) || 0;
    this.#set(2);
  }
  #onChunk(c) {
    this.#chunks.push(c); this.#loaded += c.byteLength;
    const id = this.#id;
    this.#set(3);
    if (this.#id === id) progress(this, 'progress', this.#loaded, this.#total);
  }
  #onDone() {
    if (this.#state < 2) return this.#stop('error');
    if (this.#timer) { cancelLater(this.#timer); this.#timer = 0; }
    const id = this.#id;
    this.#sent = false;
    this.#set(4);
    if (this.#id !== id || this.#state !== 4) return;
    progress(this, 'load', this.#loaded, this.#total);
    if (this.#id === id && this.#state === 4) progress(this, 'loadend', this.#loaded, this.#total);
  }
  #stop(type) {
    this.#reset();
    this.#sent = false; this.#failed = true;
    this.#set(4);
    if (this.#state !== 4) return;
    if (!this.#upDone) {
      this.#upDone = true;
      if (this.#upload) { progress(this.#upload, type, 0, 0); progress(this.#upload, 'loadend', 0, 0); }
    }
    progress(this, type, 0, 0);
    if (this.#state === 4) progress(this, 'loadend', 0, 0);
  }
  abort() {
    if ((this.#state === 1 && this.#sent) || this.#state === 2 || this.#state === 3) this.#stop('abort');
    else this.#reset();
    if (this.#state === 4) this.#state = 0;
  }
  overrideMimeType(m) {
    if (this.#state >= 3) throw domError("Failed to execute 'overrideMimeType' on 'XMLHttpRequest': MimeType cannot be overridden when the state is LOADING or DONE.", 'InvalidStateError');
    this.#mime = String(m);
  }
  getResponseHeader(name) {
    name = String(name).toLowerCase();
    return !this.#rheaders || name === 'set-cookie' || name === 'set-cookie2' ? null : flatGet(this.#rheaders, name);
  }
  getAllResponseHeaders() {
    const h = this.#rheaders;
    if (!h) return '';
    const names = new Set();
    for (let i = 0; i < h.length; i += 2) if (h[i] !== 'set-cookie' && h[i] !== 'set-cookie2') names.add(h[i]);
    let out = '';
    for (const n of [...names].sort()) out += `${n}: ${flatGet(h, n)}\r\n`;
    return out;
  }
  #bytes() { const b = concat(this.#chunks, this.#loaded); this.#chunks = b.byteLength ? [b] : []; return b; }
  #mimeType() { return this.#mime ?? (this.#rheaders && flatGet(this.#rheaders, 'content-type')) ?? ''; }
  #decoded() {
    if (this.#textAt === this.#loaded) return this.#text;
    const b = this.#bytes(), label = /charset=\s*["']?([^;"'\s]+)/i.exec(this.#mimeType())?.[1];
    this.#text = b.byteLength ? op.decode((label && op.encodingName(label)) || 'utf-8', b, false, false) : '';
    this.#textAt = this.#loaded;
    return this.#text;
  }
  get responseText() {
    if (this.#type !== '' && this.#type !== 'text') throw domError(`Failed to read the 'responseText' property from 'XMLHttpRequest': The value is only accessible if the object's 'responseType' is '' or 'text' (was '${this.#type}').`, 'InvalidStateError');
    return this.#state < 3 || this.#failed ? '' : this.#decoded();
  }
  #document() {
    const mime = this.#mimeType().split(';')[0].trim().toLowerCase();
    const html = mime === 'text/html';
    if (html ? this.#type !== 'document' : !(mime === '' || /^(text|application)\/xml$|\+xml$/.test(mime))) return null;
    const t = this.#decoded();
    if (!t) return null;
    const doc = new globalThis.DOMParser().parseFromString(t, html ? 'text/html' : /^image\/svg/.test(mime) ? 'image/svg+xml' : 'text/xml');
    return !html && doc?.getElementsByTagName?.('parsererror').length ? null : doc;
  }
  get responseXML() {
    if (this.#type !== '' && this.#type !== 'document') throw domError("The value is only accessible if the object's 'responseType' is '' or 'document'.", 'InvalidStateError');
    if (this.#state !== 4 || this.#failed) return null;
    return this.#cache === undefined ? this.#cache = this.#document() : this.#cache;
  }
  get response() {
    const t = this.#type;
    if (t === '' || t === 'text') return this.responseText;
    if (this.#state !== 4 || this.#failed) return null;
    if (this.#cache !== undefined) return this.#cache;
    let v = null;
    if (t === 'arraybuffer') v = ownBuffer(this.#bytes());
    else if (t === 'blob') v = new Blob(KEY, { bytes: this.#bytes(), type: cleanType(this.#mimeType()) || 'text/xml' });
    else if (t === 'json') { try { v = JSON.parse(text(this.#bytes())); } catch { v = null; } } else v = this.#document();
    return this.#cache = v;
  }
}
handlers(XMLHttpRequest, ['readystatechange']);
expose('XMLHttpRequestEventTarget', XMLHttpRequestEventTarget); expose('XMLHttpRequestUpload', XMLHttpRequestUpload);
expose('XMLHttpRequest', XMLHttpRequest, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });

// ---------------------------------------------------------------- WebSocket
const sockets = new Map();
hooks.ws = (id, kind, data, code) => { sockets.get(id)?.(kind, data, code); };
I.lib('WebSocket', () => {
let nextSocket = 1;
class WebSocket extends EventTargetBase {
  #id; #url; #state = 0; #proto = ''; #binary = 'blob'; #origin;
  constructor(url, protocols = []) {
    super();
    const p = op.urlParse(String(url), baseUrl());
    if (!p) throw domError(`Failed to construct 'WebSocket': The URL '${url}' is invalid.`, 'SyntaxError');
    let href = p[0].replace(/^http(s?):/, 'ws$1:');
    if (!/^wss?:/.test(href)) throw domError(`Failed to construct 'WebSocket': The URL's scheme must be either 'http', 'https', 'ws', or 'wss'. '${p[1].slice(0, -1)}' is not allowed.`, 'SyntaxError');
    href = noHash(href);
    const list = (typeof protocols === 'object' && protocols !== null && protocols[Symbol.iterator] ? [...protocols] : [protocols]).map(String);
    if (list.some(x => !TOKEN.test(x)) || new Set(list.map(x => x.toLowerCase())).size !== list.length) throw domError(`Failed to construct 'WebSocket': The subprotocol '${list}' is invalid.`, 'SyntaxError');
    this.#url = href; this.#origin = href.split('/').slice(0, 3).join('/');
    const id = this.#id = nextSocket++;
    sockets.set(id, (kind, data, code) => this.#on(kind, data, code));
    op.wsOpen(id, href, list);
  }
  #on(kind, data, code) {
    if (kind === 'refused') { sockets.delete(this.#id); this.#state = 3; fire(this, 'error'); return; } // by the policy of the page: Chrome sends no close event then
    if (kind === 'open') {
      if (this.#state !== 0) return;
      this.#state = 1; this.#proto = data || '';
      fire(this, 'open');
    } else if (kind === 'message') {
      if (this.#state !== 1) return;
      if (typeof data !== 'string') data = this.#binary === 'blob' ? new Blob(KEY, { bytes: toBytes(data), type: '' }) : ownBuffer(toBytes(data));
      fire(this, 'message', { data, origin: this.#origin }, MessageEvent);
    } else if (kind === 'error') fire(this, 'error');
    else if (kind === 'close') {
      if (this.#state === 3) return;
      this.#state = 3; sockets.delete(this.#id);
      code = code || 1005;
      fire(this, 'close', { code, reason: data || '', wasClean: code !== 1006 }, CloseEvent);
    }
  }
  get url() { return this.#url; }
  get readyState() { return this.#state; }
  get bufferedAmount() { return 0; }
  get extensions() { return ''; }
  get protocol() { return this.#proto; }
  get binaryType() { return this.#binary; }
  set binaryType(v) { if (v === 'blob' || v === 'arraybuffer') this.#binary = v; }
  send(data) {
    if (this.#state === 0) throw domError("Failed to execute 'send' on 'WebSocket': Still in CONNECTING state.", 'InvalidStateError');
    if (this.#state !== 1) return;
    op.wsSend(this.#id, isBlob(data) ? blobBytes(data) : isBuffer(data) ? toBytes(data).slice() : wf(data));
  }
  close(code, reason) {
    if (code !== undefined) {
      code = Math.trunc(Number(code)) || 0;
      if (code !== 1000 && !(code >= 3000 && code <= 4999)) throw domError(`Failed to execute 'close' on 'WebSocket': The close code must be either 1000, or between 3000 and 4999. ${code} is neither.`, 'InvalidAccessError');
    }
    reason = reason === undefined ? '' : wf(reason);
    if (reason && utf8(reason).byteLength > 123) throw domError("Failed to execute 'close' on 'WebSocket': The close reason must not be greater than 123 UTF-8 bytes.", 'SyntaxError');
    if (this.#state >= 2) return;
    this.#state = 2;
    op.wsClose(this.#id, code ?? 1000, reason);
  }
}
handlers(WebSocket, ['open', 'message', 'error', 'close']);
pub('WebSocket', WebSocket, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
return { WebSocket };
});

// ---------------------------------------------------------------- EventSource
I.lib('EventSource', () => {
class EventSource extends EventTargetBase {
  #url; #state = 0; #cred; #id = 0; #retry = 3000; #last = ''; #timer = 0; #tail = EMPTY; #data = []; #type = ''; #pendingId = ''; #first = true; #cr = false;
  constructor(url, init) {
    super();
    const p = op.urlParse(String(url), baseUrl());
    if (!p) throw domError(`Failed to construct 'EventSource': Cannot open an EventSource to '${url}'. The URL is invalid.`, 'SyntaxError');
    this.#url = p[0]; this.#cred = !!init?.withCredentials;
    this.#connect();
  }
  get url() { return this.#url; }
  get readyState() { return this.#state; }
  get withCredentials() { return this.#cred; }
  close() {
    this.#state = 2;
    if (this.#timer) { cancelLater(this.#timer); this.#timer = 0; }
    if (this.#id && reqs.delete(this.#id)) op.abort(this.#id);
    this.#id = 0;
  }
  #connect() {
    const id = this.#id = nextReq++, h = ['accept', 'text/event-stream', 'cache-control', 'no-store'];
    if (this.#last) h.push('last-event-id', latin1(utf8(this.#last)));
    this.#tail = EMPTY; this.#data = []; this.#type = ''; this.#first = true; this.#cr = false; this.#pendingId = this.#last;
    reqs.set(id, {
      onResponse: (status, _t, _u, headers) => {
        if (status !== 200 || !/^text\/event-stream\s*(;|$)/i.test(flatGet(lowerNames(headers), 'content-type') ?? '')) {
          this.close(); fire(this, 'error'); return;
        }
        this.#state = 1; fire(this, 'open');
      },
      onChunk: c => this.#feed(c), onDone: () => this.#again(), onFail: why => { if (/BLOCKED_BY_CSP/.test(why)) { this.close(); fire(this, 'error'); } else this.#again(); },
    });
    op.fetch(id, noHash(this.#url), 'GET', h, null, 'fetch', this.#cred ? 'include' : 'same-origin', 'follow', 'cors+own');
  }
  #again() {
    if (this.#state === 2) return;
    this.#id = 0; this.#state = 0;
    fire(this, 'error');
    if (this.#state === 0) this.#timer = later(() => { this.#timer = 0; if (this.#state === 0) this.#connect(); }, this.#retry);
  }
  #feed(c) {
    const b = this.#tail.length ? concat([this.#tail, c]) : c;
    let from = 0;
    for (let i = this.#tail.length; i < b.length; i++) {
      const x = b[i];
      if (x === 10 && this.#cr && i === from) { from = i + 1; this.#cr = false; continue; } // LF of a CRLF pair
      this.#cr = false;
      if (x !== 10 && x !== 13) continue;
      let line = op.decode('utf-8', b.subarray(from, i), false, true);
      if (this.#first) { this.#first = false; if (line.charCodeAt(0) === 0xFEFF) line = line.slice(1); }
      from = i + 1; this.#cr = x === 13;
      this.#line(line);
      if (this.#state !== 1) return;
    }
    this.#tail = b.slice(from);
  }
  #line(s) {
    if (s === '') {
      this.#last = this.#pendingId;
      const data = this.#data, type = this.#type;
      this.#data = []; this.#type = '';
      if (data.length) fire(this, type || 'message', { data: data.join('\n'), origin: this.#url.split('/').slice(0, 3).join('/'), lastEventId: this.#last }, MessageEvent);
      return;
    }
    const i = s.indexOf(':');
    if (i === 0) return;
    const k = i < 0 ? s : s.slice(0, i);
    let v = i < 0 ? '' : s.slice(i + 1);
    if (v[0] === ' ') v = v.slice(1);
    if (k === 'data') this.#data.push(v);
    else if (k === 'event') this.#type = v;
    else if (k === 'id') { if (!v.includes('\0')) this.#pendingId = v; }
    else if (k === 'retry' && /^\d+$/.test(v)) this.#retry = Number(v);
  }
}
handlers(EventSource, ['open', 'message', 'error']);
pub('EventSource', EventSource, { CONNECTING: 0, OPEN: 1, CLOSED: 2 });
return { EventSource };
});

// ---------------------------------------------------------------- Worker
// MessagePort and structured cloning come from 20-platform.js. Ports and blobs cannot be serialized to bytes, so they
// are swapped for a marker array before serializing and swapped back after.
const MARK = '\u0000rl:host';
const isPort = v => !!globalThis.MessagePort && v instanceof globalThis.MessagePort;
// Bytes of a cloned message, with markers for the ports of `list` and for blobs; `revive` puts them back.
const hostMarker = list => { const host = v => isPort(v) ? [MARK, 'port', list.indexOf(v)] : isBlob(v) ? v instanceof File ? [MARK, 'file', blobBytes(v), v.type, v.name, v.lastModified] : [MARK, 'blob', blobBytes(v), v.type] : v instanceof FileList ? [MARK, 'files', ...Array.from(v, host)] : null; return host; };
I.pack = (value, list) => { const special = hasHost(value, new Set()); return op.serialize([special, special ? swapOut(value, hostMarker(list), new Map()) : value]); };
I.revive = (value, ports) => swapIn(value, m => reviveHost(m, ports), new Map());
const isPlain = v => { if (Array.isArray(v)) return true; const p = Object.getPrototypeOf(v); return p === null || p === Object.prototype; };
function hasHost(v, seen) {
  if (typeof v !== 'object' || v === null || seen.has(v) || ArrayBuffer.isView(v)) return false;
  if (isBlob(v) || isPort(v) || v instanceof FileList) return true;
  seen.add(v);
  if (v instanceof Map) { for (const [k, x] of v) if (hasHost(k, seen) || hasHost(x, seen)) return true; return false; }
  if (v instanceof Set) { for (const x of v) if (hasHost(x, seen)) return true; return false; }
  if (isPlain(v)) for (const k of Object.keys(v)) { const x = v[k]; if (typeof x === 'object' && hasHost(x, seen)) return true; }
  return false;
}
function swapOut(v, host, seen) {
  if (typeof v !== 'object' || v === null) return v;
  const h = host(v);
  if (h) return h;
  if (seen.has(v)) return seen.get(v);
  if (v instanceof Map) { const m = new Map(); seen.set(v, m); for (const [k, x] of v) m.set(swapOut(k, host, seen), swapOut(x, host, seen)); return m; }
  if (v instanceof Set) { const m = new Set(); seen.set(v, m); for (const x of v) m.add(swapOut(x, host, seen)); return m; }
  if (!isPlain(v)) return v;
  const out = Array.isArray(v) ? new Array(v.length) : {};
  seen.set(v, out);
  for (const k of Object.keys(v)) Real.defineProperty(out, k, { value: swapOut(v[k], host, seen), writable: true, enumerable: true, configurable: true });
  return out;
}
function swapIn(v, revive, seen) {
  if (typeof v !== 'object' || v === null) return v;
  if (seen.has(v)) return seen.get(v);
  if (Array.isArray(v) && v[0] === MARK) { const x = revive(v); seen.set(v, x); return x; }
  seen.set(v, v);
  if (v instanceof Map) { const e = [...v]; v.clear(); for (const [k, x] of e) v.set(swapIn(k, revive, seen), swapIn(x, revive, seen)); }
  else if (v instanceof Set) { const e = [...v]; v.clear(); for (const x of e) v.add(swapIn(x, revive, seen)); }
  else if (isPlain(v)) for (const k of Object.keys(v)) { const x = v[k]; if (typeof x === 'object' && x !== null) v[k] = swapIn(x, revive, seen); }
  return v;
}
const reviveHost = (m, ports) => m[1] === 'port' ? ports[m[2]] : m[1] === 'blob' ? new Blob(KEY, { bytes: m[2], type: m[3] })
  : m[1] === 'files' ? new FileList(KEY, m.slice(2).map(x => reviveHost(x, ports))) : new File(KEY, '', { bytes: m[2], type: m[3], name: m[4], modified: m[5] });

/// One end of a page <-> worker connection. A port that crosses it gets an id known to both ends; each end
/// forwards what its own port receives.
class Link {
  constructor(side, send, onMessage) { this.side = side; this.n = 0; this.raw = send; this.onMessage = onMessage; this.ports = new Map(); }
  bridge(id, port) {
    this.ports.set(id, port);
    port.addEventListener('message', e => { this.post(e.data, e.ports, id); });
    port.start();
  }
  post(value, transfer, port = null) {
    const list = transfer ? [...transfer] : [], moved = new Map();
    if (typeof value === 'object' && value !== null || typeof value === 'function' || typeof value === 'symbol' || list.length) value = I.clone(value, list, moved);
    const ports = [...moved.values()], ids = ports.map(() => this.side + ++this.n), special = hasHost(value, new Set());
    this.raw(op.serialize([port, special, ids, special ? swapOut(value, hostMarker(ports), new Map()) : value]));
    ports.forEach((p, i) => this.bridge(ids[i], p));
  }
  receive(bytes) {
    const [port, special, ids, raw] = op.deserialize(bytes);
    const ports = ids.map(id => { const c = new globalThis.MessageChannel(); this.bridge(id, c.port2); return c.port1; });
    const value = special ? I.revive(raw, ports) : raw;
    if (port === null) this.onMessage(value, ports); else this.ports.get(port)?.postMessage(value, ports);
  }
}
// A structured clone as bytes, for another JS world of the page. Throws for values that cannot be cloned.
I.packValue = v => I.pack(typeof v === 'object' && v !== null || typeof v === 'function' || typeof v === 'symbol' ? I.clone(v) : v, []);
I.unpackValue = bytes => { const [special, v] = op.deserialize(bytes); return special ? I.revive(v, []) : v; };
const transferOf = o => Array.isArray(o) ? o : o?.transfer;
const workers = new Map();
let nextWorker = 1;
hooks.worker = (id, kind, data) => { workers.get(id)?.(kind, data); };
/// What to load (null: nothing there), the address the worker sees, and its type.
function workerScript(cls, url, options) {
  const p = op.urlParse(String(url), baseUrl());
  if (!p) throw domError(`Failed to construct '${cls}': '${url}' is not a valid URL.`, 'SyntaxError');
  const type = options?.type === undefined ? 'classic' : oneOf(options.type, ['classic', 'module'], 'WorkerType');
  let href = p[0];
  if (p[1] === 'blob:') { // the worker thread cannot see this page's blob registry
    const b = objectUrls.get(noHash(href));
    href = b ? 'data:text/javascript;base64,' + op.btoa(latin1(blobBytes(b))) : null;
  } else if (p[1] !== 'data:' && p[10] !== ownOrigin()) throw domError(`Failed to construct '${cls}': Script at '${href}' cannot be accessed from origin '${ownOrigin()}'.`, 'SecurityError');
  return { href, shown: p[0], type };
}
class Worker extends EventTargetBase {
  #id; #link;
  constructor(url, options) {
    super();
    const { href, shown, type } = workerScript('Worker', url, options), id = this.#id = nextWorker++;
    if (href === null) { task(() => fire(this, 'error')); return; }
    this.#link = new Link('p', bytes => op.workerPost(id, bytes), (data, ports) => fire(this, 'message', { data, ports }, MessageEvent));
    workers.set(id, (kind, data) => {
      if (kind === 'message') this.#link.receive(data);
      else if (kind === 'error') { if (fire(this, 'error', { message: String(data), filename: shown, cancelable: true }, ErrorEvent)) op.reportError(String(data), ''); }
      else if (kind === 'failed') { workers.delete(id); op.reportError('Worker: ' + data, ''); fire(this, 'error'); }
    });
    op.workerStart(id, href, type === 'module', shown, options?.name === undefined ? '' : String(options.name), false);
  }
  postMessage(value, options) {
    if (workers.has(this.#id)) this.#link.post(value, transferOf(options));
  }
  terminate() { if (workers.delete(this.#id)) op.workerStop(this.#id); }
}
handlers(Worker, ['message', 'messageerror', 'error']);
expose('Worker', Worker);
/// One client of a worker that all pages of the same context and origin share. Its port crosses a Link like any other
/// port that is sent to a worker; both ends call it 'connect'.
class SharedWorker extends EventTargetBase {
  #port;
  constructor(url, options) {
    super();
    if (!arguments.length) throw new TypeError("Failed to construct 'SharedWorker': 1 argument required, but only 0 present.");
    if (options !== undefined && options !== null && typeof options !== 'object' && typeof options !== 'function') options = { name: options };
    const { href, shown, type } = workerScript('SharedWorker', url, options), id = nextWorker++, c = new globalThis.MessageChannel();
    this.#port = c.port1;
    if (href === null) { task(() => fire(this, 'error')); return; }
    const link = new Link('p', bytes => op.workerPost(id, bytes));
    workers.set(id, (kind, data) => {
      if (kind === 'message') link.receive(data);
      else if (kind === 'failed') { workers.delete(id); op.reportError('SharedWorker: ' + data, ''); fire(this, 'error'); }
    });
    op.workerStart(id, href, type === 'module', shown, options?.name === undefined ? '' : String(options.name), true);
    link.bridge('connect', c.port2);
  }
  get port() { return this.#port; }
}
handlers(SharedWorker, ['error']);
expose('SharedWorker', SharedWorker);
/// A link with `download` was clicked. True: the file is on its way, the link must not be followed.
I.download = (url, name) => { if (!/^blob:/i.test(url)) return op.download(url, name); const b = objectUrls.get(noHash(url)); return !!b && op.download(url, name, blobBytes(b), b.type); };
hooks.blobBytes = url => { const b = objectUrls.get(noHash(url)); return b ? blobBytes(b) : null; };
hooks.blobType = url => objectUrls.get(noHash(url))?.type ?? '';

const illegal = () => { throw new TypeError('Illegal constructor'); };
class WorkerGlobalScope extends EventTarget { constructor() { illegal(); super(); } }
class DedicatedWorkerGlobalScope extends WorkerGlobalScope { }
class SharedWorkerGlobalScope extends WorkerGlobalScope { }
handlers(SharedWorkerGlobalScope, ['connect']);
// Names a worker must not have: libraries look at them to find out where they run.
const PAGE_ONLY = /^(HTML|SVG|MathML|CSS|Mouse|Keyboard|Pointer|Touch|Focus|Drag|Input|Composition|Wheel|Window|Document|Node|Element|Attr|Range|Selection|Tree|Character|Shadow|Mutation|Intersection|Resize|DOMParser|DOMImpl|DOMToken|XMLSer|XPath|XSLT|Navigation|History|Screen|BarProp|Custom(?!Event)|MediaQ|Storage$|NamedNode|Processing|StyleSheet|MediaList|Validity|Radio|VisualV|Plugin|MimeType|PopState|HashChange|PageTrans|BeforeUnload)|^(window|document|top|parent|frames|frameElement|opener|length|closed|status|event|external|history|navigation|localStorage|sessionStorage|screen|visualViewport|clientInformation|customElements|originAgentCluster|devicePixelRatio|chrome|alert|confirm|prompt|open|stop|print|focus|blur|find|getComputedStyle|getSelection|matchMedia|moveBy|moveTo|resizeBy|resizeTo|captureEvents|releaseEvents|requestIdleCallback|cancelIdleCallback|Text|Comment|CDATASection|Image|Audio|Option|SharedWorker|locationbar|menubar|personalbar|scrollbars|statusbar|toolbar)$|^(inner|outer)(Width|Height)$|^(screen|scroll|page)(X|Y|Left|Top|To|By|XOffset|YOffset)$|^scroll$/;
const WORKER_EVENTS = new Set(['onmessage', 'onmessageerror', 'onerror', 'onlanguagechange', 'onoffline', 'ononline', 'onrejectionhandled', 'onunhandledrejection']);
/// Inside a shared worker: every client has its own Link and a number below 0.
function serveClients(G) {
  const hook = hooks.worker, links = new Map();
  hooks.worker = (id, kind, data) => {
    if (id >= 0) return hook(id, kind, data);
    if (kind === 'message') links.get(id)?.receive(data);
    else if (kind === 'gone') links.delete(id);
    else if (kind === 'connect') {
      const link = new Link('w', bytes => op.workerPost(id, bytes)), c = new globalThis.MessageChannel();
      links.set(id, link); link.bridge('connect', c.port2);
      fire(G, 'connect', { data: '', ports: Object.freeze([c.port1]), source: c.port1 }, MessageEvent);
    }
  };
}
/// Called once inside a worker's own context, returns the prototype of its global object. The page of a dedicated
/// worker is reached with worker id 0 in both directions.
hooks.workerScope = () => {
  const G = globalThis, shared = I.env.workerShared, Scope = shared ? SharedWorkerGlobalScope : DedicatedWorkerGlobalScope;
  const link = shared ? serveClients(G) : new Link('w', bytes => op.workerPost(0, bytes), (data, ports) => fire(G, 'message', { data, ports }, MessageEvent));
  if (link) workers.set(0, (kind, data) => { if (kind === 'message') link.receive(data); });
  const def = (k, v, o = G) => Real.defineProperty(o, k, { value: v, writable: true, enumerable: o === G && !/^[A-Z]/.test(k), configurable: true });
  const loc = G.location, on = {}; for (const k of ['addEventListener', 'removeEventListener', 'dispatchEvent']) on[k] = G[k];
  Real.defineProperty(G, 'location', { get: Real.getOwnPropertyDescriptor({ get location() { return loc; } }, 'location').get, enumerable: true, configurable: true });
  for (const k of Real.getOwnPropertyNames(G)) if (PAGE_ONLY.test(k) || k.startsWith('on') && !WORKER_EVENTS.has(k) || shared && /^(postMessage|onmessage|onmessageerror)$/.test(k)) delete G[k];
  for (const k in on) def(k, { [k](type, x, options) { return Reflect.apply(on[k], this ?? G, [type, x, options]); } }[k]);
  def('WorkerGlobalScope', WorkerGlobalScope); def(Scope.name, Scope);
  def('self', G); def('name', I.env.workerName || '');
  if (link) def('postMessage', { postMessage(value, options) { link.post(value, transferOf(options)); } }.postMessage);
  // what the script has already sent through its ports still goes out
  def('close', { close() { op.workerStop(0, true); task(() => op.workerStop(0)); } }.close);
  def('importScripts', { importScripts(...urls) {
    if (I.env.worker === 'module') throw new TypeError("Failed to execute 'importScripts' on 'WorkerGlobalScope': Module scripts don't support importScripts().");
    const list = urls.map(u => { const p = op.urlParse(String(u), baseUrl()); if (!p) throw domError(`Failed to execute 'importScripts' on 'WorkerGlobalScope': The URL '${u}' is invalid.`, 'SyntaxError'); return p; });
    for (const p of list) {
      const b = p[1] === 'blob:' ? objectUrls.get(noHash(p[0])) : null;
      try { op.importScript(b ? 'data:text/javascript;base64,' + op.btoa(latin1(blobBytes(b))) : p[0]); }
      catch (e) { throw e instanceof Error && e.name === 'NetworkError' && !(e instanceof G.DOMException) ? domError(e.message, 'NetworkError') : e; }
    }
  } }.importScripts);
  return Scope.prototype;
};
