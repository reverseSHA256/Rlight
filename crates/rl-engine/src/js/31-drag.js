// Drag and drop: DataTransfer, and the drag that the mouse starts on a draggable element. Made on the first use.
// Order of the events and what each of them may read are those of Chrome.
'use strict';
const op = rl.op, I = rl.i, G = globalThis, { Object, Array, WeakMap, String, TypeError, DOMException, File, Symbol, queueMicrotask } = G;
const { freeze, defineProperty } = Object, { parse, stringify } = G.JSON;
const EFFECTS = ['none', 'copy', 'link', 'move'], ALLOWED = ['none', 'copy', 'copyLink', 'copyMove', 'link', 'linkMove', 'move', 'all', 'uninitialized'];
const lib = I.lib('DataTransfer DataTransferItem DataTransferItemList', () => {
  // The data of one drag, shared by the objects of all its events: {l: [{kind, type, data}], allowed}. A file is its own data.
  // An event looks at it with a mode: 2 read and write (dragstart, new DataTransfer), 1 read (drop), 0 only the types.
  const of = new WeakMap(), KEY = Symbol(), illegal = k => { if (k !== KEY) throw new TypeError('Illegal constructor'); };
  const norm = t => { t = String(t).toLowerCase(); return t === 'text' ? 'text/plain' : t === 'url' ? 'text/uri-list' : t; };
  const ORDER = ['text/plain', 'text/uri-list', 'text/html'], rank = x => { const n = ORDER.indexOf(x.type); return x.kind === 'file' ? 9 : n < 0 ? 5 : n; };
  const shown = s => s.sorted ? s.store.l.slice().sort((a, b) => rank(a) - rank(b)) : s.store.l;
  class DataTransferItem {
    constructor(k, s, x) { illegal(k); of.set(this, [s, x]); }
    get kind() { const [s, x] = of.get(this); return s.store.l.includes(x) ? x.kind : ''; }
    get type() { const [s, x] = of.get(this); return s.store.l.includes(x) ? x.type : ''; }
    getAsString(f) { const [s, x] = of.get(this); if (typeof f === 'function' && s.mode && x.kind === 'string' && s.store.l.includes(x)) { const d = x.data; queueMicrotask(() => f(d)); } }
    getAsFile() { const [s, x] = of.get(this); return s.mode && x.kind === 'file' && s.store.l.includes(x) ? x.data : null; }
    webkitGetAsEntry() { return null; }
  }
  const sync = s => { // the numbered properties of the list
    const l = s.items; if (!l) return; const a = shown(s); for (let i = 0; i < Math.max(a.length, s.n); i++) if (i < a.length) defineProperty(l, i, { value: itemOf(s, a[i]), enumerable: true, configurable: true }); else delete l[i]; s.n = a.length;
  };
  const itemOf = (s, x) => { let t = s.made.get(x); if (!t) s.made.set(x, t = new DataTransferItem(KEY, s, x)); return t; };
  const changed = s => { s.types = null; sync(s); };
  class DataTransferItemList {
    constructor(k, s) { illegal(k); of.set(this, s); }
    get length() { return of.get(this).store.l.length; }
    add(data, type) {
      const s = of.get(this); if (!arguments.length) throw new TypeError("Failed to execute 'add' on 'DataTransferItemList': 1 argument required, but only 0 present.");
      if (data instanceof File) { if (s.mode !== 2) return null; s.store.l.push({ kind: 'file', type: data.type, data }); changed(s); return itemOf(s, s.store.l.at(-1)); }
      if (arguments.length < 2) throw new TypeError("Failed to execute 'add' on 'DataTransferItemList': parameter 1 is not of type 'File'."); if (s.mode !== 2) return null;
      type = norm(type); if (s.store.l.some(x => x.kind === 'string' && x.type === type)) throw new DOMException(`Failed to execute 'add' on 'DataTransferItemList': An item already exists for type '${type}'.`, 'NotSupportedError');
      s.store.l.push({ kind: 'string', type, data: String(data) }); changed(s); return itemOf(s, s.store.l.at(-1));
    }
    remove(i) { const s = of.get(this); if (s.mode !== 2) throw new DOMException("Failed to execute 'remove' on 'DataTransferItemList': The list is not writable.", 'InvalidStateError'); if (i < s.store.l.length) { s.store.l.splice(i >>> 0, 1); changed(s); } }
    clear() { const s = of.get(this); if (s.mode === 2) { s.store.l.length = 0; changed(s); } }
  }
  defineProperty(DataTransferItemList.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
  class DataTransfer {
    constructor(k, s) { of.set(this, k === KEY ? s : { store: { l: [], allowed: 'none' }, mode: 2, effect: 'none', plain: true, made: new WeakMap(), n: 0 }); }
    get dropEffect() { return of.get(this).effect; }
    set dropEffect(v) { const s = of.get(this); v = String(v); if (!s.plain && EFFECTS.includes(v)) s.effect = v; }
    get effectAllowed() { const s = of.get(this); return s.allowed ?? s.store.allowed; }
    set effectAllowed(v) { const s = of.get(this); v = String(v); if (!s.plain && s.mode === 2 && ALLOWED.includes(v)) s.store.allowed = v; }
    get types() { const s = of.get(this); return s.types ??= freeze([...shown(s).filter(x => x.kind === 'string').map(x => x.type), ...s.store.l.some(x => x.kind === 'file') ? ['Files'] : []]); }
    get items() { const s = of.get(this); if (!s.items) { s.items = new DataTransferItemList(KEY, s); sync(s); } return s.items; }
    get files() { const s = of.get(this), l = s.mode ? s.store.l.filter(x => x.kind === 'file').map(x => x.data) : []; if (!s.files || s.files.length !== l.length || l.some((f, i) => s.files[i] !== f)) s.files = I.makeFileList(l); return s.files; }
    getData(type) { const s = of.get(this); if (!s.mode) return ''; const t = norm(type), x = s.store.l.find(x => x.kind === 'string' && x.type === t); if (!x) return ''; return String(type).toLowerCase() === 'url' ? x.data.split(/\r?\n/).find(l => l && l[0] !== '#') ?? '' : x.data; }
    setData(type, data) { const s = of.get(this); if (s.mode !== 2) return; type = norm(type); const x = s.store.l.find(x => x.kind === 'string' && x.type === type); if (x) x.data = String(data); else s.store.l.push({ kind: 'string', type, data: String(data) }); changed(s); }
    clearData(type) { const s = of.get(this); if (s.mode !== 2) return; const t = type === undefined ? null : norm(type); s.store.l = s.store.l.filter(x => x.kind === 'file' || t !== null && x.type !== t); changed(s); }
    setDragImage(image) { if (!(image instanceof G.Element)) throw new TypeError("Failed to execute 'setDragImage' on 'DataTransfer': parameter 1 is not of type 'Element'."); } // the picture under the pointer: nothing here shows it
  }

  // ---- the drag ----
  const BITS = { none: 0, copy: 1, link: 2, copyLink: 3, move: 16, copyMove: 17, linkMove: 18, all: 19, uninitialized: 19 };
  const usual = m => m === 19 ? 'copy' : m & 16 ? 'move' : m & 1 ? 'copy' : m & 2 ? 'link' : 'none';
  // One event. `target`: the element under the pointer sees the usual effect, the dragged one does not. Gives [prevented, effect the page chose].
  const fire = (d, el, type, x, y, mode, target, o) => {
    const s = { store: d.store, mode, effect: 'none', made: new WeakMap(), n: 0, sorted: target }; if (target && !(o && o.raw) && d.store.allowed === 'uninitialized') s.allowed = 'all';
    if (o && o.effect) s.effect = o.effect; const t = new DataTransfer(KEY, s);
    const go = I.input.send(el, G.DragEvent, type, I.input.pos(x, y, Object.assign({ dataTransfer: t }, o && o.init))); s.mode = 0; return [!go, s.effect];
  };
  const alive = el => el && op.isConnected(I.idOf(el));
  const over = (d, x, y) => {
    const t = I.input.under(x, y), bits = BITS[d.store.allowed]; d.x = x; d.y = y; if (!(d.entered && t === d.over) && alive(d.src)) fire(d, d.src, 'drag', x, y, 0, false); d.entered = t !== d.over; // the move after a new target has no `drag`
    const ask = type => { const [no, e] = fire(d, t, type, x, y, 0, true, { effect: usual(bits), init: type === 'dragenter' ? { relatedTarget: d.over } : null }); const text = I.input.takesText(t) && d.store.l.some(x => x.type === 'text/plain'); d.native = !no && text; d.op = no ? BITS[e] & bits ? e : 'none' : text ? usual(bits) : 'none'; };
    if (t === d.over) { if (t) ask('dragover'); return; }
    const old = d.over; d.over = t; d.op = 'none'; if (t) ask('dragenter'); if (alive(old)) fire(d, old, 'dragleave', x, y, 0, true, { init: { relatedTarget: t } });
  };
  const end = (d, x, y) => { if (alive(d.src)) fire(d, d.src, 'dragend', x, y, 0, false, { effect: d.op, init: { cancelable: false } }); };
  const leave = (d, x, y) => { d.op = 'none'; if (alive(d.src)) fire(d, d.src, 'drag', x, y, 0, false); if (alive(d.over)) fire(d, d.over, 'dragleave', x, y, 0, true, { raw: true }); d.over = null; end(d, x, y); };
  const drop = (d, x, y, up) => {
    if (d.op === 'none' || !alive(d.over)) { up(); leave(d, x, y); return; }
    const t = d.over, [no] = fire(d, t, 'drop', x, y, 1, true, { effect: d.op, raw: true }); up();
    if (!no && d.native && alive(t)) { const s = d.store.l.find(x => x.type === 'text/plain'); if (s) I.input.putText(t, s.data); } end(d, x, y);
  };
  // ---- what a drag by a tool did: the place of the element among its siblings, its parent, its position, its value ----
  const { idOf, wrap } = I, { title, near } = I.input, text = e => e.textContent.replace(/\s+/g, ' ').trim().slice(0, 60), say = l => l.slice(0, 20).map(t => t || '(no text)').join(', ') + (l.length > 20 ? ', ...' : '');
  const holds = to => to && alive(to) ? [text(to), to.children.length, /^(input|textarea|select)$/.test(to.localName) ? to.value : null] : null;
  const state = (el, to) => {
    if (!alive(el)) return { gone: true, to: holds(to) }; const p = el.parentElement, kids = p ? [...p.children].slice(0, 500) : [], chain = [];
    for (let e = el; e && e !== G.document.body; e = near(e)) { const r = op.windowRect(idOf(e)), q = near(e), o = q && op.computed(idOf(e), 'position') !== 'fixed' ? op.windowRect(idOf(q)) : null; chain.push([idOf(e), e.getAttribute('style'), (r[0] ?? 0) - (o && o.length ? o[0] - q.scrollLeft : 0), (r[1] ?? 0) - (o && o.length ? o[1] - q.scrollTop : 0)]); }
    return { parent: p ? idOf(p) : -1, at: kids.indexOf(el), ids: kids.map(idOf), order: kids.map(text), text: text(el), chain, value: el.localName === 'input' ? el.value : el.getAttribute('aria-valuenow'), to: holds(to) };
  };
  // `ours`: the events of the drag changed the page. Without that only its place on the screen counts, the rest is what the page does by itself.
  const compare = (a, el, to, ours) => {
    const b = state(el, to), seen = [], facts = {}, p = wrap(a.parent), list = p && alive(p) ? [...p.children].slice(0, 500).map(text) : null;
    if (!ours) { if (b.gone) return { seen, facts }; } else if (b.gone) seen.push('the page took it out of ' + (p ? title(p) : 'its parent'));
    else if (b.parent !== a.parent) seen.push(`it is now in ${title(wrap(b.parent))}, place ${b.at + 1} of ${b.ids.length}`);
    else if (b.at !== a.at) seen.push(`it went from place ${a.at + 1} to place ${b.at + 1} of ${b.ids.length} in ${title(wrap(b.parent))}`);
    // the same texts in another order: a text that changed is no other order
    if (ours && list && list.length > 1 && String(list) !== String(a.order) && String(list.slice().sort()) === String(a.order.slice().sort())) { seen.push(`the order in ${title(p)} is now ${say(list)}`); facts.order = { before: a.order, after: list }; }
    if (ours && !b.gone && b.text !== a.text) seen.push(`it now holds "${b.text}"`);
    if (ours && a.to && b.to && a.to[2] !== b.to[2]) seen.push(`the value of ${title(to)} changed`);
    else if (ours && a.to && b.to && String(a.to) !== String(b.to) && to !== p) seen.push(`${title(to)} now holds ${b.to[0] ? `"${b.to[0]}"` : b.to[1] + ' elements'}`);
    if (!b.gone && b.value !== a.value) { seen.push(`its value is now ${b.value}`); facts.value = b.value; }
    if (!seen.length && !b.gone) for (let i = 0; i < b.chain.length && i < a.chain.length; i++) { // an ancestor counts when its own style moved it: a dragged window
      const [n, st, x, y] = b.chain[i], o = a.chain[i]; if (n !== o[0] || i && st === o[1] || Math.abs(x - o[2]) < 1 && Math.abs(y - o[3]) < 1) continue;
      facts.dx = Math.round(x - o[2]); facts.dy = Math.round(y - o[3]); const way = [facts.dx && `${Math.abs(facts.dx)} px ${facts.dx > 0 ? 'right' : 'left'}`, facts.dy && `${Math.abs(facts.dy)} px ${facts.dy > 0 ? 'down' : 'up'}`].filter(Boolean).join(' and '); seen.push(`${i ? title(wrap(n)) : 'it'} moved ${way}`); break;
    }
    return { seen, facts };
  };
  return {
    state, compare, DataTransfer, DataTransferItem, DataTransferItemList, over, drop, leave,
    // The mouse went far enough with the button down. Gives the drag, or null when the page does not want it.
    start: (src, x, y) => {
      const d = { store: { l: [], allowed: 'uninitialized' }, src, over: null, op: 'none', x: NaN, y: NaN, native: false }, put = (type, data) => { d.store.l.push({ kind: 'string', type, data }); };
      const link = src.closest('a[href]'), img = src.localName === 'img' ? src : null, own = src.getAttribute('draggable') === 'true';
      if (!own || link === src || img) { const u = link ? link.href : img ? img.src : ''; if (u) { put('text/uri-list', u); put('text/plain', u); put('text/html', src.outerHTML); } }
      return fire(d, src, 'dragstart', x, y, 2, false)[0] ? null : d;
    },
    // For a client that carries the drag on itself, in the form of the protocol
    pack: d => stringify({ items: d.store.l.filter(x => x.kind === 'string').map(x => ({ mimeType: x.type, data: x.data })), dragOperationsMask: BITS[d.store.allowed] }),
    unpack: (d, json) => { const v = parse(json), m = v.dragOperationsMask | 0; d ??= { store: { l: [], allowed: Object.keys(BITS).find(k => BITS[k] === m) || 'all' }, src: null, over: null, op: 'none', x: NaN, y: NaN, native: false }; d.store.l = (v.items || []).map(x => ({ kind: 'string', type: String(x.mimeType), data: String(x.data) })); return d; },
  };
});
I.dragLib = lib;
