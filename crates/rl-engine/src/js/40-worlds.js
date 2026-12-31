// Isolated worlds: several JS worlds on one document. Body of function(rl, globalThis).
// Every world has its own globals, prototypes and node wrappers. The main world of a frame owns what belongs to the page:
// tree changes, event dispatch, form state, focus, selection, scrolling, history. An isolated world asks it through `far`;
// the main world tells the isolated ones what they have to know through `op.peer`. Only plain values cross (see frames.rs).
// Nothing here runs in a page that has no isolated world.
'use strict';
const { op, hooks, i: I } = rl, G = globalThis;
const { Array, DOMException, ErrorEvent, Event, File, Map, Object, Proxy, RangeError, ReferenceError, Set, SyntaxError, Touch, TypeError, WeakMap } = G;
const { getPrototypeOf, getOwnPropertyDescriptor, getOwnPropertyNames, defineProperty } = Object;
const MAIN = 0;

// ---------------------------------------------------------------- values
// [kind, ...]: 1 node, 2 window, 3 structured clone, 4 list, 5 Touch
const enc = v => {
  if (v === null || typeof v !== 'object' && typeof v !== 'function') return typeof v === 'symbol' ? null : v;
  if (I.isNode(v)) return I.isMine(v) ? [1, I.idOf(v)] : null;
  if (v === G) return [2];
  if (v instanceof Touch) { const o = [5]; for (const k of Object.keys(v)) o.push(k, enc(v[k])); return o; }
  if (!Array.isArray(v) || !v.some(x => I.isNode(x) || x instanceof Touch)) try { return [3, I.packValue(v)]; } catch { if (!Array.isArray(v)) return null; }
  const o = [4]; for (const x of v) o.push(enc(x)); return o;
};
const dec = v => {
  if (typeof v !== 'object' || v === null) return v;
  switch (v[0]) {
    case 1: return I.wrap(v[1]);
    case 2: return G;
    case 3: return I.unpackValue(v[1]);
    case 5: { const o = {}; for (let k = 1; k < v.length; k += 2) o[v[k]] = dec(v[k + 1]); return new Touch(o); }
    default: return v.slice(1).map(dec);
  }
};
const ERRORS = { TypeError, RangeError, SyntaxError, ReferenceError };
// Call a function of another world. Its errors come back as errors of this world.
const call = (world, name, args) => {
  try { return op.peer(world, name, ...args); } catch (e) {
    const C = ERRORS[e.name]; throw C ? new C(e.message) : e.name === 'Error' ? e : new DOMException(e.message, e.name);
  }
};

// ---------------------------------------------------------------- events
// Event classes of this world, by name.
const classes = new Map();
for (const name of getOwnPropertyNames(G)) { const C = getOwnPropertyDescriptor(G, name).value; if (typeof C === 'function' && C.prototype && (C === Event || C.prototype instanceof Event)) classes.set(name, C); }
const COMPUTED = new Set('x y pageX pageY offsetX offsetY layerX layerY which fromElement toElement wheelDelta wheelDeltaX wheelDeltaY'.split(' '));
let fieldsOf = null; // prototype -> [class name, [field, getter] ...]
const fields = e => {
  if (fieldsOf === null) {
    fieldsOf = new Map();
    for (const [name, C] of classes) { const l = [name]; for (let p = C.prototype; p !== Event.prototype; p = getPrototypeOf(p)) for (const k of getOwnPropertyNames(p)) { const g = getOwnPropertyDescriptor(p, k).get; if (g && !COMPUTED.has(k)) l.push([k, g]); } if (!fieldsOf.has(C.prototype)) fieldsOf.set(C.prototype, l); }
  }
  for (let p = getPrototypeOf(e); p !== null; p = getPrototypeOf(p)) { const l = fieldsOf.get(p); if (l !== undefined) return l; }
  const C = classes.get(Object.prototype.toString.call(e).slice(8, -1)); return C && fieldsOf.get(C.prototype) || ['Event']; // made in another window
};
const packEvent = e => {
  const l = fields(e), o = [l[0], e.type, e.bubbles, e.cancelable, e.composed, e.isTrusted, I.eventTime(e)];
  for (let k = 1; k < l.length; k++) { const v = l[k][1].call(e); if (v !== null && v !== undefined) o.push(l[k][0], enc(v)); }
  return o;
};
const makeEvent = o => {
  const init = { bubbles: o[2], cancelable: o[3], composed: o[4] }; for (let k = 7; k < o.length; k += 2) init[o[k]] = dec(o[k + 1]);
  const e = new (classes.get(o[0]) ?? Event)(o[1], init); if (o[5]) I.setTrusted(e); I.eventTime(e, o[6]); return e;
};
const targetId = t => t === G ? -2 : I.idOf(t), targetOf = id => id === -2 ? G : I.wrap(id);

