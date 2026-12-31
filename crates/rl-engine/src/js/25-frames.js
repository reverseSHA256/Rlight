// Windows of child, parent and top frames. Body of function(rl, globalThis).
'use strict';
const { op, hooks, i: I } = rl, G = globalThis;
const { Proxy, Map, DOMException, Object, Reflect, String, Number, MessageEvent } = G;
const WINDOW = 0, PARENT = 1, TOP = 2, NUMBER = 3, INDEX = 4;
let far = new Map(); // frame number -> proxy for a window of another origin
const blocked = () => new DOMException(`Failed to read a named property from 'Window': Blocked a frame with origin "${G.origin}" from accessing a cross-origin frame.`, 'SecurityError');
const farWindow = uid => {
  if (far.has(uid)) return far.get(uid);
  const location = new Proxy({}, { get(t, k) { if (k === 'replace') return url => op.frameGo(uid, String(url)); throw blocked(); }, set(t, k, v) { if (k !== 'href') throw blocked(); op.frameGo(uid, String(v)); return true; } });
  const members = {
    postMessage(message, targetOrigin, transfer) {
      if (targetOrigin && typeof targetOrigin === 'object') { transfer = targetOrigin.transfer; targetOrigin = targetOrigin.targetOrigin; }
      let to = targetOrigin === undefined || targetOrigin === '/' ? G.origin : String(targetOrigin);
      if (to !== '*') { const u = op.urlParse(to, undefined); if (!u) throw new DOMException(`Failed to execute 'postMessage' on 'Window': Invalid target origin '${to}' in a call to 'postMessage'.`, 'SyntaxError'); to = u[10]; }
      const moved = transfer && new Map(), data = I.clone(message, transfer, moved), [bytes, ports] = I.packMessage(data, moved ? [...moved.values()] : []);
      op.framePost(uid, bytes, to, ports);
    },
    close() { }, focus() { }, blur() { }, closed: false, length: 0, opener: null,
  };
  const p = new Proxy(Object.create(null), {
    get(t, k) {
      if (typeof k === 'symbol' || k === 'then') return undefined;
      if (k === 'window' || k === 'self' || k === 'frames') return p;
      if (k === 'top') return win(TOP); if (k === 'location') return location;
      if (k === 'parent') { if (win(PARENT) === p) return win(TOP); return G; }
      if (k === 'closed') return op.frameWindow(NUMBER, uid) === null;
      if (Object.hasOwn(members, k)) return members[k];
      throw blocked();
    },
    set(t, k, v) { if (k !== 'location') throw blocked(); op.frameGo(uid, String(v)); return true; },
    has(t, k) { return k in members || k === 'location'; }, ownKeys() { return []; }, getPrototypeOf() { return null; }, setPrototypeOf(t, v) { return v === null; },
    getOwnPropertyDescriptor(t, k) { if (typeof k === 'symbol') return undefined; throw blocked(); }, defineProperty() { throw blocked(); }, deleteProperty() { throw blocked(); },
  });
  far.set(uid, p); return p;
};
const win = (kind, n = 0) => { const w = op.frameWindow(kind, n); return typeof w === 'number' ? farWindow(w) : w; };
const isChild = () => !!I.env?.frame;
I.windowGone = () => isChild() && op.frameWindow(NUMBER, I.env.frame) === null;
I.frameWindow = el => win(WINDOW, I.idOf(el));
I.frameDocument = el => { const w = op.frameWindow(WINDOW, I.idOf(el)); return w === null || typeof w === 'number' ? null : w.document; };
I.frameAt = n => win(INDEX, n);
I.callerWindow = uid => win(NUMBER, uid);
const getter = (k, get) => {
  const f = Object.getOwnPropertyDescriptor({ get [k]() { return get(); } }, k).get;
  const old = Object.getOwnPropertyDescriptor(G, k); Object.defineProperty(G, k, { get: f, set: old?.set, enumerable: true, configurable: true });
};
getter('parent', () => isChild() ? win(PARENT) ?? G : G);
I.topWindow = () => isChild() ? win(TOP) ?? G : G; // `top` itself is fixed in 20-platform.js
getter('frameElement', () => isChild() ? op.frameElement() : null);
hooks.wrapNode = id => I.wrap(id);
hooks.frameMessage = (bytes, origin, from, list) => {
  const e = new MessageEvent('message', { ...I.unpackMessage(bytes, list), origin, source: win(NUMBER, from) });
  I.dispatchTrusted ? I.dispatchTrusted(G, e) : G.dispatchEvent(e);
};
const initBefore = hooks.init; hooks.init = env => { far = new Map(); return initBefore?.(env); };