// ================================================================ the main world
let worlds = null; // numbers of the isolated worlds of this frame
let sender = 0, tokens = 0;
const tell = (name, ...a) => { for (const w of worlds) call(w, name, a); };
// Called by the dispatcher with the path of an event. Returns null when no isolated world listens.
const showEvent = (e, path) => {
  const from = sender; sender = 0;
  const first = path[0]; if (first !== G && !I.isNode(first)) return null;
  if (first === G && (e instanceof ErrorEvent || e.type === 'unhandledrejection' || e.type === 'rejectionhandled')) return null;
  const ids = []; for (let k = 0; k < path.length; k++) ids.push(targetId(path[k]));
  const type = e.type; let packed = null, to = null; const token = ++tokens;
  for (const w of worlds) {
    const at = call(w, 'wants', [type, ids]); if (at === null && w !== from) continue;
    if (w === from) call(w, 'takeEvent', [token, ids]); else call(w, 'newEvent', [token, ids, packed ??= packEvent(e)]);
    (to ??= []).push([w, at === null ? null : new Set(at)]);
  }
  return to === null ? null : {
    step(k, phase, capture, canceled) { let r = canceled ? 4 : 0; for (const [w, at] of to) { if (at === null || !at.has(k)) continue; r |= call(w, 'stepEvent', [token, k, phase, capture, (r & 4) !== 0]); if (r & 2) break; } return r; },
    end() { for (const [w] of to) call(w, 'endEvent', [token]); },
  };
};
const observing = new Set(); // worlds with a MutationObserver
let edits = null; const rangeWorlds = new Set();
// Live ranges of all worlds follow the changes of the document.
const allRanges = {
  data(n, ...a) { edits?.data(n, ...a); rangeCall('data', I.idOf(n), ...a); },
  insert(p, b, count) { edits?.insert(p, b, count); rangeCall('insert', p, b, count); },
  split(n, m, o) { edits?.split(n, m, o); rangeCall('split', I.idOf(n), I.idOf(m), o); },
  join(n, m, len) { edits?.join(n, m, len); rangeCall('join', I.idOf(n), I.idOf(m), len); },
};
const rangeCall = (...a) => { for (const w of rangeWorlds) call(w, 'rangeEdit', a); };
const editRanges = (e, name, a, b, c, d) => { if (e) e[name](name === 'insert' ? a : I.wrap(a), name === 'split' || name === 'join' ? I.wrap(b) : b, c, d); };
const lists = new WeakMap(); let nextList = 1; // file list -> number
const listNumber = f => { let n = lists.get(f); if (n === undefined) lists.set(f, n = nextList++); return n; };
const Node = G.Node, Document = G.Document, cloneNode = Node.prototype.cloneNode, attachShadow = G.Element.prototype.attachShadow;
const docOpen = Document.prototype.open, docWrite = Document.prototype.write, docClose = Document.prototype.close;
const toBlobs = l => l.map(([name, type, lastModified, bytes]) => new File([bytes], name, { type, lastModified }));

const main = {
  join(w) {
    if (worlds === null) {
      worlds = []; I.setShowEvent(showEvent); I.peers = { platform() { tell('platform', I.platformState()); }, media(...a) { tell('media', ...a); } };
    }
    worlds.push(w);
  },
  page: k => I.page[k],
  platformState: () => I.platformState(),
  // tree
  insert: I.insertId, remove: I.removeId, replaceKids: I.replaceKids, kidsChanged: id => I.kidsChanged(I.wrap(id)),
  setAttr: (id, n, v) => I.setAttr(I.wrap(id), n, v), removeAttr: (id, n) => I.removeAttr(I.wrap(id), n), setAttrNS: (id, ns, n, v) => I.setAttrNS(I.wrap(id), ns, n, v),
  setData: (id, s, o, n, added) => I.setData(I.wrap(id), s, o, n, added),
  clone: (id, deep) => I.idOf(cloneNode.call(I.wrap(id), deep)),
  pend: id => I.pend(id), pending: id => I.pending(id),
  create(local, is) { const el = I.ce?.active ? I.ce.create(local, is) : null; return el ? I.idOf(el) : -1; },
  attachShadow: (id, mode, delegatesFocus, slotAssignment, clonable, serializable) => I.idOf(attachShadow.call(I.wrap(id), { mode, delegatesFocus, slotAssignment, clonable, serializable })),
  shadowOpts: id => I.shadowOpts(id),
  docOpen: () => { docOpen.call(I.document); }, docWrite: s => { docWrite.call(I.document, s); }, docClose: () => { docClose.call(I.document); },
  // events
  dispatch(w, target, packed) { const e = makeEvent(packed); sender = w; return !I.fireEvent(targetOf(target), e); },
  // observers and ranges
  watch(w, on) {
    if (on) observing.add(w); else observing.delete(w);
    I.setMoForward(observing.size === 0 ? null : (name, ...a) => { for (const x of observing) call(x, name, a); });
    I.moWatch(on ? 1 : -1);
  },
  ranges(w) {
    rangeWorlds.add(w); if (rangeWorlds.size > 1) return;
    edits = I.ranges ?? null; I.ranges = allRanges; I.addRanges = e => { edits = e; return allRanges; };
    I.removeHooks.push((p, k) => { for (const x of rangeWorlds) call(x, 'rangeRemove', [p, k]); }); I.hooksChanged();
  },
  rangeEdit(name, ...a) { const e = I.ranges; editRanges(e, name, ...a); },
  selection: () => I.selection(), setSelection: p => I.setSelection(p),
  // element state
  getState(id, k) { const s = I.elementState(I.wrap(id)); if (k === 'def') return s.def ? !!s.def.formAssociated : undefined; return enc(s[k]); },
  setState(id, k, v) { const s = I.elementState(I.wrap(id)); if (v === undefined) delete s[k]; else s[k] = dec(v); },
  fileList(id) { const f = I.elementState(I.wrap(id)).files; return f ? [listNumber(f), f.length] : f; },
  file(id, k) { const f = I.elementState(I.wrap(id)).files[k]; return [f.name, f.type, f.lastModified, I.blobBytes(f)]; },
  setFiles(id, l) { return listNumber(I.elementState(I.wrap(id)).files = toBlobs(l)); },
  setActive: id => I.setActive(I.wrap(id)), focus: id => I.focusElement(I.wrap(id)),
  elScroll: id => I.html.elScroll(I.wrap(id)), setScroll: (id, x, y) => I.html.setScroll(I.wrap(id), x, y),
  popover: (id, on) => (on ? I.html.showPopover : I.html.hidePopover).call(I.wrap(id)),
  reset: id => I.html.reset.call(I.wrap(id)), submit: (f, b, ask) => (ask ? I.requestSubmit : I.submitForm)(I.wrap(f), I.wrap(b)),
  syncState: root => I.syncState(root), toDataURL: id => I.html.toDataURL.call(I.wrap(id)),
  objectUrl: (u, bytes, type) => I.addObjectURL(u, bytes, type), revokeUrl: u => I.revokeObjectURL(u),
  // window
  navigate: (u, replace) => { I.platform.navigate(u, replace); }, reload: () => I.platform.reload(), historyGo: n => I.platform.historyGo(n),
  historyState: (b, u, replace) => I.platform.historyState(b, u, replace), scrollTo: (x, y) => I.platform.scrollTo(x, y), message: (b, origin, from) => I.platform.message(b, origin, from),
};

// ================================================================ an isolated world
const events = new Map(); // token -> {e, path}
let sent = null, far = null;
const SHARED = new Set('value checked indet sel selected none userText custom ret modal popover defv volume muted rate forceAsync loading natural vmsg is clickX clickY wasOn parserForm popTarget assigned files def'.split(' '));
const fileLists = new Map(); // number -> files of this world
const getFiles = id => {
  const r = far('fileList', id); if (!r) return r; const [n, count] = r; let l = fileLists.get(n);
  if (l === undefined) { const raw = []; for (let k = 0; k < count; k++) raw.push(far('file', id, k)); fileLists.set(n, l = toBlobs(raw)); }
  return l;
};
// State that 12-html.js keeps per element. The names in SHARED live in the main world.
const stateHandler = {
  get(t, k) { if (typeof k !== 'string' || !SHARED.has(k)) return t.own[k]; if (k === 'files') return getFiles(t.id); const v = far('getState', t.id, k); return k === 'def' ? v === undefined ? v : { formAssociated: v, cbs: {}, disableInternals: true } : dec(v); },
  set(t, k, v) {
    if (typeof k !== 'string' || !SHARED.has(k)) t.own[k] = v;
    else if (k !== 'files') far('setState', t.id, k, enc(v));
    else if (!v) far('setState', t.id, k, v);
    else if (fileLists.get(far('fileList', t.id)?.[0]) !== v) fileLists.set(far('setFiles', t.id, v.map(f => [f.name, f.type, f.lastModified, I.blobBytes(f)])), v);
    return true;
  },
  deleteProperty(t, k) { if (typeof k === 'string' && SHARED.has(k)) far('setState', t.id, k, undefined); else delete t.own[k]; return true; },
  has(t, k) { return SHARED.has(k) || k in t.own; },
};
let ownEdits = null, ownMover = null;
const isolated = {
  platform(s) { I.setPlatformState(s); },
  media(print, dark, reduced) { I.setMedia({ print, dark, reduced }); },
  geometry() { I.checkObservers(); },
  // Positions in the path of an event where this world has listeners.
  wants(type, ids) { let o = null; for (let k = 0; k < ids.length; k += 2) { const t = ids[k] === -2 ? G : I.wrappers[ids[k]]; if (t && I.listensTo(t, type)) (o ??= []).push(k); } return o; },
  takeEvent(token, ids) { events.set(token, { e: sent, path: ids.map(targetOf) }); },
  newEvent(token, ids, packed) { events.set(token, { e: makeEvent(packed), path: ids.map(targetOf) }); },
  stepEvent(token, k, phase, capture, canceled) { const x = events.get(token); return I.eventStep(x.e, x.path, k, phase, capture, canceled); },
  endEvent(token) { const x = events.get(token); events.delete(token); I.eventEnd(x.e, x.path); },
  record: I.record, keepWatching: I.keepWatching,
  rangeEdit(name, ...a) { editRanges(ownEdits, name, ...a); }, rangeRemove(p, k) { ownMover?.(p, k); },
};
const setUp = world => {
  const NEEDS_WORLD = new Set(['dispatch', 'watch', 'ranges', 'join']);
  far = I.far = (name, ...a) => call(MAIN, name, NEEDS_WORLD.has(name) ? [world, ...a] : a);
  far('join');
  for (const k of ['url', 'readyState', 'active']) defineProperty(I.page, k, { get: () => far('page', k), set() { }, configurable: true });
  defineProperty(I.page, 'width', { get: () => G.innerWidth }); defineProperty(I.page, 'height', { get: () => G.innerHeight }); defineProperty(I.page, 'dpr', { get: () => G.devicePixelRatio });
  I.farState = id => new Proxy({ id, own: {} }, stateHandler);
  I.sendEvent = (target, e) => { const old = sent; sent = e; try { return far('dispatch', targetId(target), packEvent(e)); } finally { sent = old; } };
  I.addRanges = (e, m) => {
    ownEdits = e; ownMover = m; far('ranges');
    return { split: (n, x, o) => far('rangeEdit', 'split', I.idOf(n), I.idOf(x), o), join: (n, x, len) => far('rangeEdit', 'join', I.idOf(n), I.idOf(x), len) };
  };
  I.setFar(far); I.setPlatformState(far('platformState'));
  if (I.env?.load) I.env.load = undefined; // the main world loads images and media
};

// ---------------------------------------------------------------- hooks
let table = main;
hooks.peer = (name, ...a) => table[name](...a);
const init = hooks.init; hooks.init = env => { init(env); if (env.world !== MAIN) { table = isolated; setUp(env.world); } };
for (const k of ['load', 'resize', 'geometry']) { const f = hooks[k]; hooks[k] = function (...a) { const r = f.apply(this, a); if (worlds !== null) { I.peers.platform(); tell('geometry'); } return r; }; }
