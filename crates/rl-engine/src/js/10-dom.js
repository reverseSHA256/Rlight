'use strict';
// DOM core: events, nodes, documents, collections, observers.
//
// Shared with the other files through rl.i:
//   wrap(id) -> wrapper|null, idOf(node) -> id (throws for non nodes), isNode(x), typeOf(node)
//   tagClasses (Map local -> class), defineTag(names, cls), defineSvgTag(names, cls); fallbacks i.HTMLUnknownElement (or i.HTMLElement), i.SVGElement
//   expose(name, cls): puts a class on the global object
//   makeEvent(type, init, Class = Event) trusted event; fireEvent(target, typeOrEvent, init, Class) -> bool (not canceled)
//   reportException(error); insert(parentNode, node, beforeNode|null), remove(node): tree changes with all side effects
//   getAttr(node, name), setAttr(node, name, value), removeAttr(node, name): attribute changes with all side effects (names already lower case)
//   attrHooks [fn(id, name, oldValue|null, newValue|null, ns)], connectedHooks [fn(id, connected)] (subtree root), removeHooks [fn(parentId, id)] before removal
//   (after push()ing on any of these lists call i.hooksChanged())
//   i.ce (from the HTML file): {active, create(local, is), connected(node), disconnected(node), attribute(el, name, old, value, ns), scan()}
//   i.preActivate(ev), i.runDefault(ev): default actions of click; i.eventTarget(ev): target before retargeting; i.setTrusted(ev)
//   defineHandlers(proto, ['click', ..]): on* properties; collection(rootNode, () => [ids], Class?) live list; nodeList([nodes]) static list
//   trackScripts(id): scripts under id created by script will run when connected; setFocus(id|-1); page: per page state
const op = rl.op, hooks = rl.hooks, i = rl.i;
const HTML_NS = 'http://www.w3.org/1999/xhtml', SVG_NS = 'http://www.w3.org/2000/svg', XLINK_NS = 'http://www.w3.org/1999/xlink',
  XML_NS = 'http://www.w3.org/XML/1998/namespace', XMLNS_NS = 'http://www.w3.org/2000/xmlns/';
const { defineProperty, defineProperties, setPrototypeOf, getOwnPropertyDescriptor } = Object;
const FunctionCtor = Function, ArrayProto = Array.prototype;
i.HTML_NS = HTML_NS; i.SVG_NS = SVG_NS;

// Members of web classes are enumerable, unlike those of plain JS classes; zone.js copies them with for..in
const { getOwnPropertyNames } = Object;
const webMembers = cls => { const p = cls.prototype; if (p) for (const k of getOwnPropertyNames(p)) { if (k === 'constructor') continue; const d = getOwnPropertyDescriptor(p, k); if (!d.enumerable && d.configurable) { d.enumerable = true; defineProperty(p, k, d); } } };
/** For a class whose name on window is made by i.lib */
const pub = (name, cls) => {
  if (cls.prototype && !Object.hasOwn(cls.prototype, Symbol.toStringTag)) defineProperty(cls.prototype, Symbol.toStringTag, { value: name, configurable: true });
  if (cls.name !== name) defineProperty(cls, 'name', { value: name, configurable: true });
  webMembers(cls); return cls;
};
const expose = i.expose = (name, cls) => { pub(name, cls); defineProperty(globalThis, name, { value: cls, writable: true, configurable: true, enumerable: false }); return cls; };
// Classes made when a script first reads one of their names, or when get() is called: most pages use none of them.
// make() returns an object with the classes, and whatever else its callers need. runtime.rs puts the names on window.
const libs = new Map(); i.lazyNames = []; i.earlyClasses = [];
i.lib = (names, make) => {
  let made = null; names = names.split(' '); i.lazyNames.push(...names);
  const get = () => {
    if (made !== null) return made; made = make();
    for (let n = 0; n < names.length; n++) { const C = made[names[n]]; if (!Object.hasOwn(C.prototype, Symbol.toStringTag)) defineProperty(C.prototype, Symbol.toStringTag, { value: names[n], configurable: true }); if (i.platformClass) i.platformClass(C); else i.earlyClasses.push(C); }
    return made;
  };
  for (const n of names) libs.set(n, get); return get;
};
rl.hooks.lazyClass = name => libs.get(name)()[name];
const illegal = () => new TypeError('Illegal constructor');
const constants = (cls, o) => { for (const k in o) { const d = { value: o[k], enumerable: true }; defineProperty(cls, k, d); defineProperty(cls.prototype, k, d); } };

// ---------------------------------------------------------------- DOMException
const DOM_CODES = { IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8, NotSupportedError: 9, InUseAttributeError: 10, InvalidStateError: 11, SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15, TypeMismatchError: 17, SecurityError: 18, NetworkError: 19, AbortError: 20, URLMismatchError: 21, QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25 };
class DOMException {
  #m; #n;
  constructor(message = '', name = 'Error') {
    this.#m = String(message);
    this.#n = String(name !== null && typeof name === 'object' ? name.name ?? 'Error' : name);
    if (name !== null && typeof name === 'object' && 'cause' in name) defineProperty(this, 'cause', { value: name.cause, configurable: true, writable: true });
    Error.captureStackTrace?.(this, new.target);
  }
  get message() { return this.#m; }
  get name() { return this.#n; }
  get code() { return DOM_CODES[this.#n] || 0; }
}
setPrototypeOf(DOMException.prototype, Error.prototype);
constants(DOMException, { INDEX_SIZE_ERR: 1, DOMSTRING_SIZE_ERR: 2, HIERARCHY_REQUEST_ERR: 3, WRONG_DOCUMENT_ERR: 4, INVALID_CHARACTER_ERR: 5, NO_DATA_ALLOWED_ERR: 6, NO_MODIFICATION_ALLOWED_ERR: 7, NOT_FOUND_ERR: 8, NOT_SUPPORTED_ERR: 9, INUSE_ATTRIBUTE_ERR: 10, INVALID_STATE_ERR: 11, SYNTAX_ERR: 12, INVALID_MODIFICATION_ERR: 13, NAMESPACE_ERR: 14, INVALID_ACCESS_ERR: 15, VALIDATION_ERR: 16, TYPE_MISMATCH_ERR: 17, SECURITY_ERR: 18, NETWORK_ERR: 19, ABORT_ERR: 20, URL_MISMATCH_ERR: 21, QUOTA_EXCEEDED_ERR: 22, TIMEOUT_ERR: 23, INVALID_NODE_TYPE_ERR: 24, DATA_CLONE_ERR: 25 });
expose('DOMException', DOMException); i.DOMException = DOMException;
const domError = i.domError = (name, msg) => new DOMException(msg, name);

// ---------------------------------------------------------------- per page state (filled by hooks.init)
const page = i.page = { url: 'about:blank', referrer: '', readyState: 'loading', currentScript: -1, active: -1, event: undefined, setTimeout: null, width: 1280, height: 720, contentType: 'text/html', charset: 'UTF-8' };
let document = null;
let version = 1;          // bumped on every tree or attribute change made here
let slow = false;         // a MutationObserver or a tree hook exists
let anyShadow = false;
// Set in isolated worlds (40-worlds.js): far(name, ...args) runs in the main world, which owns tree changes, events and focus.
let far = null;
// Set in the main world once isolated worlds exist: they hear about events and, when they observe, about mutations.
let showEvent = null, moForward = null;
i.setShowEvent = f => { showEvent = f; }; i.setMoForward = f => { moForward = f; };
i.bump = () => { version++; };
const later = i.later = (fn, ms = 0) => (i.setTimeout || page.setTimeout || (f => op.microtask(f)))(fn, ms);

const reportException = i.reportException = err => {
  let text, stack = null; const foreign = op.mutedError(err); // before the stack is read
  try { text = err instanceof Error || err instanceof DOMException ? `${err.name}: ${err.message}` : String(err); stack = err && typeof err.stack === 'string' ? err.stack : null; } catch { text = 'Error'; }
  if (page.reporting) { op.reportError(text, stack ?? ''); return; }
  page.reporting = true;
  let ok = true;
  try {
    const m = stack && /(?:\(|at )([^\s()]+):(\d+):(\d+)\)?/.exec(stack);
    ok = fireEvent(globalThis, 'error', foreign ? { message: 'Script error.', filename: '', lineno: 0, colno: 0, error: null, cancelable: true } : { message: 'Uncaught ' + text, filename: m ? m[1] : page.url, lineno: m ? +m[2] : 0, colno: m ? +m[3] : 0, error: err, cancelable: true }, ErrorEvent);
  } finally { page.reporting = false; }
  if (ok) op.reportError('Uncaught ' + text, stack ?? '');
};

// ---------------------------------------------------------------- Event
let evInit, evData, evTrust, dispatch, isEvent;
const noInit = Object.freeze({ __proto__: null });
class Event {
  #type; #bubbles = false; #cancelable = false; #composed = false; #target = null; #cur = null; #phase = 0;
  #stop = false; #stopNow = false; #canceled = false; #passive = false; #busy = false; #trusted = false; #time; #path = null; #d = null; #orig = null;
  constructor(type, init) {
    if (arguments.length === 0) throw new TypeError("Failed to construct 'Event': 1 argument required, but only 0 present.");
    this.#type = String(type);
    this.#time = op.now();
    if (init !== undefined && init !== null) { this.#bubbles = !!init.bubbles; this.#cancelable = !!init.cancelable; this.#composed = !!init.composed; }
  }
  get type() { return this.#type; }
  get target() { return this.#target; }
  get srcElement() { return this.#target; }
  get currentTarget() { return this.#cur; }
  get eventPhase() { return this.#phase; }
  get bubbles() { return this.#bubbles; }
  get cancelable() { return this.#cancelable; }
  get composed() { return this.#composed; }
  get defaultPrevented() { return this.#canceled; }
  get isTrusted() { return this.#trusted; }
  get timeStamp() { return this.#time; }
  get returnValue() { return !this.#canceled; }
  set returnValue(v) { if (!v) this.preventDefault(); }
  get cancelBubble() { return this.#stop; }
  set cancelBubble(v) { if (v) this.#stop = true; }
  stopPropagation() { this.#stop = true; }
  stopImmediatePropagation() { this.#stop = this.#stopNow = true; }
  preventDefault() { if (this.#cancelable && !this.#passive) this.#canceled = true; }
  composedPath() {
    const p = this.#path; if (!p) return [];
    const out = [], root = this.#cur instanceof Node ? rootOf(idOf(this.#cur)) : 0;
    for (let k = 0; k < p.length; k += 2) {
      const n = p[k];
      // Nodes inside closed shadow trees are hidden from listeners outside them
      if (anyShadow && isNode(n)) { let r = rootOf(idOf(n)), w = W[r]; if (r !== root && w instanceof ShadowRoot && w.mode === 'closed' && !op.contains(r, this.#cur instanceof Node ? idOf(this.#cur) : 0)) continue; }
      out.push(n);
    }
    return out;
  }
  initEvent(type, bubbles = false, cancelable = false) {
    if (arguments.length === 0) throw new TypeError("Failed to execute 'initEvent' on 'Event': 1 argument required, but only 0 present.");
    if (rawEvents !== null) rawEvents.delete(this);
    if (this.#busy) return;
    this.#type = String(type); this.#bubbles = !!bubbles; this.#cancelable = !!cancelable; this.#stop = this.#stopNow = this.#canceled = false; this.#target = null;
  }
  static {
    evInit = (e, d) => { e.#d = d; };
    evData = e => e.#d;
    evTrust = i.setTrusted = e => { e.#trusted = true; }; isEvent = e => typeof e === 'object' && e !== null && #trusted in e;
    i.eventTarget = e => e.#orig;
    const invoke = (e, t, phase, wantCapture) => {
      const map = listenersOf(t);
      let arr = map === null ? undefined : map.get(e.#type);
      if (!wantCapture && hasInline(t)) { if (bindInline(t, e.#type)) arr = listenersOf(t).get(e.#type); }
      if (arr === undefined) return;
      e.#cur = t; e.#phase = phase;
      for (let k = 0, n = arr.length; k < n; k++) {
        const l = arr[k];
        if (l.removed || l.capture !== wantCapture) continue;
        if (l.once) dropListener(t, e.#type, l);
        const prev = page.event; page.event = e; e.#passive = l.passive;
        try {
          const cb = l.cb;
          if (l.handler) runHandler(l, t, e);
          else if (typeof cb === 'function') cb.call(t, e);
          else { const h = cb.handleEvent; if (typeof h !== 'function') throw new TypeError("EventListener's handleEvent is not a function"); h.call(cb, e); }
        } catch (err) { reportException(err); }
        e.#passive = false; page.event = prev;
        if (e.#stopNow) return;
      }
    };
    // An event is dispatched in the main world; the listeners of isolated worlds get their own event object, step by step.
    const toOthers = (e, others, k, phase, capture) => { const r = others.step(k, phase, capture, e.#canceled); if (r & 1) e.#stop = true; if (r & 2) e.#stopNow = true; if (r & 4) e.#canceled = true; };
    i.eventStep = (e, path, k, phase, capture, canceled) => { e.#busy = true; if (canceled) e.#canceled = true; e.#path = path; e.#target = path[k + 1]; invoke(e, path[k], phase, capture); return (e.#stop ? 1 : 0) | (e.#stopNow ? 2 : 0) | (e.#canceled ? 4 : 0); };
    i.eventEnd = (e, path) => { e.#target = path[path.length - 1]; e.#cur = null; e.#phase = 0; e.#path = null; e.#stop = e.#stopNow = false; };
    i.eventTime = (e, t) => { if (t !== undefined) e.#time = t; return e.#time; };
    dispatch = (target, e) => {
      if (e.#busy) throw domError('InvalidStateError', "Failed to execute 'dispatchEvent' on 'EventTarget': The event is already being dispatched.");
      e.#busy = true; e.#canceled = false;
      if (far !== null && (isNode(target) || target === globalThis && !(e instanceof ErrorEvent || e instanceof globalThis.PromiseRejectionEvent))) {
        e.#orig = target; try { if (i.sendEvent(target, e)) e.#canceled = true; } finally { e.#busy = false; }
        return !e.#canceled;
      }
      const path = []; // node, its target, ...
      let tgt = target;
      if (isNode(target) && typeOf(target) !== 2) {
        let id = idOf(target); const start = id;
        for (;;) {
          const w = wrap(id); path.push(w, tgt);
          let p = op.parent(id);
          if (anyShadow) {
            if (p >= 0) { if (op.shadow(p) >= 0) { const s = slotFor(id, p); if (s >= 0) p = s; } }
            else if (w instanceof ShadowRoot) {
              if (!e.#composed && rootOf(start) === id) break;
              p = op.shadowHost(id);
              if (isNode(tgt) && op.contains(id, idOf(tgt))) tgt = wrap(p);
            }
          }
          if (p < 0) { if (id === 0 && e.#type !== 'load') path.push(globalThis, tgt); break; }
          id = p;
        }
      } else {
        path.push(target, target);
        const par = i.eventParent?.(target); // IndexedDB style chains
        if (par) for (const p of par) path.push(p, target);
      }
      e.#path = path; e.#target = target;
      e.#orig = target; const others = showEvent === null ? null : showEvent(e, path); const click = e.#type === 'click' && e instanceof MouseEvent && isNode(target) && i.runDefault !== undefined;
      if (click) i.preActivate(e);
      const n = path.length;
      for (let k = n - 2; k >= 0 && !e.#stop; k -= 2) {
        e.#target = path[k + 1];
        if (listenersOf(path[k]) !== null) invoke(e, path[k], path[k] === path[k + 1] ? 2 : 1, true);
        if (others !== null && !e.#stopNow) toOthers(e, others, k, path[k] === path[k + 1] ? 2 : 1, true);
      }
      for (let k = 0; k < n && !e.#stop; k += 2) {
        e.#target = path[k + 1];
        const at = path[k] === path[k + 1];
        if (at || e.#bubbles) { invoke(e, path[k], at ? 2 : 3, false); if (others !== null && !e.#stopNow) toOthers(e, others, k, at ? 2 : 3, false); }
      }
      e.#target = path[n - 1]; e.#cur = null; e.#phase = 0; e.#path = null; e.#busy = false; e.#stop = e.#stopNow = false;
      if (others !== null) others.end();
      if (click) i.runDefault(e);
      return !e.#canceled;
    };
  }
}
constants(Event, { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 });
expose('Event', Event);
i.Event = Event;

// fields: name -> default value
const defEvent = i.defEvent = (name, Base, fields, extra) => {
  const keys = Object.keys(fields);
  const cls = { [name]: class extends Base {
    constructor(type, init) {
      if (arguments.length === 0) throw new TypeError(`Failed to construct '${name}': 1 argument required, but only 0 present.`);
      super(type, init);
      let d = evData(this); if (d === null) evInit(this, d = { __proto__: null });
      const src = init ?? noInit;
      for (let k = 0; k < keys.length; k++) {
        const key = keys[k], def = fields[key], v = src[key];
        d[key] = v === undefined ? def : typeof def === 'number' ? +v || 0 : typeof def === 'boolean' ? !!v : typeof def === 'string' ? String(v) : v;
      }
    }
  } }[name];
  for (const key of keys) defineProperty(cls.prototype, key, { get() { const d = evData(this); return d === null ? fields[key] : d[key]; }, enumerable: true, configurable: true });
  if (extra) defineProperties(cls.prototype, Object.getOwnPropertyDescriptors(extra));
  return expose(name, cls);
};
const CustomEvent = defEvent('CustomEvent', Event, { detail: null }, { initCustomEvent(t, b, c, detail = null) { this.initEvent(t, b, c); evData(this).detail = detail; } });
const UIEvent = defEvent('UIEvent', Event, { view: null, detail: 0, sourceCapabilities: null }, {
  get which() { const d = evData(this); return d.which || d.keyCode || (d.button !== undefined && this instanceof MouseEvent ? d.button + 1 : 0); },
  initUIEvent(t, b, c, view = null, detail = 0) { this.initEvent(t, b, c); Object.assign(evData(this), { view, detail }); },
});
const modifiers = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
const modState = { getModifierState(k) { const d = evData(this); return !!({ Control: d.ctrlKey, Shift: d.shiftKey, Alt: d.altKey, Meta: d.metaKey })[k]; } };
const MouseEvent = defEvent('MouseEvent', UIEvent, { screenX: 0, screenY: 0, clientX: 0, clientY: 0, ...modifiers, button: 0, buttons: 0, relatedTarget: null, movementX: 0, movementY: 0 }, {
  ...modState,
  get x() { return this.clientX; }, get y() { return this.clientY; },
  get pageX() { return this.clientX + (+globalThis.scrollX || 0); }, get pageY() { return this.clientY + (+globalThis.scrollY || 0); },
  get offsetX() { const t = this.target; return isNode(t) && typeOf(t) === 1 ? this.clientX - op.windowRect(idOf(t))[0] - own_px(t, 'border-left-width') : this.pageX; },
  get offsetY() { const t = this.target; return isNode(t) && typeOf(t) === 1 ? this.clientY - op.windowRect(idOf(t))[1] - own_px(t, 'border-top-width') : this.pageY; },
  get layerX() { return this.pageX; }, get layerY() { return this.pageY; },
  get fromElement() { return this.relatedTarget; }, get toElement() { return this.target; },
  initMouseEvent(t, b, c, view = null, detail = 0, screenX = 0, screenY = 0, clientX = 0, clientY = 0, ctrlKey = false, altKey = false, shiftKey = false, metaKey = false, button = 0, relatedTarget = null) {
    this.initEvent(t, b, c); Object.assign(evData(this), { view, detail, screenX, screenY, clientX, clientY, ctrlKey, altKey, shiftKey, metaKey, button, relatedTarget });
  },
});
defEvent('PointerEvent', MouseEvent, { pointerId: 0, width: 1, height: 1, pressure: 0, tangentialPressure: 0, tiltX: 0, tiltY: 0, twist: 0, altitudeAngle: Math.PI / 2, azimuthAngle: 0, pointerType: '', isPrimary: false }, { getCoalescedEvents() { return []; }, getPredictedEvents() { return []; } });
const WheelEvent = defEvent('WheelEvent', MouseEvent, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 }, { get wheelDelta() { return -this.deltaY; }, get wheelDeltaY() { return -this.deltaY; }, get wheelDeltaX() { return -this.deltaX; } });
constants(WheelEvent, { DOM_DELTA_PIXEL: 0, DOM_DELTA_LINE: 1, DOM_DELTA_PAGE: 2 });
defEvent('DragEvent', MouseEvent, { dataTransfer: null });
const KeyboardEvent = defEvent('KeyboardEvent', UIEvent, { key: '', code: '', location: 0, ...modifiers, repeat: false, isComposing: false, charCode: 0, keyCode: 0 }, {
  ...modState, initKeyboardEvent(t, b, c, view = null, key = '', location = 0) { this.initEvent(t, b, c); Object.assign(evData(this), { view, key, location }); },
});
constants(KeyboardEvent, { DOM_KEY_LOCATION_STANDARD: 0, DOM_KEY_LOCATION_LEFT: 1, DOM_KEY_LOCATION_RIGHT: 2, DOM_KEY_LOCATION_NUMPAD: 3 });
defEvent('InputEvent', UIEvent, { data: null, isComposing: false, inputType: '', dataTransfer: null }, { getTargetRanges() { return []; } });
defEvent('CompositionEvent', UIEvent, { data: '' });
defEvent('FocusEvent', UIEvent, { relatedTarget: null });
const TouchEvent = defEvent('TouchEvent', UIEvent, { touches: [], targetTouches: [], changedTouches: [], ...modifiers });
expose('Touch', class Touch { constructor(o) { for (const k of ['identifier', 'target', 'clientX', 'clientY', 'screenX', 'screenY', 'pageX', 'pageY', 'radiusX', 'radiusY', 'rotationAngle', 'force']) this[k] = o[k] ?? 0; } });
const ErrorEvent = defEvent('ErrorEvent', Event, { message: '', filename: '', lineno: 0, colno: 0, error: undefined });
defEvent('PromiseRejectionEvent', Event, { promise: undefined, reason: undefined });
defEvent('ProgressEvent', Event, { lengthComputable: false, loaded: 0, total: 0 });
defEvent('TextEvent', globalThis.UIEvent, { data: '' }, { initTextEvent(t, b, c, view = null, data = 'undefined') { this.initUIEvent(t, b, c, view); evData(this).data = String(data); } });
defEvent('MessageEvent', Event, { data: null, origin: '', lastEventId: '', source: null, ports: [] }, { initMessageEvent(t, b, c, data = null, origin = '', lastEventId = '', source = null, ports = []) { this.initEvent(t, b, c); Object.assign(evData(this), { data, origin, lastEventId, source, ports }); } });
defEvent('PopStateEvent', Event, { state: null, hasUAVisualTransition: false });
defEvent('HashChangeEvent', Event, { oldURL: '', newURL: '' });
defEvent('SubmitEvent', Event, { submitter: null });
defEvent('FormDataEvent', Event, { formData: null });
defEvent('ToggleEvent', Event, { oldState: '', newState: '', source: null });
defEvent('AnimationEvent', Event, { animationName: '', elapsedTime: 0, pseudoElement: '' });
defEvent('TransitionEvent', Event, { propertyName: '', elapsedTime: 0, pseudoElement: '' });
defEvent('StorageEvent', Event, { key: null, oldValue: null, newValue: null, url: '', storageArea: null });
defEvent('PageTransitionEvent', Event, { persisted: false });
defEvent('CloseEvent', Event, { wasClean: false, code: 0, reason: '' });
defEvent('ClipboardEvent', Event, { clipboardData: null });
defEvent('MediaQueryListEvent', Event, { media: '', matches: false });
defEvent('SecurityPolicyViolationEvent', Event, { documentURI: '', referrer: '', blockedURI: '', violatedDirective: '', effectiveDirective: '', originalPolicy: '', disposition: 'enforce', sourceFile: '', statusCode: 0, lineNumber: 0, columnNumber: 0, sample: '' });
class BeforeUnloadEvent extends Event { #r = ''; get returnValue() { return this.#r; } set returnValue(v) { this.#r = String(v); if (this.#r) this.preventDefault(); } }
expose('BeforeUnloadEvent', BeforeUnloadEvent);

const makeEvent = i.makeEvent = (type, init, Class = Event) => { const e = new Class(type, init); evTrust(e); return e; };
const fireEvent = i.fireEvent = (target, ev, init, Class) => dispatch(target, typeof ev === 'string' ? makeEvent(ev, init, Class) : ev);

// ---------------------------------------------------------------- EventTarget
let listenersOf, setListeners;
const foreign = new WeakMap(); // objects that did not go through the EventTarget constructor (window)
const dropListener = (t, type, l) => {
  l.removed = true; const m = listenersOf(t), a = m && m.get(type); if (!a) return;
  const b = a.filter(x => x !== l); if (b.length) m.set(type, b); else m.delete(type);
};
const self = t => t === undefined || t === null ? globalThis : t;
let rawEvents = null; // made by createEvent, not yet initialised
class EventTarget {
  #l = null;
  addEventListener(type, cb, opt) {
    const t = self(this);
    if (arguments.length < 2) throw new TypeError(`Failed to execute 'addEventListener' on 'EventTarget': 2 arguments required, but only ${arguments.length} present.`);
    if (cb !== null && cb !== undefined && typeof cb !== 'function' && typeof cb !== 'object') throw new TypeError("Failed to execute 'addEventListener' on 'EventTarget': parameter 2 is not of type 'Object'.");
    type = String(type);
    let capture = false, once = false, passive, signal;
    if (typeof opt === 'object' && opt !== null) { capture = !!opt.capture; once = !!opt.once; passive = opt.passive; signal = opt.signal; } else capture = !!opt;
    if (signal !== undefined) { if (!(signal instanceof AbortSignal)) throw new TypeError("Failed to execute 'addEventListener' on 'EventTarget': member signal is not of type AbortSignal."); if (signal.aborted) return; }
    if (cb === null || cb === undefined) return;
    let m = listenersOf(t); if (m === null) setListeners(t, m = new Map());
    let a = m.get(type); if (a === undefined) m.set(type, a = []);
    for (let k = 0; k < a.length; k++) if (a[k].cb === cb && a[k].capture === capture) return;
    if (passive === undefined) passive = (type === 'touchstart' || type === 'touchmove' || type === 'wheel' || type === 'mousewheel') && (t === globalThis || t === document || document !== null && (t === document.documentElement || t === document.body));
    const l = { cb, capture, once, passive: !!passive, removed: false, handler: false };
    a.push(l);
    if (signal !== undefined) onAbort(signal, () => dropListener(t, type, l));
  }
  removeEventListener(type, cb, opt) {
    const t = self(this), m = listenersOf(t); if (m === null) return;
    type = String(type); const a = m.get(type); if (a === undefined) return;
    const capture = typeof opt === 'object' && opt !== null ? !!opt.capture : !!opt;
    for (let k = 0; k < a.length; k++) if (a[k].cb === cb && a[k].capture === capture && !a[k].handler) { dropListener(t, type, a[k]); return; }
  }
  dispatchEvent(ev) {
    if (!isEvent(ev)) throw new TypeError("Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'.");
    if (rawEvents !== null && rawEvents.has(ev)) throw domError('InvalidStateError', "Failed to execute 'dispatchEvent' on 'EventTarget': The event provided is uninitialized.");
    return dispatch(self(this), ev);
  }
  static {
    listenersOf = t => #l in t ? t.#l : foreign.get(t) ?? null;
    i.listensTo = (t, type) => !!listenersOf(t)?.has(type);
    setListeners = (t, m) => { if (#l in t) t.#l = m; else foreign.set(t, m); };
  }
}
expose('EventTarget', EventTarget); i.EventTarget = EventTarget;
i.listenersFor = (t, type) => (listenersOf(t)?.get(type) || []).filter(l => l.cb !== null || l.src !== undefined).map(l => l.cb); // for front ends
i.dispatchTrusted = (t, e) => { evTrust(e); return dispatch(t, e); };

// on* handlers. A handler is a listener entry with handler: true; cb is the function, or null while a content attribute waits to be compiled.
const WINDOW_FROM_BODY = new Set(['load', 'error', 'blur', 'focus', 'resize', 'scroll', 'afterprint', 'beforeprint', 'beforeunload', 'hashchange', 'languagechange', 'message', 'messageerror', 'offline', 'online', 'pagehide', 'pageshow', 'popstate', 'rejectionhandled', 'storage', 'unhandledrejection', 'unload']);
const isBody = t => { if (!isNode(t) || typeOf(t) !== 1) return false; const l = op.local(idOf(t)); return l === 'body' || l === 'frameset'; };
const handlerEntry = (t, type) => { const m = listenersOf(t), a = m === null ? undefined : m.get(type); return a === undefined ? undefined : a.find(l => l.handler); };
const setHandler = (t, type, fn, src) => {
  let l = handlerEntry(t, type);
  if (fn === null && src === undefined) { if (l) dropListener(t, type, l); return; }
  if (l) { l.cb = fn; l.src = src; return; }
  let m = listenersOf(t); if (m === null) setListeners(t, m = new Map());
  let a = m.get(type); if (a === undefined) m.set(type, a = []);
  a.push({ cb: fn, src, capture: false, once: false, passive: false, removed: false, handler: true });
};
const compileHandler = (t, type, l) => {
  const el = l.owner || t, src = l.src; l.src = undefined;
  if (!op.cspAllows(0, isNode(el) ? idOf(el) : -1, `on${type} ${src}`)) return l.cb = null;
  try {
    const args = type === 'error' && t === globalThis ? 'event,source,lineno,colno,error' : 'event';
    l.cb = FunctionCtor('$el', `with($el.ownerDocument||{}){with($el.form||{}){with($el){return function on${type.replace(/\W/g, '')}(${args}){${src}\n}}}}`)(el);
  } catch (err) { l.cb = null; reportException(err); }
  return l.cb;
};
const runHandler = (l, t, e) => {
  const fn = l.cb ?? (l.src !== undefined ? compileHandler(t, e.type, l) : null);
  if (typeof fn !== 'function') return;
  if (e.type === 'error' && t === globalThis && e instanceof ErrorEvent) { if (fn.call(t, e.message, e.filename, e.lineno, e.colno, e.error) === true) e.preventDefault(); return; }
  const r = fn.call(t, e);
  if (e instanceof BeforeUnloadEvent) { if (r !== undefined && r !== null) { e.preventDefault(); if (e.returnValue === '') e.returnValue = r; } } else if (r === false) e.preventDefault();
};
const hasInline = t => far !== null ? false : isNode(t) ? typeOf(t) === 1 : t === globalThis;
// Picks up an on* content attribute the parser or setAttribute wrote. Returns true when a handler was added.
const bindInline = (t, type) => {
  let el = t;
  if (t === globalThis) { if (!WINDOW_FROM_BODY.has(type) || !document) return false; el = document.body; if (!el) return false; } else if (WINDOW_FROM_BODY.has(type) && isBody(t)) return false;
  const src = op.getAttr(idOf(el), 'on' + type); if (src === null) return false;
  const l = handlerEntry(t, type);
  if (l) return false;
  let done = inlineDone.get(el); if (!done) inlineDone.set(el, done = new Map());
  if (done.get(type) === src) return false; // el.onclick = null removed it
  done.set(type, src);
  setHandler(t, type, null, src); const n = handlerEntry(t, type); n.owner = el;
  // Scripts of a page with a frameset stand before it, so their listeners are older.
  if (t !== globalThis || op.local(idOf(el)) !== 'frameset') { const a = listenersOf(t).get(type); a.unshift(a.pop()); }
  return true;
};
const inlineDone = new WeakMap();
const inlineChanged = (el, name) => {
  const type = name.slice(2), t = WINDOW_FROM_BODY.has(type) && isBody(el) ? globalThis : el;
  inlineDone.get(el)?.delete(type);
  const l = handlerEntry(t, type), src = op.getAttr(idOf(el), name);
  if (src === null) { if (l) dropListener(t, type, l); return; }
  op.cspAllows(4, idOf(el), name);
  if (l) { l.cb = null; l.src = src; l.owner = el; }
};
// Elements, documents and windows share the functions of a name: three sets of a hundred pairs cost every page 70 KB.
const defineHandlers = i.defineHandlers = (proto, types, shared) => {
  for (const type of types) defineProperty(proto, 'on' + type, shared?.[type] ?? handlerPair(type, shared));
};
const handlerPair = (type, shared) => {
  const pair = {
    get() {
      let t = self(this); if (WINDOW_FROM_BODY.has(type) && isBody(t)) t = globalThis;
      let l = handlerEntry(t, type); if (!l && hasInline(t) && bindInline(t, type)) l = handlerEntry(t, type);
      return l ? l.cb ?? (l.src !== undefined ? compileHandler(t, type, l) : null) : null;
    },
    set(v) {
      let t = self(this); if (WINDOW_FROM_BODY.has(type) && isBody(t)) t = globalThis;
      const ok = typeof v === 'function' || typeof v === 'object' && v !== null;
      if (hasInline(t)) { const el = t === globalThis ? document && document.body : t; if (el) { const src = op.getAttr(idOf(el), 'on' + type); if (src !== null) { let d = inlineDone.get(el); if (!d) inlineDone.set(el, d = new Map()); d.set(type, src); } } }
      setHandler(t, type, ok ? v : null);
    },
    enumerable: true, configurable: true,
  };
  if (shared) shared[type] = pair; return pair;
};
const GLOBAL_HANDLERS = 'abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforematch beforetoggle blur cancel canplay canplaythrough change click close contextlost contextmenu contextrestored cuechange dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup mousewheel pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerrawupdate pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting webkitanimationend webkitanimationiteration webkitanimationstart webkittransitionend wheel copy cut paste'.split(' ');
const WINDOW_HANDLERS = i.windowHandlers = 'afterprint beforeprint beforeunload hashchange languagechange message messageerror offline online pagehide pageshow popstate rejectionhandled storage unhandledrejection unload'.split(' ');

// ---------------------------------------------------------------- AbortController
let signalAbort, onAbort, newSignal, makingSignal = false;
class AbortSignal extends EventTarget {
  #aborted = false; #reason = undefined; #subs = [];
  constructor() { if (!makingSignal) throw illegal(); super(); }
  get aborted() { return this.#aborted; }
  get reason() { return this.#reason; }
  throwIfAborted() { if (this.#aborted) throw this.#reason; }
  static abort(reason) { const s = newSignal(); s.#aborted = true; s.#reason = reason === undefined ? domError('AbortError', 'signal is aborted without reason') : reason; return s; }
  static timeout(ms) { const s = newSignal(); later(() => signalAbort(s, domError('TimeoutError', 'signal timed out')), ms); return s; }
  static any(list) {
    const s = newSignal(); list = [...list];
    for (const x of list) if (x.aborted) { s.#aborted = true; s.#reason = x.reason; return s; }
    for (const x of list) onAbort(x, () => signalAbort(s, x.reason));
    return s;
  }
  static {
    newSignal = () => { makingSignal = true; try { return new AbortSignal(); } finally { makingSignal = false; } };
    onAbort = i.onAbort = (s, fn) => { s.#subs.push(fn); };
    signalAbort = (s, reason) => {
      if (s.#aborted) return;
      s.#aborted = true; s.#reason = reason === undefined ? domError('AbortError', 'signal is aborted without reason') : reason;
      const subs = s.#subs; s.#subs = [];
      for (const f of subs) { try { f(); } catch (e) { reportException(e); } }
      fireEvent(s, 'abort');
    };
  }
}
defineHandlers(AbortSignal.prototype, ['abort']);
expose('AbortSignal', AbortSignal);
expose('AbortController', class AbortController { #s = newSignal(); get signal() { return this.#s; } abort(reason) { signalAbort(this.#s, reason); } });

// ---------------------------------------------------------------- wrappers
const W = i.wrappers = []; // id -> wrapper
let nextId = -1, nextType = 0, nextInfo = null;
let idOf, isNode, typeOf, tagOf, rewrap;
const KIND = { script: 1, style: 2, link: 3, iframe: 4, frame: 4, frameset: 5 };
const tagClasses = i.tagClasses = new Map(), svgClasses = i.svgClasses = new Map();
const htmlInfo = new Map(), otherInfo = new Map();
// info = {local, ns, tag (tagName), html, kind, cls}
const infoFor = local => {
  let x = htmlInfo.get(local);
  if (x === undefined) htmlInfo.set(local, x = { dash: local.includes('-'), local, ns: HTML_NS, tag: local.toUpperCase(), html: true, kind: KIND[local] || 0, cls: tagClasses.get(local) || i.defaultClass?.[HTML_NS]?.(local) || (local.includes('-') ? i.HTMLElement : i.HTMLUnknownElement) || i.HTMLElement || Element });
  return x;
};
const infoForNS = (ns, name, local) => {
  const key = ns + ' ' + name;
  let x = otherInfo.get(key);
  if (x === undefined) otherInfo.set(key, x = { local, ns: ns || null, tag: ns === HTML_NS ? name.toUpperCase() : name, html: ns === HTML_NS, kind: ns === HTML_NS ? KIND[local] || 0 : ns === SVG_NS && local === 'style' ? 2 : 0, cls: ns === HTML_NS ? infoFor(local).cls : ns === SVG_NS ? svgClasses.get(local) || i.defaultClass?.[SVG_NS]?.(local) || Element : ns ? i.defaultClass?.[ns]?.(local) || Element : Element });
  return x;
};
const addTags = (map, names, cls) => { for (const n of typeof names === 'string' ? names.split(/[\s,]+/) : names) map.set(n, cls); htmlInfo.clear(); otherInfo.clear(); };
i.defineTag = (names, cls, ns) => addTags(ns === SVG_NS ? svgClasses : tagClasses, names, cls);
i.defineSvgTag = (names, cls) => addTags(svgClasses, names, cls);
i.clearTagCache = () => { htmlInfo.clear(); otherInfo.clear(); };

const EMPTY = [], construct = Reflect.construct;
const build = (id, type, info, cls) => {
  nextId = id; nextType = type; nextInfo = info;
  const w = construct(Node, EMPTY, cls); // skips the constructors of subclasses, which are for page scripts
  if (id >= 0) { while (W.length <= id) W.push(undefined); W[id] = w; }
  return w;
};
const make = id => {
  const type = op.nodeType(id);
  switch (type) {
    case 1: { const ns = op.ns(id), local = op.local(id); const info = ns === HTML_NS && op.prefix(id) === null ? infoFor(local) : infoForNS(ns, op.name(id), local); return build(id, 1, info, info.cls); }
    case 3: return build(id, 3, null, Text);
    case 8: return build(id, 8, null, Comment);
    case 7: return build(id, 7, null, ProcessingInstruction);
    case 9: return build(id, 9, null, HTMLDocument);
    case 10: return build(id, 10, null, DocumentType);
    default: if (op.shadowHost(id) >= 0) { anyShadow = true; return build(id, 11, null, ShadowRoot); } return build(id, 11, null, DocumentFragment);
  }
};
const wrap = i.wrap = id => id < 0 ? null : W[id] || make(id);
// The node that follows `id` and everything in it, inside `root`; -1 at the end.
const after = (id, root) => { while (id >= 0 && id !== root) { const n = op.next(id); if (n >= 0) return n; id = op.parent(id); } return -1; };
const rootOf = id => { for (let p; (p = op.parent(id)) >= 0;) id = p; return id; };
const slotFor = i.slotFor = (id, host = op.parent(id)) => {
  if (host < 0) return -1; const sr = op.shadow(host); if (sr < 0) return -1;
  const t = op.nodeType(id); if (t !== 1 && t !== 3) return -1;
  const name = t === 1 ? op.getAttr(id, 'slot') ?? '' : '';
  for (const s of op.byTag(sr, 'slot')) if ((op.getAttr(s, 'name') ?? '') === name) return s;
  return -1;
};

// ---------------------------------------------------------------- tree changes
const attrHooks = i.attrHooks = [], connectedHooks = i.connectedHooks = [], removeHooks = i.removeHooks = [];
let moCount = 0;
const hooksChanged = i.hooksChanged = () => { slow = far !== null || moCount > 0 || attrHooks.length > 0 || connectedHooks.length > 0 || removeHooks.length > 0 || !!i.ce?.active; };
let parserHook = false;
// customElements.define sets this after it registers a definition
defineProperty(i, 'needsParserHook', { get: () => parserHook, set(v) { parserHook = v; hooksChanged(); }, configurable: true });
const pending = new Set(); // script/style/link/iframe elements made by script that are not connected yet
i.pend = id => { pending.add(id); if (op.local(id) === 'style') styleSeen = true; };
i.pending = id => pending.has(id);
const flushPending = () => {
  for (const id of [...pending]) {
    if (!pending.has(id) || !op.isConnected(id)) continue;
    const local = op.local(id);
    if (local === 'script') { if (op.getAttr(id, 'src') === null && op.getAttr(id, 'href') === null && op.first(id) < 0) continue; pending.delete(id); op.scriptInserted(id); version++; }
    else { pending.delete(id); if (local === 'iframe' || local === 'frame') op.frameInserted(id); else op.styleChanged(id); }
  }
};
const track = (id, scripts) => { for (const x of op.queryAll(id, scripts ? 'script,style,link,iframe,frame' : 'style,link,iframe,frame')) pending.add(x); };
i.trackScripts = id => { track(id, true); if (op.isConnected(id)) flushPending(); };
const kidsChanged = i.kidsChanged = node => { // children of a script or style element changed
  if (far !== null) { far('kidsChanged', idOf(node)); return; }
  const id = idOf(node), k = tagOf(node).kind;
  if (k === 2) { if (op.isConnected(id)) op.styleChanged(id); } else if (k === 1 && pending.has(id)) flushPending();
};
const hierarchy = m => domError('HierarchyRequestError', m);
// Only elements, fragments and documents have children, and a document takes neither text nor a second root element.
const checkParent = (p, c) => {
  const t = typeOf(p), k = typeOf(c), bad = m => { throw hierarchy(`Failed to execute 'insertBefore' on 'Node': ${m}`); };
  if (t !== 9 && t !== 11) bad('This node type does not support this method.');
  if (t === 9 && (k === 3 || k === 4)) bad(`Nodes of type '${c.nodeName}' may not be inserted inside nodes of type '#document'.`);
  if (t !== 9 && k === 10) bad('A doctype can only be inserted in a document.');
};
const insertId = i.insertId = (p, k, type, b) => {
  if (type === 1 || type === 11) { if (k === p || op.first(k) >= 0 && op.contains(k, p) || type === 11 && W[k] instanceof ShadowRoot) throw hierarchy("Failed to execute 'appendChild' on 'Node': The new child element contains the parent."); }
  else if (type === 9 || type === 2) throw hierarchy("Failed to execute 'appendChild' on 'Node': Nodes of this type may not be inserted here.");
  if (k === b) b = op.next(k);
  version++;
  if (!slow) { op.insert(p, k, b); if (anyShadow) slotsChanged(p); if (pending.size) flushPending(); return; }
  if (far !== null) { far('insert', p, k, type, b); return; }
  const nodes = type === 11 ? op.childIds(k) : [k];
  if (nodes.length === 0) return;
  if (type !== 11) { const old = op.parent(k); if (old >= 0) removeId(old, k); }
  const prev = moCount ? b >= 0 ? op.prev(b) : op.last(p) : -1; if (i.ranges && b >= 0) i.ranges.insert(p, b, nodes.length);
  op.insert(p, k, b);
  if (moCount) { if (type === 11) record('childList', k, [], nodes, -1, -1); record('childList', p, nodes, [], prev, b); }
  if (op.isConnected(p)) for (const n of nodes) connected(n, true);
  if (anyShadow) slotsChanged(p);
  if (pending.size) flushPending();
};
const connected = (n, on) => { // n = root of a subtree that was just connected or disconnected
  for (const h of connectedHooks) h(n, on);
  const ce = i.ce; if (ce !== undefined && ce.active) { const w = wrap(n); if (on) ce.connected(w); else ce.disconnected(w); }
};
const slotsChanged = p => { if (op.nodeType(p) === 1 && op.shadow(p) >= 0) i.hostChildrenChanged?.(wrap(p)); };
// A removed node stays watched by the subtree observers of its old ancestors until they are called.
const transient = new Map();
const keepWatching = i.keepWatching = (p, k) => { if (moForward !== null) moForward('keepWatching', p, k); for (let n = p; n >= 0; n = op.parent(n)) for (const { mo, opts } of [...observed.get(n) || [], ...transient.get(n) || []]) if (opts.subtree) { let l = transient.get(k); if (!l) transient.set(k, l = []); if (!l.some(r => r.mo === mo && r.opts === opts)) l.push({ mo, opts }); } };
const removeId = i.removeId = (p, k) => {
  version++;
  if (!slow) { op.detach(k); if (anyShadow) slotsChanged(p); return; }
  if (far !== null) { far('remove', p, k); return; }
  for (const h of removeHooks) h(p, k);
  const conn = op.isConnected(k), prev = moCount ? op.prev(k) : -1, next = moCount ? op.next(k) : -1;
  if (moCount) { record('childList', p, [], [k], prev, next); keepWatching(p, k); }
  op.detach(k);
  if (conn) connected(k, false);
  if (anyShadow) slotsChanged(p);
};
const SPECIAL = /<(?:style|link|i?frame)/i;
// Replaces all children of id with the text or the parsed HTML in s
const replaceKids = i.replaceKids = (id, html, s, special) => {
  version++;
  const fn = html ? op.setInnerHTML : op.setTextContent;
  if (!slow) { fn(id, s); if (special) { track(id, false); if (op.isConnected(id)) flushPending(); } return; }
  if (far !== null) { far('replaceKids', id, html, s, special); return; }
  const old = op.childIds(id), conn = op.isConnected(id);
  for (const h of removeHooks) for (const k of old) h(id, k);
  fn(id, s);
  const now = op.childIds(id);
  if (moCount && (old.length || now.length)) record('childList', id, now, old, -1, -1);
  if (conn) { for (const k of old) if (op.nodeType(k) === 1) connected(k, false); for (const k of now) if (op.nodeType(k) === 1) connected(k, true); }
  if (anyShadow) slotsChanged(id);
  if (special) { track(id, false); if (op.isConnected(id)) flushPending(); }
};
const asNode = v => { if (!isNode(v)) return document.createTextNode(String(v)); bring(v); return v; };
const fromNodes = list => { if (list.length === 1) return asNode(list[0]); const f = document.createDocumentFragment(), id = idOf(f); for (const x of [...list]) { const n = asNode(x); insertId(id, idOf(n), typeOf(n), -1); } return f; };
const putNodes = (p, list, b) => { if (list.length === 0) return; const n = fromNodes(list); insertId(p, idOf(n), typeOf(n), b); if (W[p] && tagOf(W[p])?.kind) kidsChanged(W[p]); };
i.insert = (parent, node, before) => { bring(node); insertId(idOf(parent), idOf(node), typeOf(node), before ? idOf(before) : -1); return node; };
i.remove = node => { const k = idOf(node), p = op.parent(k); if (p >= 0) removeId(p, k); };

// ---------------------------------------------------------------- nodes of other windows
// Every frame has its own document arena. All windows of a page share the private names of Node, so a node of another window looks
// like one of ours; only `W` tells. When it comes here its data is copied over and its wrapper, with listeners and all, is kept.
const isMine = i.isMine = n => { const id = idOf(n); return id < 0 || W[id] === n; };
const bring = i.bring = n => {
  if (isMine(n) || typeOf(n) === 9) return;
  const r = op.nodeTake(n, 0); if (r === null) throw hierarchy('The node belongs to a document that is out of reach.');
  settle(r[0], r[1]);
};
const copyIn = (n, deep) => { const r = op.nodeTake(n, deep ? 2 : 1); if (r === null) throw domError('NotSupportedError', "Failed to execute 'importNode' on 'Document': The node belongs to a document that is out of reach."); settle(r[0], r[1]); return wrap(r[0][0]); };
const settle = (ids, { list, scripts }) => {
  const root = ids[0]; version++;
  for (const { at, node, run, state } of list) {
    const id = ids[at]; if (node !== null) rewrap(id, node); if (run) pending.add(id);
    if (state === undefined) continue;
    if (node instanceof ShadowRoot) { anyShadow = true; shadowOpts.set(node, state); } else i.putState?.(wrap(id), state, node === null);
  }
  if (op.nodeType(root) === 1 && (KIND[op.local(root)] || 0) > 1) pending.add(root);
  track(root, scripts);
};
// These two run in the window the node comes from. mode: 0 = move, 1 = copy, 2 = copy with children
hooks.nodeOut = (n, mode) => {
  if (!isNode(n) || !isMine(n) || typeOf(n) === 9 || typeOf(n) === 2 || n instanceof ShadowRoot) return -1;
  if (mode === 0) i.remove(n); return idOf(n);
};
hooks.nodeGone = (ids, mode) => {
  const list = []; version++;
  for (let at = 0; at < ids.length; at++) {
    const id = ids[at], w = W[id];
    if (mode !== 0) { const state = w && i.stateOf?.(w), run = at === 0 && op.local(id) === 'script' && !startedScript(id); if (state || run) list.push({ at, node: null, run, state }); continue; }
    const run = pending.delete(id); if (!w) { if (run) list.push({ at, node: null, run }); continue; }
    W[id] = undefined; collections.delete(w); ownerDocs.delete(w);
    list.push({ at, node: w, run, state: w instanceof ShadowRoot ? shadowOpts.get(w) : i.stateOf?.(w) });
  }
  return { list, scripts: mode !== 0 && !op.isConnected(ids[0]) };
};

const attrChanged = (el, id, name, old, val, ns) => {
  if (name.charCodeAt(0) === 111 && name.charCodeAt(1) === 110) inlineChanged(el, name);
  const kind = tagOf(el).kind;
  if (kind !== 0) {
    if (kind === 1) { if (pending.has(id)) flushPending(); }
    else if (kind === 4) { if ((name === 'src' || name === 'srcdoc') && old !== val && !pending.has(id) && op.isConnected(id)) op.frameInserted(id); }
    else if (kind === 5) { if (old !== val && (name === 'rows' || name === 'cols') && op.isConnected(id)) op.frameInserted(id); }
    else if (old !== val && (name === 'href' || name === 'rel' || name === 'media' || name === 'disabled' || name === 'type') && op.isConnected(id)) op.styleChanged(id);
  }
  if (slow) { if (moCount) record('attributes', id, name, old, ns); for (const h of attrHooks) h(id, name, old, val, ns ?? null); if (i.ce !== undefined && i.ce.active) i.ce.attribute(el, name, old, val, ns ?? null); }
};
const setAttr = i.setAttr = (el, name, v) => {
  const id = idOf(el); version++;
  if (slow || tagOf(el).kind !== 0 || name.charCodeAt(0) === 111 && name.charCodeAt(1) === 110) { if (far !== null) { far('setAttr', id, name, v); return; } const old = op.getAttr(id, name); op.setAttr(id, name, v); attrChanged(el, id, name, old, v, null); }
  else op.setAttr(id, name, v);
};
const removeAttr = i.removeAttr = (el, name) => {
  const id = idOf(el), old = op.getAttr(id, name); if (old === null) return;
  if (far !== null) { far('removeAttr', id, name); return; }
  version++; op.removeAttr(id, name); attrChanged(el, id, name, old, null, null);
};
const setAttrNS = i.setAttrNS = (el, ns, n, v) => {
  const id = idOf(el); if (far !== null) { far('setAttrNS', id, ns, n, v); return; }
  const old = op.getAttr(id, n); version++; op.setAttrNS(id, ns, n, v); attrChanged(el, id, n, old, v, ns);
};
i.getAttr = (el, name) => op.getAttr(idOf(el), name);

// ---------------------------------------------------------------- collections
const listState = new WeakMap(); // proxy -> {get, ver, items, conv}
// While the page is read, the parser adds nodes that `version` does not count.
const itemsOf = s => { const seen = page.readyState === 'loading' ? op.domVersion() : 0; if (s.ver !== version || far !== null || s.seen !== seen) { s.items = s.get(); s.ver = version; s.seen = seen; } return s.items; };
const at = (s, n) => { const a = itemsOf(s); return n >= 0 && n < a.length ? s.conv ? s.conv(a[n]) : a[n] : undefined; };
const isIndex = p => { const c = p.charCodeAt(0); return c >= 48 && c <= 57 && String(p >>> 0) === p; };
const named = (s, p) => {
  if (p === '') return undefined;
  if (s.named) return s.named(p);
  for (const id of itemsOf(s)) if (op.getAttr(id, 'id') === p || op.getAttr(id, 'name') === p) return wrap(id);
};
const liveHandler = {
  get(t, p, r) {
    if (typeof p === 'string') {
      const s = t.s; if (p === 'length') return itemsOf(s).length;
      if (isIndex(p)) return at(s, +p);
      if (p in t) return Reflect.get(t, p, r);
      if (s.name) return named(s, p);
      return undefined;
    }
    return Reflect.get(t, p, r);
  },
  has(t, p) { return typeof p === 'string' && (isIndex(p) ? +p < itemsOf(t.s).length : t.s.name && p !== 's' && !(p in t) && named(t.s, p) !== undefined) || p !== 's' && Reflect.has(t, p); },
  set(t, p, v) { if (typeof p === 'string' && isIndex(p)) { if (t.s.set) { t.s.set(+p, v); return true; } return true; } if (p === 'length' && t.s.setLength) { t.s.setLength(v); return true; } return Reflect.set(t, p, v); },
  deleteProperty(t, p) { return Reflect.deleteProperty(t, p); },
  ownKeys(t) { const n = itemsOf(t.s).length, k = []; for (let x = 0; x < n; x++) k.push(String(x)); for (const x of Reflect.ownKeys(t)) if (x !== 's') k.push(x); return k; },
  getOwnPropertyDescriptor(t, p) { if (typeof p === 'string' && isIndex(p)) { const v = at(t.s, +p); return v === undefined ? undefined : { value: v, writable: false, enumerable: true, configurable: true }; } return p === 's' ? undefined : Reflect.getOwnPropertyDescriptor(t, p); },
};
const live = (cls, state) => { const t = Object.create(cls.prototype); defineProperty(t, 's', { value: state, configurable: true, enumerable: false }); const p = new Proxy(t, liveHandler); listState.set(p, state); return p; };
const listLength = l => { const s = listState.get(l); return s ? itemsOf(s).length : staticLen.get(l) ?? 0; };
const staticLen = new WeakMap();
const listProto = {
  values: ArrayProto.values, keys: ArrayProto.keys, entries: ArrayProto.entries, forEach: ArrayProto.forEach, [Symbol.iterator]: ArrayProto.values,
};
const addList = (proto, names) => { for (const n of names) defineProperty(proto, n, { value: listProto[n], writable: true, configurable: true, enumerable: typeof n === 'string' }); };
class NodeList { constructor() { throw illegal(); } get length() { return listLength(this); } item(n) { return this[n >>> 0] ?? null; } }
addList(NodeList.prototype, ['values', 'keys', 'entries', 'forEach', Symbol.iterator]);
expose('NodeList', NodeList);
class HTMLCollection { constructor() { throw illegal(); } get length() { return listLength(this); } item(n) { return this[n >>> 0] ?? null; } namedItem(n) { const s = listState.get(this); n = String(n); return s && n ? named(s, n) ?? null : null; } }
addList(HTMLCollection.prototype, [Symbol.iterator]);
expose('HTMLCollection', HTMLCollection);
const nodeList = i.nodeList = nodes => { const l = Object.create(NodeList.prototype); for (let k = 0; k < nodes.length; k++) l[k] = nodes[k]; staticLen.set(l, nodes.length); return l; };
const idList = ids => { const l = Object.create(NodeList.prototype), n = ids.length; for (let k = 0; k < n; k++) l[k] = wrap(ids[k]); staticLen.set(l, n); return l; };
i.collection = (root, get, cls = HTMLCollection, extra) => live(cls, { get, ver: 0, items: null, conv: wrap, name: true, ...extra });
i.itemsOf = l => itemsOf(listState.get(l));
const collections = new WeakMap(); // node -> Map key -> collection
const cached = (node, key, get) => { let m = collections.get(node); if (!m) collections.set(node, m = new Map()); let c = m.get(key); if (!c) m.set(key, c = i.collection(node, get)); return c; };
const elementKids = id => op.childIds(id).filter(k => op.nodeType(k) === 1);

// ---------------------------------------------------------------- Node
const need = (n, name) => { if (!isNode(n)) throw new TypeError(`Failed to execute '${name}' on 'Node': parameter 1 is not of type 'Node'.`); };
const STATEFUL = new Set(['input', 'textarea', 'select', 'option']);
const altDocs = new Map(), ownerDocs = new WeakMap(); // documents from DOMParser and createHTMLDocument
class Node extends EventTarget {
  #id; #type; #info; #kids = null;
  constructor() {
    super();
    if (nextId === -1) {
      const r = i.constructElement ? i.constructElement(new.target) : null;
      if (r === null || r === undefined) throw illegal();
      if (typeof r === 'object') return r;
      this.#id = r; this.#type = 1; const local = op.local(r); this.#info = infoFor(local);
      while (W.length <= r) W.push(undefined); W[r] = this;
      return;
    }
    this.#id = nextId; this.#type = nextType; this.#info = nextInfo; nextId = -1;
  }
  static {
    idOf = i.idOf = n => n.#id;
    typeOf = i.typeOf = n => n.#type;
    tagOf = i.tagOf = n => n.#info;
    isNode = i.isNode = n => typeof n === 'object' && n !== null && #id in n;
    rewrap = (id, w) => {
      const type = w.#type; let info = null, cls = PLAIN[type];
      if (type === 1) { const ns = op.ns(id), local = op.local(id); info = ns === HTML_NS && op.prefix(id) === null ? infoFor(local) : infoForNS(ns, op.name(id), local); cls = info.cls; } else if (type === 11 && op.shadowHost(id) >= 0) cls = ShadowRoot;
      w.#id = id; w.#info = info; w.#kids = null; Object.setPrototypeOf(w, cls.prototype);
      while (W.length <= id) W.push(undefined); W[id] = w;
    };
  }
  get nodeType() { return this.#type; }
  get nodeName() { switch (this.#type) { case 1: return this.#info.tag; case 3: return '#text'; case 8: return '#comment'; case 9: return '#document'; case 11: return '#document-fragment'; case 4: return '#cdata-section'; default: return op.name(this.#id); } }
  get nodeValue() { const t = this.#type; return t === 3 || t === 8 || t === 7 || t === 4 ? op.data(this.#id) : null; }
  set nodeValue(v) { const t = this.#type; if (t === 3 || t === 8 || t === 7 || t === 4) setData(this, v === null ? '' : String(v)); }
  get parentNode() { const p = op.parent(this.#id); return p < 0 ? null : W[p] || make(p); }
  get parentElement() { const p = op.parent(this.#id); if (p < 0) return null; const w = W[p] || make(p); return w.#type === 1 ? w : null; }
  get firstChild() { const p = op.first(this.#id); return p < 0 ? null : W[p] || make(p); }
  get lastChild() { const p = op.last(this.#id); return p < 0 ? null : W[p] || make(p); }
  get nextSibling() { const p = op.next(this.#id); return p < 0 ? null : W[p] || make(p); }
  get previousSibling() { const p = op.prev(this.#id); return p < 0 ? null : W[p] || make(p); }
  get childNodes() { return this.#kids ??= live(NodeList, { get: () => op.childIds(this.#id), ver: 0, items: null, conv: wrap }); }
  get isConnected() { return op.isConnected(this.#id) || altDocs.size > 0 && altDocs.has(rootOf(this.#id)); }
  get ownerDocument() {
    if (this.#type === 9) return null;
    if (altDocs.size > 0) { const o = ownerDocs.get(this); if (o) return o; const r = rootOf(this.#id); const d = altDocs.get(r) || W[r] && ownerDocs.get(W[r]); if (d) return d; }
    return document;
  }
  get baseURI() { return document.baseURI; }
  get textContent() { const t = this.#type; return t === 9 || t === 10 ? null : op.textContent(this.#id); }
  set textContent(v) {
    const t = this.#type, s = v === null || v === undefined ? '' : String(v);
    if (t === 1 || t === 11) {
      if (!slow) { version++; op.setTextContent(this.#id, s); } else replaceKids(this.#id, false, s, false);
      if (t === 1 && this.#info.kind !== 0) kidsChanged(this);
    } else if (t === 9 || t === 10) return; else setData(this, s);
  }
  hasChildNodes() { return op.first(this.#id) >= 0; }
  appendChild(c) {
    need(c, 'appendChild'); if (W[c.#id] !== c) bring(c);
    insertId(this.#id, c.#id, c.#type, -1);
    if (this.#type === 1 ? this.#info.kind !== 0 : this.#type !== 11 && this.#type !== 9) this.#parentCheck();
    return c;
  }
  #parentCheck() { if (this.#type !== 1) throw hierarchy("Failed to execute 'appendChild' on 'Node': This node type does not support this method."); kidsChanged(this); }
  insertBefore(c, ref) {
    need(c, 'insertBefore'); if (W[c.#id] !== c) bring(c);
    if (arguments.length < 2) argc(arguments, 2, 'insertBefore', 'Node');
    let b = -1; if (this.#type !== 1) checkParent(this, c);
    if (ref !== null && ref !== undefined) { need(ref, 'insertBefore'); if (c.#type === 1 && c.contains(this)) throw hierarchy("Failed to execute 'insertBefore' on 'Node': The new child element contains the parent."); b = ref.#id; if (W[b] !== ref || op.parent(b) !== this.#id) throw domError('NotFoundError', "Failed to execute 'insertBefore' on 'Node': The node before which the new node is to be inserted is not a child of this node."); }
    insertId(this.#id, c.#id, c.#type, b);
    if (this.#type === 1 && this.#info.kind !== 0) kidsChanged(this);
    return c;
  }
  removeChild(c) {
    need(c, 'removeChild');
    if (W[c.#id] !== c || op.parent(c.#id) !== this.#id) throw domError('NotFoundError', "Failed to execute 'removeChild' on 'Node': The node to be removed is not a child of this node.");
    removeId(this.#id, c.#id);
    if (this.#type === 1 && this.#info.kind !== 0) kidsChanged(this);
    return c;
  }
  replaceChild(c, old) {
    need(c, 'replaceChild'); need(old, 'replaceChild');
    if (W[old.#id] !== old || op.parent(old.#id) !== this.#id) throw domError('NotFoundError', "Failed to execute 'replaceChild' on 'Node': The node to be replaced is not a child of this node.");
    if (c === old) return old; if (W[c.#id] !== c) bring(c);
    let b = op.next(old.#id); if (b === c.#id) b = op.next(b);
    if (c.#type === 1 && op.contains(c.#id, this.#id)) throw hierarchy("Failed to execute 'replaceChild' on 'Node': The new child element contains the parent.");
    removeId(this.#id, old.#id); insertId(this.#id, c.#id, c.#type, b);
    if (this.#type === 1 && this.#info.kind !== 0) kidsChanged(this);
    return old;
  }
  cloneNode(deep = false) {
    const t = this.#type;
    if (t === 9) return cloneDocument(this, deep);
    if (far !== null && t === 1) return wrap(far('clone', this.#id, !!deep));
    if (this instanceof ShadowRoot) throw domError('NotSupportedError', "Failed to execute 'cloneNode' on 'Node': ShadowRoot nodes are not clonable.");
    const id = op.clone(this.#id, !!deep);
    if (t !== 1) { if (t === 11 && deep) afterClone(this.#id, id); return t === 1 ? wrap(id) : build(id, t, null, t === 3 ? Text : t === 11 ? DocumentFragment : t === 8 ? Comment : t === 10 ? DocumentType : t === 7 ? ProcessingInstruction : Text); }
    if (this.#info.kind !== 0 && !(this.#info.kind === 1 && startedScript(this.#id))) pending.add(id);
    if (deep && op.first(id) >= 0) afterClone(this.#id, id);
    const c = build(id, 1, this.#info, this.#info.cls);
    if (i.cloneState !== undefined) { // typed values and checked state are not attributes
      if (i.ce?.active) i.ce.cloned(this, c);
      if (STATEFUL.has(this.#info.local)) i.cloneState(this, c);
      else if (deep && op.first(id) >= 0) { const from = op.queryAll(this.#id, 'input,textarea,select,option'); if (from.length) { const to = op.queryAll(id, 'input,textarea,select,option'); for (let k = 0; k < from.length; k++) if (W[from[k]]) i.cloneState(W[from[k]], wrap(to[k])); } }
    }
    return c;
  }
  contains(o) { if (o === null || o === undefined) return false; need(o, 'contains'); return isMine(o) && op.contains(this.#id, o.#id); }
  getRootNode(opt) { let r = rootOf(this.#id); if (opt && opt.composed) for (let h; (h = op.shadowHost(r)) >= 0;) r = rootOf(h); return wrap(r); }
  isSameNode(o) { return this === o; }
  isEqualNode(o) {
    if (o === null || o === undefined) return false; if (this === o) return true;
    const todo = [this.#id, o.#id]; // a list instead of recursion: pages choose the depth
    const same = (a, b) => {
      const t = op.nodeType(a); if (t !== op.nodeType(b)) return false;
      if (t === 3 || t === 8 || t === 7) return op.data(a) === op.data(b);
      if (t === 1) { if (op.name(a) !== op.name(b) || op.ns(a) !== op.ns(b)) return false; const x = op.attrs(a), y = op.attrs(b); if (x.length !== y.length) return false; for (let k = 0; k < x.length; k += 3) if (op.getAttr(b, x[k]) !== x[k + 2]) return false; }
      if (t === 10) return op.name(a) === op.name(b);
      const x = op.childIds(a), y = op.childIds(b); if (x.length !== y.length) return false;
      for (let k = x.length; k--;) todo.push(x[k], y[k]); return true;
    };
    while (todo.length) { const b = todo.pop(); if (!same(todo.pop(), b)) return false; }
    return true;
  }
  compareDocumentPosition(o) {
    need(o, 'compareDocumentPosition');
    const a = this.#id, b = o.#id; if (!isMine(o)) return a < b ? 37 : 35; if (a === b) return 0;
    if (op.contains(a, b)) return 20; if (op.contains(b, a)) return 10;
    const up = x => { const p = []; for (; x >= 0; x = op.parent(x)) p.push(x); return p.reverse(); };
    const p = up(a), q = up(b); if (p[0] !== q[0]) return a < b ? 37 : 35;
    let k = 0; while (p[k] === q[k]) k++;
    for (let x = p[k]; x >= 0; x = op.next(x)) if (x === q[k]) return 4;
    return 2;
  }
  normalize() {
    const root = this.#id; let k = op.first(root);
    while (k >= 0) {
      if (op.nodeType(k) !== 3) { const f = op.first(k); k = f >= 0 ? f : after(k, root); continue; }
      if (op.data(k) === '') { const n = after(k, root); removeId(op.parent(k), k); k = n; continue; }
      const rest = []; let s = op.data(k), at = s.length; const l = at;
      for (let n = op.next(k); n >= 0 && op.nodeType(n) === 3; n = op.next(n)) { rest.push(n); s += op.data(n); }
      if (rest.length) { setData(wrap(k), s, l, 0, s.length - l); for (const m of rest) { if (i.ranges) i.ranges.join(wrap(k), wrap(m), at); at += op.data(m).length; removeId(op.parent(m), m); } }
      k = after(k, root);
    }
  }
  lookupNamespaceURI(prefix) {
    prefix = prefix || null;
    for (let n = this.#type === 9 ? this.documentElement : this.#type === 1 ? this : this.parentElement; n && n.nodeType === 1; n = n.parentElement) {
      if (n.namespaceURI !== null && n.prefix === prefix) return n.namespaceURI;
      const v = n.getAttribute(prefix ? 'xmlns:' + prefix : 'xmlns'); if (v !== null) return v || null;
    }
    if (this.#type !== 1 && (this.#type === 11 || this.#type === 10 || !(this.#type === 9 ? this.documentElement : this.parentElement))) return null;
    return prefix === 'xml' ? XML_NS : prefix === 'xmlns' ? XMLNS_NS : null;
  }
  lookupPrefix(ns) { if (!ns) return null; for (let n = this.#type === 9 ? this.documentElement : this.#type === 1 ? this : this.parentElement; n && n.nodeType === 1; n = n.parentElement) { if (n.namespaceURI === ns && n.prefix) return n.prefix; for (const a of n.attributes) if (a.name.startsWith('xmlns:') && a.value === ns) return a.name.slice(6); } return null; }
  isDefaultNamespace(ns) { return this.lookupNamespaceURI(null) === (ns || null); }
}
constants(Node, { ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32 });
expose('Node', Node);
// A script that is in the page and not waiting has run already; its copies must not run again.
const startedScript = id => !pending.has(id) && op.isConnected(id);
const afterClone = (src, id) => { if (op.query(id, 'script,style,link,iframe,frame') >= 0) track(id, !op.isConnected(src)); };
// i.ranges (set by 12-html.js with the first Range) moves live ranges along: o, n = replaced part, added = length of the new part
const setData = i.setData = (node, s, o = 0, n = -1, added = s.length) => {
  const id = idOf(node); version++; if (far !== null) { far('setData', id, s, o, n, added); return; } if (i.ranges) i.ranges.data(node, o, n < 0 ? op.data(id).length : n, added);
  if (moCount) { const old = op.data(id); op.setData(id, s); record('characterData', id, null, old); } else op.setData(id, s);
  if (styleSeen && op.nodeType(id) === 3) { const p = op.parent(id); if (p >= 0 && op.local(p) === 'style') op.styleChanged(p); }
};
let styleSeen = false;

// State that costs too much to follow on every change is brought up to date just before a selector asks for it.
const liveSel = (node, s) => { s = String(s); if (s.includes(':') && /:(in)?valid|-range|:placeholder-shown|:target/i.test(s)) i.syncState?.(rootOf(idOf(node))); return s; };
const nextElement = id => { do id = op.next(id); while (id >= 0 && op.nodeType(id) !== 1); return wrap(id); };
const prevElement = id => { do id = op.prev(id); while (id >= 0 && op.nodeType(id) !== 1); return wrap(id); };
const mixin = (cls, o) => defineProperties(cls.prototype, Object.getOwnPropertyDescriptors(o));
const viable = (n, list) => { const s = new Set(list.filter(x => isNode(x) && isMine(x)).map(idOf)); while (n >= 0 && s.has(n)) n = op.next(n); return n; };
const ChildNode = {
  before(...l) { const id = idOf(this), p = op.parent(id); if (p < 0) return; const s = new Set(l.filter(x => isNode(x) && isMine(x)).map(idOf)); let b = op.prev(id); while (b >= 0 && s.has(b)) b = op.prev(b); const n = fromNodes(l); insertId(p, idOf(n), typeOf(n), b < 0 ? op.first(p) : op.next(b)); },
  after(...l) { const id = idOf(this), p = op.parent(id); if (p < 0) return; const b = viable(op.next(id), l); putNodes(p, l, b); },
  replaceWith(...l) { const id = idOf(this), p = op.parent(id); if (p < 0) return; const b = viable(op.next(id), l); if (l.length === 0) { removeId(p, id); return; } const n = fromNodes(l); if (op.parent(id) === p) removeId(p, id); insertId(p, idOf(n), typeOf(n), b); },
  remove() { const id = idOf(this), p = op.parent(id); if (p >= 0) removeId(p, id); },
};
const rethrow = e => { if (e instanceof DOMException) throw e; const m = String(e && e.message || e).replace(/^(Uncaught )?(Error: )?SyntaxError:? ?/, ''); throw domError('SyntaxError', m); };
const ParentNode = {
  get children() { const id = idOf(this); return cached(this, 'children', () => elementKids(id)); },
  get firstElementChild() { const c = op.first(idOf(this)); return c < 0 ? null : op.nodeType(c) === 1 ? wrap(c) : nextElement(c); },
  get lastElementChild() { const c = op.last(idOf(this)); return c < 0 ? null : op.nodeType(c) === 1 ? wrap(c) : prevElement(c); },
  get childElementCount() { return elementKids(idOf(this)).length; },
  append(...l) { putNodes(idOf(this), l, -1); },
  prepend(...l) { const id = idOf(this); putNodes(id, l, viable(op.first(id), l)); },
  replaceChildren(...l) { const id = idOf(this), n = l.length ? fromNodes(l) : null; for (const k of op.childIds(id)) removeId(id, k); if (n) insertId(id, idOf(n), typeOf(n), -1); },
  moveBefore(n, ref) { this.insertBefore(n, ref); },
  querySelector(s) { let r; s = liveSel(this, s); try { r = op.query(idOf(this), String(s)); } catch (e) { rethrow(e); } return r < 0 ? null : W[r] || make(r); },
  querySelectorAll(s) { let r; s = liveSel(this, s); try { r = op.queryAll(idOf(this), String(s)); } catch (e) { rethrow(e); } return idList(r); },
};
const ByTag = {
  getElementsByTagName(t) { const id = idOf(this); t = String(t); return cached(this, 't ' + t, () => op.byTag(id, t)); },
  getElementsByTagNameNS(ns, t) { const id = idOf(this); t = String(t); ns = ns || ''; return cached(this, `n ${ns} ${t}`, () => op.byTag(id, '*').filter(e => (t === '*' || op.local(e) === t) && (ns === '*' || op.ns(e) === ns))); },
  getElementsByClassName(c) { const id = idOf(this); c = String(c); return cached(this, 'c ' + c, () => op.byClass(id, c)); },
};

// ---------------------------------------------------------------- character data
const argc = (a, n, m, c) => { if (a.length < n) throw new TypeError(`Failed to execute '${m}' on '${c}': ${n} argument${n > 1 ? 's' : ''} required, but only ${a.length} present.`); };
class CharacterData extends Node {
  get data() { return op.data(idOf(this)); }
  set data(v) { setData(this, v === null ? '' : String(v)); }
  get length() { return op.data(idOf(this)).length; }
  substringData(o, n) { argc(arguments, 2, 'substringData', 'CharacterData'); o >>>= 0; n >>>= 0; const s = this.data; if (o > s.length) throw domError('IndexSizeError', `Failed to execute 'substringData' on 'CharacterData': The offset ${o} is greater than the node's length (${s.length}).`); return s.slice(o, o + n); }
  appendData(s) { argc(arguments, 1, 'appendData', 'CharacterData'); this.replaceData(this.length, 0, s); }
  insertData(o, s) { argc(arguments, 2, 'insertData', 'CharacterData'); this.replaceData(o, 0, s); }
  deleteData(o, n) { argc(arguments, 2, 'deleteData', 'CharacterData'); this.replaceData(o, n, ''); }
  replaceData(o, n, s) { argc(arguments, 3, 'replaceData', 'CharacterData'); const d = this.data; o >>>= 0; n >>>= 0; if (o > d.length) throw domError('IndexSizeError', `Failed to execute 'replaceData' on 'CharacterData': The offset ${o} is greater than the node's length (${d.length}).`); n = Math.min(n, d.length - o); s = String(s); setData(this, d.slice(0, o) + s + d.slice(o + n), o, n, s.length); }
  get nextElementSibling() { return nextElement(idOf(this)); }
  get previousElementSibling() { return prevElement(idOf(this)); }
}
mixin(CharacterData, ChildNode);
expose('CharacterData', CharacterData);
const newText = s => build(op.createText(s), 3, null, Text);
class Text extends CharacterData {
  constructor(data = '') { if (nextId === -1) { nextId = op.createText(String(data)); nextType = 3; nextInfo = null; const id = nextId; super(); while (W.length <= id) W.push(undefined); W[id] = this; } else super(); }
  splitText(o) { argc(arguments, 1, 'splitText', 'Text'); o >>>= 0; const d = this.data; if (o > d.length) throw domError('IndexSizeError', "Failed to execute 'splitText' on 'Text': The offset is larger than the Text node's length."); const n = newText(d.slice(o)), id = idOf(this), p = op.parent(id); if (p >= 0) { insertId(p, idOf(n), 3, op.next(id)); if (i.ranges) i.ranges.split(this, n, o); } this.replaceData(o, d.length - o, ''); return n; }
  get wholeText() { let id = idOf(this), k; while ((k = op.prev(id)) >= 0 && op.nodeType(k) === 3) id = k; let s = ''; for (; id >= 0 && op.nodeType(id) === 3; id = op.next(id)) s += op.data(id); return s; }
  get assignedSlot() { return anyShadow ? wrap(slotFor(idOf(this))) : null; }
}
expose('Text', Text);
class Comment extends CharacterData { constructor(data = '') { if (nextId === -1) { nextId = op.createComment(String(data)); nextType = 8; nextInfo = null; const id = nextId; super(); while (W.length <= id) W.push(undefined); W[id] = this; } else super(); } }
expose('Comment', Comment);
class CDATASection extends Text { }
expose('CDATASection', CDATASection);
class ProcessingInstruction extends CharacterData { get target() { return op.name(idOf(this)); } }
expose('ProcessingInstruction', ProcessingInstruction);
const doctypeIds = new WeakMap();
class DocumentType extends Node { get name() { return op.name(idOf(this)); } get publicId() { return doctypeIds.get(this)?.[0] ?? ''; } get systemId() { return doctypeIds.get(this)?.[1] ?? ''; } }
mixin(DocumentType, ChildNode);
expose('DocumentType', DocumentType);

class DocumentFragment extends Node {
  constructor() { if (nextId === -1) { nextId = op.createFragment(); nextType = 11; nextInfo = null; const id = nextId; super(); while (W.length <= id) W.push(undefined); W[id] = this; } else super(); }
  getElementById(s) { return wrap(op.byId(idOf(this), String(s))); }
}
mixin(DocumentFragment, ParentNode);
expose('DocumentFragment', DocumentFragment);
const PLAIN = { 3: Text, 4: CDATASection, 7: ProcessingInstruction, 8: Comment, 10: DocumentType, 11: DocumentFragment };
const shadowOpts = new WeakMap();
const optsOf = id => { if (far === null) return { mode: op.shadowOpen(id) ? 'open' : 'closed' }; const [mode, delegatesFocus, slotAssignment, clonable, serializable] = far('shadowOpts', id); return { mode, delegatesFocus, slotAssignment, clonable, serializable }; };
i.shadowOpts = id => { const o = shadowOpts.get(wrap(id)); return [o?.mode ?? (op.shadowOpen(id) ? 'open' : 'closed'), !!o?.delegatesFocus, o?.slotAssignment ?? 'named', !!o?.clonable, !!o?.serializable]; };
class ShadowRoot extends DocumentFragment {
  constructor() { if (nextId === -1) throw illegal(); super(); }
  get host() { return wrap(op.shadowHost(idOf(this))); }
  get mode() { if (!shadowOpts.has(this)) shadowOpts.set(this, optsOf(idOf(this))); return shadowOpts.get(this)?.mode ?? 'open'; }
  get delegatesFocus() { return !!shadowOpts.get(this)?.delegatesFocus; }
  get slotAssignment() { return shadowOpts.get(this)?.slotAssignment ?? 'named'; }
  get clonable() { return !!shadowOpts.get(this)?.clonable; }
  get serializable() { return !!shadowOpts.get(this)?.serializable; }
  get innerHTML() { return op.innerHTML(idOf(this)); }
  set innerHTML(v) { setHTML(this, v); }
  setHTMLUnsafe(v) { setHTMLUnsafe(this, v); }
  getHTML() { return op.innerHTML(idOf(this)); }
  get activeElement() { for (let a = page.active; a >= 0;) { const r = rootOf(a); if (r === idOf(this)) return wrap(a); a = op.shadowHost(r); } return null; }
  elementFromPoint(x, y) { return pointHits(this, x, y)[0] ?? null; } elementsFromPoint(x, y) { return pointHits(this, x, y, true); }
  getSelection() { return globalThis.getSelection?.() ?? null; }
  get styleSheets() { return i.styleSheetsOf ? i.styleSheetsOf(this) : nodeList([]); }
  get adoptedStyleSheets() { let a = shadowOpts.get(this); return a.sheets ??= []; }
  set adoptedStyleSheets(v) { shadowOpts.get(this).sheets = [...v]; i.adoptedChanged?.(this); }
}
defineHandlers(ShadowRoot.prototype, ['slotchange']);
expose('ShadowRoot', ShadowRoot);

// ---------------------------------------------------------------- attributes
const attrState = new WeakMap(); // Attr -> {el, name, ns, value (when detached)}
class Attr extends Node {
  get name() { return attrState.get(this).name; }
  get nodeName() { return attrState.get(this).name; }
  get localName() { const n = this.name, k = n.indexOf(':'); return this.namespaceURI && k > 0 ? n.slice(k + 1) : n; }
  get prefix() { const n = this.name, k = n.indexOf(':'); return this.namespaceURI && k > 0 ? n.slice(0, k) : null; }
  get namespaceURI() { return attrState.get(this).ns || null; }
  get value() { const s = attrState.get(this); return s.el ? op.getAttr(idOf(s.el), s.name) ?? s.value : s.value; }
  set value(v) { const s = attrState.get(this); s.value = String(v); if (s.el) setAttr(s.el, s.name, s.value); }
  get nodeValue() { return this.value; } set nodeValue(v) { this.value = v ?? ''; }
  get textContent() { return this.value; } set textContent(v) { this.value = v ?? ''; }
  get ownerElement() { return attrState.get(this).el; }
  get specified() { return true; }
  get ownerDocument() { return document; }
  get parentNode() { return null; } get parentElement() { return null; } get firstChild() { return null; } get lastChild() { return null; } get nextSibling() { return null; } get previousSibling() { return null; }
  get childNodes() { return nodeList([]); } get isConnected() { const e = this.ownerElement; return !!e && e.isConnected; }
  hasChildNodes() { return false; }
  cloneNode() { return newAttr(null, this.name, this.namespaceURI, this.value); }
  contains(o) { return o === this; } getRootNode() { return this; }
  appendChild() { throw hierarchy("Failed to execute 'appendChild' on 'Node': This node type does not support this method."); }
}
expose('Attr', Attr);
const newAttr = (el, name, ns, value) => { const a = build(-2, 2, null, Attr); attrState.set(a, { el, name, ns, value }); return a; };
const attrNodes = new WeakMap(); // element -> Map name -> Attr
const attrNode = (el, name, ns, value) => { let m = attrNodes.get(el); if (!m) attrNodes.set(el, m = new Map()); let a = m.get(name); if (!a || attrState.get(a).el !== el) m.set(name, a = newAttr(el, name, ns, value)); return a; };
const dropAttrNode = (el, name) => { const m = attrNodes.get(el), a = m && m.get(name); if (a) { const s = attrState.get(a); s.value = op.getAttr(idOf(el), name) ?? s.value; s.el = null; m.delete(name); } };
class NamedNodeMap {
  constructor() { throw illegal(); }
  get length() { return listLength(this); }
  item(n) { return this[n >>> 0] ?? null; }
  getNamedItem(n) { return listState.get(this).el.getAttributeNode(n); }
  getNamedItemNS(ns, n) { return listState.get(this).el.getAttributeNodeNS(ns, n); }
  setNamedItem(a) { return listState.get(this).el.setAttributeNode(a); }
  setNamedItemNS(a) { return listState.get(this).el.setAttributeNode(a); }
  removeNamedItemNS(ns, n) { const a = this.getNamedItemNS(ns, n); if (!a) throw domError('NotFoundError', `Failed to execute 'removeNamedItemNS' on 'NamedNodeMap': No item with name '${n}' was found.`); return listState.get(this).el.removeAttributeNode(a); }
  removeNamedItem(n) { const a = this.getNamedItem(n); if (!a) throw domError('NotFoundError', `Failed to execute 'removeNamedItem' on 'NamedNodeMap': No item with name '${n}' was found.`); return listState.get(this).el.removeAttributeNode(a); }
}
addList(NamedNodeMap.prototype, [Symbol.iterator]);
expose('NamedNodeMap', NamedNodeMap);

// ---------------------------------------------------------------- DOMTokenList
const tokens = s => { if (s === null || s === '') return []; if (!/[\s]/.test(s)) return [s]; return [...new Set(s.split(/[\t\n\f\r ]+/).filter(Boolean))]; };
const checkToken = (t, m) => { t = String(t); if (t === '') throw domError('SyntaxError', `Failed to execute '${m}' on 'DOMTokenList': The token provided must not be empty.`); if (/[\t\n\f\r ]/.test(t)) throw domError('InvalidCharacterError', `Failed to execute '${m}' on 'DOMTokenList': The token provided ('${t}') contains HTML space characters, which are not valid in tokens.`); return t; };
class DOMTokenList {
  #el; #name; #supported;
  constructor(el, name, supported) { if (!isNode(el)) throw illegal(); this.#el = el; this.#name = name; this.#supported = supported; }
  #get() { return tokens(op.getAttr(idOf(this.#el), this.#name)); }
  get length() { return this.#get().length; }
  get value() { return op.getAttr(idOf(this.#el), this.#name) ?? ''; }
  set value(v) { setAttr(this.#el, this.#name, String(v)); }
  item(n) { return this.#get()[n >>> 0] ?? null; }
  contains(t) { const v = op.getAttr(idOf(this.#el), this.#name); return v !== null && (v === t || tokens(v).includes(String(t))); }
  #save(a) { const old = op.getAttr(idOf(this.#el), this.#name); if (old === null && a.length === 0) return; setAttr(this.#el, this.#name, a.join(' ')); }
  add(...l) { l = l.map(t => checkToken(t, 'add')); const a = this.#get(); for (const t of l) if (!a.includes(t)) a.push(t); this.#save(a); }
  remove(...l) { l = l.map(t => checkToken(t, 'remove')); this.#save(this.#get().filter(x => !l.includes(x))); }
  toggle(t, force) { t = checkToken(t, 'toggle'); const a = this.#get(), has = a.includes(t); if (has) { if (force === true) return true; setAttr(this.#el, this.#name, a.filter(x => x !== t).join(' ')); return false; } if (force === false) return false; a.push(t); setAttr(this.#el, this.#name, a.join(' ')); return true; }
  replace(o, n) { o = String(o); n = String(n); if (n === '') checkToken(n, 'replace'); checkToken(o, 'replace'); checkToken(n, 'replace'); const a = this.#get(), k = a.indexOf(o); if (k < 0) return false; a[k] = n; setAttr(this.#el, this.#name, [...new Set(a)].join(' ')); return true; }
  supports(t) { if (!this.#supported) throw new TypeError("Failed to execute 'supports' on 'DOMTokenList': DOMTokenList has no supported tokens."); return this.#supported.includes(String(t).toLowerCase()); }
  toString() { return this.value; }
  forEach(f, self) { this.#get().forEach((v, k) => f.call(self, v, k, this)); }
  values() { return this.#get().values(); }
  keys() { return this.#get().keys(); }
  entries() { return this.#get().entries(); }
  [Symbol.iterator]() { return this.#get().values(); }
}
expose('DOMTokenList', DOMTokenList);
// classList[0] goes through the prototype chain, so the list itself needs no proxy
setPrototypeOf(DOMTokenList.prototype, new Proxy(Object.prototype, { get(t, p, r) { return typeof p === 'string' && isIndex(p) ? r.item(+p) ?? undefined : Reflect.get(t, p, r); } }));
i.tokenList = (el, attr, supported) => new DOMTokenList(el, attr, supported);

// ---------------------------------------------------------------- DOMRect
class DOMRectReadOnly {
  constructor(x = 0, y = 0, width = 0, height = 0) { this.x = +x; this.y = +y; this.width = +width; this.height = +height; }
  get top() { return Math.min(this.y, this.y + this.height); } get bottom() { return Math.max(this.y, this.y + this.height); }
  get left() { return Math.min(this.x, this.x + this.width); } get right() { return Math.max(this.x, this.x + this.width); }
  toJSON() { const { x, y, width, height, top, right, bottom, left } = this; return { x, y, width, height, top, right, bottom, left }; }
  static fromRect(o = {}) { return new this(o.x, o.y, o.width, o.height); }
}
expose('DOMRectReadOnly', DOMRectReadOnly);
const DOMRect = expose('DOMRect', class DOMRect extends DOMRectReadOnly { });
class DOMPointReadOnly {
  constructor(x = 0, y = 0, z = 0, w = 1) { this.x = +x; this.y = +y; this.z = +z; this.w = +w; }
  static fromPoint(o = {}) { return new this(o.x, o.y, o.z, o.w); }
  matrixTransform(m) { return matrix().DOMMatrixReadOnly.fromMatrix(m).transformPoint(this); }
  toJSON() { const { x, y, z, w } = this; return { x, y, z, w }; }
}
expose('DOMPointReadOnly', DOMPointReadOnly);
const DOMPoint = expose('DOMPoint', class DOMPoint extends DOMPointReadOnly { });
// ---------------------------------------------------------------- DOMMatrix: 16 numbers in column order, m11 m12 .. m44
const matrix = i.lib('DOMMatrixReadOnly DOMMatrix WebKitCSSMatrix', () => {
const MAT = ['m11', 'm12', 'm13', 'm14', 'm21', 'm22', 'm23', 'm24', 'm31', 'm32', 'm33', 'm34', 'm41', 'm42', 'm43', 'm44'], MAT2 = { a: 0, b: 1, c: 4, d: 5, e: 12, f: 13 };
const matId = () => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], RAD = Math.PI / 180;
const matMul = (a, b) => { const o = Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) { let s = 0; for (let k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k]; o[c * 4 + r] = s; } return o; };
const matRot = (x, y, z, deg) => { const l = Math.hypot(x, y, z), m = matId(); if (!l) return m; x /= l; y /= l; z /= l; const s = Math.sin(deg * RAD), c = Math.cos(deg * RAD), t = 1 - c; m[0] = t * x * x + c; m[1] = t * x * y + s * z; m[2] = t * x * z - s * y; m[4] = t * x * y - s * z; m[5] = t * y * y + c; m[6] = t * y * z + s * x; m[8] = t * x * z + s * y; m[9] = t * y * z - s * x; m[10] = t * z * z + c; return m; };
const matInv = m => { // Gauss-Jordan on rows of the transposed matrix; null when it has no inverse
  const a = [0, 1, 2, 3].map(r => [...m.slice(r * 4, r * 4 + 4), ...[0, 1, 2, 3].map(c => c === r ? 1 : 0)]);
  for (let c = 0; c < 4; c++) { let p = c; for (let r = c + 1; r < 4; r++) if (Math.abs(a[r][c]) > Math.abs(a[p][c])) p = r; if (!a[p][c] || !Number.isFinite(a[p][c])) return null; [a[c], a[p]] = [a[p], a[c]]; const d = a[c][c]; a[c] = a[c].map(x => x / d); for (let r = 0; r < 4; r++) if (r !== c && a[r][c]) { const k = a[r][c]; a[r] = a[r].map((x, j) => x - k * a[c][j]); } }
  return a.flatMap(r => r.slice(4));
};
const matParse = s => { // transform functions with lengths in px
  let m = matId(), flat = true; s = s.trim(); if (s === '' || s === 'none') return [m, true];
  const bad = () => domError('SyntaxError', `Failed to parse '${s}'.`), len = v => { if (!/^[+-]?[\d.]+(e[+-]?\d+)?(px)?$/i.test(v)) throw bad(); return parseFloat(v); }, ang = v => { const n = parseFloat(v); if (/deg$/.test(v) || n === 0) return n; if (/grad$/.test(v)) return n * .9; if (/rad$/.test(v)) return n / RAD; if (/turn$/.test(v)) return n * 360; throw bad(); };
  if (s.replace(/[a-z0-9]+\([^()]*\)/gi, '').trim()) throw bad();
  for (const [, name, args] of s.matchAll(/([a-z0-9]+)\(([^()]*)\)/gi)) {
    const v = args.split(/\s*,\s*|\s+/).filter(Boolean), n = name.toLowerCase(), t = matId(); let k = t;
    if (n === 'matrix' && v.length === 6) [k[0], k[1], k[4], k[5], k[12], k[13]] = v.map(len);
    else if (n === 'matrix3d' && v.length === 16) { k = v.map(len); flat = false; }
    else if (n === 'translate') { k[12] = len(v[0]); k[13] = len(v[1] ?? '0'); } else if (n === 'translatex') k[12] = len(v[0]); else if (n === 'translatey') k[13] = len(v[0]);
    else if (n === 'translatez') { k[14] = len(v[0]); flat = false; } else if (n === 'translate3d') { [k[12], k[13], k[14]] = v.map(len); flat = false; }
    else if (n === 'scale') { k[0] = len(v[0]); k[5] = len(v[1] ?? v[0]); } else if (n === 'scalex') k[0] = len(v[0]); else if (n === 'scaley') k[5] = len(v[0]); else if (n === 'scalez') { k[10] = len(v[0]); flat = false; } else if (n === 'scale3d') { [k[0], k[5], k[10]] = v.map(len); flat = false; }
    else if (n === 'rotate' || n === 'rotatez') { k = matRot(0, 0, 1, ang(v[0])); if (n === 'rotatez') flat = false; } else if (n === 'rotatex') { k = matRot(1, 0, 0, ang(v[0])); flat = false; } else if (n === 'rotatey') { k = matRot(0, 1, 0, ang(v[0])); flat = false; } else if (n === 'rotate3d') { k = matRot(len(v[0]), len(v[1]), len(v[2]), ang(v[3])); flat = false; }
    else if (n === 'skewx') k[4] = Math.tan(ang(v[0]) * RAD); else if (n === 'skewy') k[1] = Math.tan(ang(v[0]) * RAD); else if (n === 'skew') { k[4] = Math.tan(ang(v[0]) * RAD); k[1] = Math.tan(ang(v[1] ?? '0deg') * RAD); }
    else throw bad();
    if (k.some(x => !Number.isFinite(x))) throw bad(); m = matMul(m, k);
  }
  return [m, flat];
};
let matOf;
class DOMMatrixReadOnly {
  #m = matId(); #flat = true;
  static { matOf = o => o instanceof DOMMatrixReadOnly ? [o.#m, o.#flat] : null; }
  constructor(init) {
    if (init === undefined) return;
    if (typeof init === 'string') { [this.#m, this.#flat] = matParse(init); return; }
    if (typeof init !== 'object' || init === null || !(Symbol.iterator in init)) { [this.#m, this.#flat] = matParse(String(init)); return; }
    const v = Array.from(init, Number); if (v.length === 6) [this.#m[0], this.#m[1], this.#m[4], this.#m[5], this.#m[12], this.#m[13]] = v; else if (v.length === 16) { this.#m = v; this.#flat = false; } else throw new TypeError(`Failed to construct '${new.target.name}': The sequence must contain 6 elements for a 2D matrix or 16 elements for a 3D matrix.`);
  }
  static fromMatrix(o = {}) { const r = new this(), s = matOf(o); if (s) { r.#m = [...s[0]]; r.#flat = s[1]; return r; } for (const [k, n] of Object.entries(MAT2)) if (o[k] !== undefined) r.#m[n] = +o[k]; MAT.forEach((k, n) => { if (o[k] !== undefined) r.#m[n] = +o[k]; }); r.#flat = o.is2D ?? [2, 3, 6, 7, 8, 9, 10, 11, 14, 15].every(n => r.#m[n] === (n === 10 || n === 15 ? 1 : 0)); return r; }
  static fromFloat32Array(a) { return new this(a); } static fromFloat64Array(a) { return new this(a); }
  get is2D() { return this.#flat; } get isIdentity() { return this.#m.every((x, n) => x === (n % 5 ? 0 : 1)); }
  static set(o, m, flat) { o.#m = m; o.#flat &&= flat; return o; } static put(o, n, v) { o.#m[n] = +v; if ([2, 3, 6, 7, 8, 9, 11, 14].includes(n) ? +v !== 0 : (n === 10 || n === 15) && +v !== 1) o.#flat = false; }
  #with(k, flat) { const r = new DOMMatrix(); r.#m = matMul(this.#m, k); r.#flat = this.#flat && flat; return r; }
  multiply(o) { const [m, f] = matOf(DOMMatrixReadOnly.fromMatrix(o)); return this.#with(m, f); }
  translate(x = 0, y = 0, z = 0) { const k = matId(); k[12] = +x; k[13] = +y; k[14] = +z; return this.#with(k, !+z); }
  scale(x = 1, y = x, z = 1, ox = 0, oy = 0, oz = 0) { const k = matId(); k[0] = +x; k[5] = +y; k[10] = +z; k[12] = ox - x * ox; k[13] = oy - y * oy; k[14] = oz - z * oz; return this.#with(k, +z === 1 && !+oz); }
  scale3d(s = 1, ox = 0, oy = 0, oz = 0) { return this.scale(s, s, s, ox, oy, oz); } scaleNonUniform(x = 1, y = 1) { return this.scale(x, y); }
  rotate(x = 0, y, z) { if (y === undefined && z === undefined) return this.#with(matRot(0, 0, 1, +x), true); y = +(y ?? 0); z = +(z ?? 0); return this.#with(matMul(matMul(matRot(0, 0, 1, z), matRot(0, 1, 0, y)), matRot(1, 0, 0, +x)), !+x && !y); }
  rotateFromVector(x = 0, y = 0) { return this.rotate(x || y ? Math.atan2(y, x) / RAD : 0); } rotateAxisAngle(x = 0, y = 0, z = 0, a = 0) { return this.#with(matRot(+x, +y, +z, +a), !+x && !+y); }
  skewX(a = 0) { const k = matId(); k[4] = Math.tan(a * RAD); return this.#with(k, true); } skewY(a = 0) { const k = matId(); k[1] = Math.tan(a * RAD); return this.#with(k, true); }
  flipX() { return this.scale(-1, 1); } flipY() { return this.scale(1, -1); }
  inverse() { const r = new DOMMatrix(), v = matInv(this.#m); r.#m = v ?? Array(16).fill(NaN); r.#flat = this.#flat && !!v; return r; }
  transformPoint(p = {}) { const v = [p.x ?? 0, p.y ?? 0, p.z ?? 0, p.w ?? 1], m = this.#m; return new DOMPoint(...[0, 1, 2, 3].map(r => m[r] * v[0] + m[4 + r] * v[1] + m[8 + r] * v[2] + m[12 + r] * v[3])); }
  toFloat32Array() { return new Float32Array(this.#m); } toFloat64Array() { return new Float64Array(this.#m); }
  toString() { if (this.#m.some(x => !Number.isFinite(x))) throw domError('InvalidStateError', 'The matrix has a value that is not finite.'); return this.#flat ? `matrix(${Object.values(MAT2).map(n => this.#m[n]).join(', ')})` : `matrix3d(${this.#m.join(', ')})`; }
  toJSON() { const o = {}; for (const k of [...Object.keys(MAT2), ...MAT, 'is2D', 'isIdentity']) o[k] = this[k]; return o; }
}
const matSet = DOMMatrixReadOnly.set, matPut = DOMMatrixReadOnly.put; delete DOMMatrixReadOnly.set; delete DOMMatrixReadOnly.put;
const DOMMatrix = pub('DOMMatrix', class DOMMatrix extends DOMMatrixReadOnly {
  invertSelf() { const v = matInv(matOf(this)[0]); return matSet(this, v ?? Array(16).fill(NaN), !!v); }
  preMultiplySelf(o) { const [m, f] = matOf(DOMMatrixReadOnly.fromMatrix(o)); return matSet(this, matMul(m, matOf(this)[0]), f); }
  setMatrixValue(s) { const [m, f] = matParse(String(s)); matSet(this, m, true); if (!f) matSet(this, m, false); return this; }
});
for (const n of ['multiply', 'translate', 'scale', 'scale3d', 'rotate', 'rotateFromVector', 'rotateAxisAngle', 'skewX', 'skewY']) { const f = { [n + 'Self'](...a) { const [m, flat] = matOf(this[n](...a)); return matSet(this, m, flat); } }[n + 'Self']; defineProperty(DOMMatrix.prototype, n + 'Self', { value: f, writable: true, configurable: true, enumerable: true }); }
for (const [k, n] of [...MAT.map((k, n) => [k, n]), ...Object.entries(MAT2)]) { const get = function () { return matOf(this)[0][n]; }; defineProperty(DOMMatrixReadOnly.prototype, k, { get, enumerable: true, configurable: true }); defineProperty(DOMMatrix.prototype, k, { get, set(v) { matPut(this, n, v); }, enumerable: true, configurable: true }); }
pub('DOMMatrixReadOnly', DOMMatrixReadOnly);
return { DOMMatrixReadOnly, DOMMatrix, WebKitCSSMatrix: DOMMatrix };
});
// Elements at a point of the window as a document or shadow root sees them: what is inside other shadow trees shows as their host.
const pointHits = (scope, x, y, all) => {
  x = +x; y = +y; if (!(x >= 0 && y >= 0 && x <= page.width && y <= page.height)) return [];
  const at = idOf(scope), seen = new Set(), ids = all ? op.hitTest(x, y, true) : [op.hitTest(x, y)]; if (ids[0] === -1 && document.documentElement) ids[0] = idOf(document.documentElement);
  for (let h of ids) { for (let r, o; h >= 0 && (r = rootOf(h)) !== at && (o = op.shadowHost(r)) >= 0;) h = o; if (h >= 0) seen.add(h); }
  return [...seen].map(wrap);
};
const clientRect = id => { const r = op.rect(id); return new DOMRect(r[0] - (+globalThis.scrollX || 0), r[1] - (+globalThis.scrollY || 0), r[2], r[3]); };

// ---------------------------------------------------------------- Element
const attrNames = new Map(); // name as given -> lower case, after validation
const attrName = n => {
  let x = attrNames.get(n);
  if (x === undefined) { const s = String(n); if (s === '' || /[\s"'<>\/=\0]/.test(s)) throw domError('InvalidCharacterError', `Failed to execute 'setAttribute' on 'Element': '${s}' is not a valid attribute name.`); x = s.toLowerCase(); if (typeof n === 'string') attrNames.set(n, x); }
  return x;
};
const setHTML = (el, v) => { const id = idOf(el), s = v === null || v === undefined ? '' : String(v); replaceKids(id, true, s, SPECIAL.test(s)); if (typeOf(el) === 1 && tagOf(el).kind !== 0) kidsChanged(el); };
const setHTMLUnsafe = (el, v) => {
  v = String(v); if (!/shadowrootmode/i.test(v)) { setHTML(el, v); return; }
  const id = idOf(el), f = op.parseUnsafe(id, v), to = op.template(id); track(f, false); (to >= 0 ? wrap(to) : el).replaceChildren(wrap(f)); anyShadow = true;
};
const fragmentFrom = (ctx, html) => { const f = op.parseFragment(ctx, String(html)); if (SPECIAL.test(html)) track(f, false); return f; };
const tokenLists = new WeakMap(), attrMaps = new WeakMap(), scrolls = new WeakMap();
const own_qname = (t0, ns, local) => { const a = op.attrs(idOf(t0)); ns = ns || ''; for (let k = 0; k < a.length; k += 3) { const q = a[k], c = q.indexOf(':'); if (a[k + 1] === ns && (q === local || c > 0 && q.slice(c + 1) === local)) return q; } return null; };
const own_px = (t0, p) => { return parseFloat(op.computed(idOf(t0), p)) || 0; };
const own_isRoot = (t0) => { return t0 === document.documentElement || document.compatMode === 'BackCompat' && t0 === document.body; };
const own_extent = (t0, axis) => { const id = idOf(t0), r = op.rect(id); let m = 0; for (const k of elementKids(id)) { const q = op.rect(k); m = Math.max(m, q[axis] + q[axis + 2] - r[axis]); } return Math.round(m); };
class Element extends Node {
  get tagName() { return tagOf(this).tag; }
  get localName() { return tagOf(this).local; }
  get namespaceURI() { return tagOf(this).ns; }
  get prefix() { return op.prefix(idOf(this)); }
  get id() { return op.getAttr(idOf(this), 'id') ?? ''; }
  set id(v) { setAttr(this, 'id', String(v)); }
  get className() { return op.getAttr(idOf(this), 'class') ?? ''; }
  set className(v) { setAttr(this, 'class', String(v)); }
  get classList() { let t = tokenLists.get(this); if (!t) tokenLists.set(this, t = new DOMTokenList(this, 'class')); return t; }
  set classList(v) { this.className = v; }
  get slot() { return op.getAttr(idOf(this), 'slot') ?? ''; }
  set slot(v) { setAttr(this, 'slot', String(v)); }
  get part() { return new DOMTokenList(this, 'part'); }
  get attributes() {
    let m = attrMaps.get(this);
    if (!m) { const id = idOf(this); attrMaps.set(this, m = live(NamedNodeMap, { el: this, ver: 0, items: null, name: true, named: n => this.getAttributeNode(n) ?? undefined, get: () => { const a = op.attrs(id), out = []; for (let k = 0; k < a.length; k += 3) out.push(attrNode(this, a[k], a[k + 1], a[k + 2])); return out; } })); }
    return m;
  }
  getAttribute(n) { return op.getAttr(idOf(this), tagOf(this).html ? attrNames.get(n) ?? String(n).toLowerCase() : String(n)); }
  setAttribute(n, v) { if (arguments.length < 2) throw new TypeError(`Failed to execute 'setAttribute' on 'Element': 2 arguments required, but only ${arguments.length} present.`); const low = attrName(n); setAttr(this, tagOf(this).html ? low : String(n), typeof v === 'string' ? v : String(v)); }
  removeAttribute(n) { n = tagOf(this).html ? String(n).toLowerCase() : String(n); if (attrNodes.has(this)) dropAttrNode(this, n); removeAttr(this, n); }
  hasAttribute(n) { return this.getAttribute(n) !== null; }
  toggleAttribute(n, force) { const low = attrName(n); n = tagOf(this).html ? low : String(n); if (op.getAttr(idOf(this), n) === null) { if (force === false) return false; setAttr(this, n, ''); return true; } if (force === true) return true; removeAttr(this, n); return false; }
  hasAttributes() { return op.attrs(idOf(this)).length > 0; }
  getAttributeNames() { const a = op.attrs(idOf(this)), o = []; for (let k = 0; k < a.length; k += 3) o.push(a[k]); return o; }
  getAttributeNS(ns, n) { const q = own_qname(this, ns, String(n)); return q === null ? null : op.getAttr(idOf(this), q); }
  hasAttributeNS(ns, n) { return own_qname(this, ns, String(n)) !== null; }
  setAttributeNS(ns, n, v) {
    n = String(n); v = String(v); attrName(n);
    if (n.includes(':') && !ns) throw domError('NamespaceError', "Failed to execute 'setAttributeNS' on 'Element': '" + n + "' has a prefix but no namespace.");
    if (!ns) { setAttr(this, n, v); return; }
    setAttrNS(this, String(ns), n, v);
  }
  removeAttributeNS(ns, n) { const q = own_qname(this, ns, String(n)); if (q !== null) this.removeAttribute(q); }
  getAttributeNode(n) { n = tagOf(this).html ? String(n).toLowerCase() : String(n); const v = op.getAttr(idOf(this), n); return v === null ? null : attrNode(this, n, n.startsWith('xlink:') ? XLINK_NS : n.startsWith('xml:') ? XML_NS : n === 'xmlns' || n.startsWith('xmlns:') ? XMLNS_NS : '', v); }
  getAttributeNodeNS(ns, n) { const q = own_qname(this, ns, String(n)); return q === null ? null : this.getAttributeNode(q); }
  setAttributeNode(a) {
    const s = attrState.get(a); if (!s) throw new TypeError("Failed to execute 'setAttributeNode' on 'Element': parameter 1 is not of type 'Attr'.");
    if (s.el && s.el !== this) throw domError('InUseAttributeError', "Failed to execute 'setAttributeNode' on 'Element': The node provided is an attribute node that is already an attribute of another Element; attribute nodes must be explicitly cloned.");
    if (s.el === this) return a;
    const old = this.getAttributeNode(s.name); if (old) dropAttrNode(this, s.name);
    if (s.ns) this.setAttributeNS(s.ns, s.name, s.value); else setAttr(this, s.name, s.value);
    s.el = this; let m = attrNodes.get(this); if (!m) attrNodes.set(this, m = new Map()); m.set(s.name, a); return old;
  }
  setAttributeNodeNS(a) { return this.setAttributeNode(a); }
  removeAttributeNode(a) { const s = attrState.get(a); if (!s || s.el !== this) throw domError('NotFoundError', "Failed to execute 'removeAttributeNode' on 'Element': The node provided is owned by another element."); this.removeAttribute(s.name); return a; }
  get innerHTML() { return op.innerHTML(idOf(this)); }
  set innerHTML(v) { setHTML(this, v); }
  setHTMLUnsafe(v) { setHTMLUnsafe(this, v); }
  getHTML() { return op.innerHTML(idOf(this)); }
  get outerHTML() { return op.outerHTML(idOf(this)); }
  set outerHTML(v) {
    const id = idOf(this), p = op.parent(id); if (p < 0) return;
    if (op.nodeType(p) === 9) throw domError('NoModificationAllowedError', "Failed to set the 'outerHTML' property on 'Element': This element's parent is of type '#document', which is not an element node.");
    const f = fragmentFrom(op.nodeType(p) === 1 ? p : id, v === null ? '' : v), b = op.next(id); removeId(p, id); insertId(p, f, 11, b);
  }
  insertAdjacentHTML(where, html) {
    const id = idOf(this), p = op.parent(id); where = String(where).toLowerCase(); html = String(html);
    if (where === 'beforebegin' || where === 'afterend') { if (p < 0 || op.nodeType(p) === 9) throw domError('NoModificationAllowedError', "Failed to execute 'insertAdjacentHTML' on 'Element': The element has no parent."); insertId(p, fragmentFrom(op.nodeType(p) === 1 ? p : id, html), 11, where === 'beforebegin' ? id : op.next(id)); }
    else if (where === 'afterbegin') insertId(id, fragmentFrom(id, html), 11, op.first(id));
    else if (where === 'beforeend') insertId(id, fragmentFrom(id, html), 11, -1);
    else throw domError('SyntaxError', `Failed to execute 'insertAdjacentHTML' on 'Element': The value provided ('${where}') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'.`);
  }
  insertAdjacentElement(where, n) {
    const id = idOf(this), p = op.parent(id); need(n, 'insertAdjacentElement'); bring(n);
    switch (String(where).toLowerCase()) {
      case 'beforebegin': if (p < 0) return null; insertId(p, idOf(n), typeOf(n), id); break;
      case 'afterend': if (p < 0) return null; insertId(p, idOf(n), typeOf(n), op.next(id)); break;
      case 'afterbegin': insertId(id, idOf(n), typeOf(n), op.first(id)); break;
      case 'beforeend': insertId(id, idOf(n), typeOf(n), -1); break;
      default: throw domError('SyntaxError', `Failed to execute 'insertAdjacentElement' on 'Element': The value provided ('${where}') is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'.`);
    }
    return n;
  }
  insertAdjacentText(where, s) { this.insertAdjacentElement(where, newText(String(s))); }
  matches(s) { s = liveSel(this, s); try { return op.matches(idOf(this), String(s)); } catch (e) { rethrow(e); } }
  webkitMatchesSelector(s) { return this.matches(s); }
  closest(s) { let r; s = liveSel(this, s); try { r = op.closest(idOf(this), String(s)); } catch (e) { rethrow(e); } return wrap(r); }
  attachShadow(o) {
    if (!o || o.mode !== 'open' && o.mode !== 'closed') throw new TypeError("Failed to execute 'attachShadow' on 'Element': The provided value is not a valid ShadowRootMode.");
    const id = idOf(this), old = op.shadow(id);
    if (old >= 0) { const w = wrap(old); if (!shadowOpts.has(w)) { for (const k of op.childIds(old)) removeId(old, k); shadowOpts.set(w, { ...o }); return w; } throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': Shadow root cannot be created on a host which already hosts a shadow tree."); }
    const l = tagOf(this).local;
    if (!l.includes('-') && !/^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/.test(l)) throw domError('NotSupportedError', "Failed to execute 'attachShadow' on 'Element': This element does not support attachShadow");
    anyShadow = true; version++;
    if (far !== null) { const w = wrap(far('attachShadow', id, o.mode, !!o.delegatesFocus, o.slotAssignment === undefined ? 'named' : String(o.slotAssignment), !!o.clonable, !!o.serializable)); shadowOpts.set(w, { ...o }); return w; }
    const w = build(op.attachShadow(id, o.mode === 'open'), 11, null, ShadowRoot); shadowOpts.set(w, { ...o }); i.shadowAttached?.(this, w, o); return w;
  }
  get shadowRoot() { const s = op.shadow(idOf(this)); if (s < 0) return null; const w = wrap(s); anyShadow = true; if (!shadowOpts.has(w)) shadowOpts.set(w, optsOf(s)); return w.mode === 'open' ? w : null; }
  get assignedSlot() { return anyShadow ? wrap(slotFor(idOf(this))) : null; }
  get nextElementSibling() { return nextElement(idOf(this)); }
  get previousElementSibling() { return prevElement(idOf(this)); }
  getBoundingClientRect() { return clientRect(idOf(this)); }
  getClientRects() { const r = clientRect(idOf(this)), l = r.width || r.height ? [r] : []; l.item = n => l[n] ?? null; return l; }
  checkVisibility(o) { if (!op.isConnected(idOf(this))) return false; for (let n = idOf(this); n > 0 && op.nodeType(n) === 1; n = op.parent(n)) if (op.computed(n, 'display') === 'none') return false; return !(o && (o.checkVisibilityCSS || o.visibilityProperty) && op.computed(idOf(this), 'visibility') === 'hidden') && !(o && (o.checkOpacity || o.opacityProperty) && op.computed(idOf(this), 'opacity') === '0'); }
  get clientTop() { return Math.round(own_px(this, 'border-top-width')); }
  get clientLeft() { return Math.round(own_px(this, 'border-left-width')); }
  get clientWidth() { if (own_isRoot(this)) return page.width; const w = op.rect(idOf(this))[2]; return w === 0 || op.computed(idOf(this), 'display') === 'inline' ? 0 : Math.max(0, Math.round(w - own_px(this, 'border-left-width') - own_px(this, 'border-right-width'))); }
  get clientHeight() { if (own_isRoot(this)) return page.height; const h = op.rect(idOf(this))[3]; return h === 0 || op.computed(idOf(this), 'display') === 'inline' ? 0 : Math.max(0, Math.round(h - own_px(this, 'border-top-width') - own_px(this, 'border-bottom-width'))); }
  get scrollWidth() { return Math.max(this.clientWidth, own_extent(this, 0)); }
  get scrollHeight() { return Math.max(this.clientHeight, own_extent(this, 1)); }
  get scrollTop() { return own_isRoot(this) ? +globalThis.scrollY || 0 : scrolls.get(this)?.[1] ?? 0; }
  set scrollTop(v) { this.scrollTo(this.scrollLeft, +v || 0); }
  get scrollLeft() { return own_isRoot(this) ? +globalThis.scrollX || 0 : scrolls.get(this)?.[0] ?? 0; }
  set scrollLeft(v) { this.scrollTo(+v || 0, this.scrollTop); }
  scrollTo(x, y) {
    if (typeof x === 'object' && x !== null) { y = x.top ?? this.scrollTop; x = x.left ?? this.scrollLeft; }
    if (own_isRoot(this)) { globalThis.scrollTo?.(x, y); return; }
    x = Math.max(0, Math.min(+x || 0, this.scrollWidth - this.clientWidth)); y = Math.max(0, Math.min(+y || 0, this.scrollHeight - this.clientHeight));
    if (x === this.scrollLeft && y === this.scrollTop) return;
    scrolls.set(this, [x, y]); later(() => fireEvent(this, 'scroll'));
  }
  scroll(x, y) { this.scrollTo(x, y); }
  scrollBy(x, y) { if (typeof x === 'object' && x !== null) { y = x.top ?? 0; x = x.left ?? 0; } this.scrollTo(this.scrollLeft + (+x || 0), this.scrollTop + (+y || 0)); }
  scrollIntoView() { const r = op.rect(idOf(this)), y = +globalThis.scrollY || 0; if (r[1] < y || r[1] + r[3] > y + page.height) globalThis.scrollTo?.(+globalThis.scrollX || 0, r[1]); }
  scrollIntoViewIfNeeded() { this.scrollIntoView(); }
  getAnimations() { return []; }
  setPointerCapture(id) { i.capture(this, +id, 'set'); } releasePointerCapture(id) { i.capture(this, +id, 'release'); } hasPointerCapture(id) { return i.capture(this, +id, 'has'); }
  requestFullscreen() { return Promise.reject(new TypeError('Fullscreen is not supported')); }
  focus() { setFocus(idOf(this)); }
  blur() { if (page.active === idOf(this)) setFocus(-1); }
}
mixin(Element, ChildNode); mixin(Element, ParentNode); mixin(Element, ByTag);
let sharedHandlers = { __proto__: null }; // only while the snapshot is made
defineHandlers(Element.prototype, GLOBAL_HANDLERS, sharedHandlers);
for (const p of ['ariaAtomic', 'ariaAutoComplete', 'ariaBusy', 'ariaChecked', 'ariaColCount', 'ariaColIndex', 'ariaColSpan', 'ariaCurrent', 'ariaDescription', 'ariaDisabled', 'ariaExpanded', 'ariaHasPopup', 'ariaHidden', 'ariaInvalid', 'ariaKeyShortcuts', 'ariaLabel', 'ariaLevel', 'ariaLive', 'ariaModal', 'ariaMultiLine', 'ariaMultiSelectable', 'ariaOrientation', 'ariaPlaceholder', 'ariaPosInSet', 'ariaPressed', 'ariaReadOnly', 'ariaRelevant', 'ariaRequired', 'ariaRoleDescription', 'ariaRowCount', 'ariaRowIndex', 'ariaRowSpan', 'ariaSelected', 'ariaSetSize', 'ariaSort', 'ariaValueMax', 'ariaValueMin', 'ariaValueNow', 'ariaValueText', 'role']) {
  const a = p === 'role' ? p : 'aria-' + p.slice(4).toLowerCase();
  defineProperty(Element.prototype, p, { get() { return op.getAttr(idOf(this), a); }, set(v) { v === null || v === undefined ? removeAttr(this, a) : setAttr(this, a, String(v)); }, enumerable: true, configurable: true });
}
expose('Element', Element);

i.setActive = el => { if (far !== null) { far('setActive', el ? idOf(el) : -1); return; } page.active = el ? idOf(el) : -1; op.setLive(0, page.active); };
const setFocus = i.setFocus = id => {
  if (i.focusElement) { i.focusElement(wrap(id)); return; }
  const old = page.active >= 0 && op.isConnected(page.active) ? page.active : -1;
  if (old === id) return;
  const a = wrap(old), b = wrap(id), F = globalThis.FocusEvent, o = { composed: true, view: globalThis };
  page.active = id; op.setLive(0, id);
  if (a) { i.beforeBlur?.(a); fireEvent(a, 'blur', { ...o, relatedTarget: b }, F); fireEvent(a, 'focusout', { ...o, bubbles: true, relatedTarget: b }, F); }
  if (b && page.active === id) { fireEvent(b, 'focus', { ...o, relatedTarget: a }, F); fireEvent(b, 'focusin', { ...o, bubbles: true, relatedTarget: a }, F); }
};

// ---------------------------------------------------------------- traversal
const NodeFilter = { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_ATTRIBUTE: 2, SHOW_TEXT: 4, SHOW_CDATA_SECTION: 8, SHOW_ENTITY_REFERENCE: 16, SHOW_ENTITY: 32, SHOW_PROCESSING_INSTRUCTION: 64, SHOW_COMMENT: 128, SHOW_DOCUMENT: 256, SHOW_DOCUMENT_TYPE: 512, SHOW_DOCUMENT_FRAGMENT: 1024, SHOW_NOTATION: 2048 };
{ const f = function NodeFilter() { throw illegal(); }; for (const k in NodeFilter) defineProperty(f, k, { value: NodeFilter[k], enumerable: true }); expose('NodeFilter', f); }
const test = (id, show, filter) => { if (show !== 0xffffffff && !(show >>> op.nodeType(id) - 1 & 1)) return 3; if (filter === null) return 1; const n = wrap(id); return typeof filter === 'function' ? +filter(n) : +filter.acceptNode(n); };
const walkers = i.lib('TreeWalker NodeIterator', () => {
class TreeWalker {
  #root; #cur; #show; #filter;
  constructor(root, show, filter) { if (!isNode(root)) throw illegal(); this.#root = idOf(root); this.#cur = this.#root; this.#show = show; this.#filter = filter; }
  get root() { return wrap(this.#root); } get whatToShow() { return this.#show; } get filter() { return this.#filter; }
  get currentNode() { return wrap(this.#cur); } set currentNode(n) { this.#cur = idOf(n); }
  #to(id) { this.#cur = id; return W[id] || make(id); }
  parentNode() { let n = this.#cur; while (n >= 0 && n !== this.#root) { n = op.parent(n); if (n >= 0 && test(n, this.#show, this.#filter) === 1) return this.#to(n); } return null; }
  #child(first) {
    let n = first ? op.first(this.#cur) : op.last(this.#cur);
    while (n >= 0) {
      const r = test(n, this.#show, this.#filter); if (r === 1) return this.#to(n);
      if (r === 3) { const c = first ? op.first(n) : op.last(n); if (c >= 0) { n = c; continue; } }
      while (n >= 0) { const s = first ? op.next(n) : op.prev(n); if (s >= 0) { n = s; break; } n = op.parent(n); if (n < 0 || n === this.#root || n === this.#cur) return null; }
    }
    return null;
  }
  firstChild() { return this.#child(true); } lastChild() { return this.#child(false); }
  #sibling(next) {
    let n = this.#cur; if (n === this.#root) return null;
    for (;;) {
      let s = next ? op.next(n) : op.prev(n);
      while (s >= 0) { n = s; const r = test(n, this.#show, this.#filter); if (r === 1) return this.#to(n); s = next ? op.first(n) : op.last(n); if (r === 2 || s < 0) s = next ? op.next(n) : op.prev(n); }
      n = op.parent(n); if (n < 0 || n === this.#root || test(n, this.#show, this.#filter) === 1) return null;
    }
  }
  nextSibling() { return this.#sibling(true); } previousSibling() { return this.#sibling(false); }
  nextNode() {
    let n = this.#cur, r = 1;
    for (;;) {
      let c;
      while (r !== 2 && (c = op.first(n)) >= 0) { n = c; r = test(n, this.#show, this.#filter); if (r === 1) return this.#to(n); }
      let s = -1; for (let t = n; t >= 0 && t !== this.#root; t = op.parent(t)) { s = op.next(t); if (s >= 0) break; }
      if (s < 0) return null;
      n = s; r = test(n, this.#show, this.#filter); if (r === 1) return this.#to(n);
    }
  }
  previousNode() {
    let n = this.#cur;
    while (n !== this.#root) {
      let s = op.prev(n);
      while (s >= 0) { n = s; let r = test(n, this.#show, this.#filter), c; while (r !== 2 && (c = op.last(n)) >= 0) { n = c; r = test(n, this.#show, this.#filter); } if (r === 1) return this.#to(n); s = op.prev(n); }
      if (n === this.#root) return null; n = op.parent(n); if (n < 0) return null;
      if (test(n, this.#show, this.#filter) === 1) return this.#to(n);
    }
    return null;
  }
}
pub('TreeWalker', TreeWalker);
class NodeIterator {
  #root; #ref; #before = true; #show; #filter;
  constructor(root, show, filter) { if (!isNode(root)) throw illegal(); this.#root = this.#ref = idOf(root); this.#show = show; this.#filter = filter; }
  get root() { return wrap(this.#root); } get referenceNode() { return wrap(this.#ref); } get pointerBeforeReferenceNode() { return this.#before; } get whatToShow() { return this.#show; } get filter() { return this.#filter; }
  #step(next) {
    let n = this.#ref, before = this.#before;
    for (;;) {
      if (next) { if (before) before = false; else { let c = op.first(n); if (c < 0) for (let t = n; t >= 0 && t !== this.#root; t = op.parent(t)) { c = op.next(t); if (c >= 0) break; } if (c < 0) return null; n = c; } }
      else if (!before) before = true; else { if (n === this.#root) return null; let p = op.prev(n); if (p >= 0) { for (let c; (c = op.last(p)) >= 0;) p = c; n = p; } else n = op.parent(n); if (n < 0) return null; }
      if (test(n, this.#show, this.#filter) === 1) break;
    }
    this.#ref = n; this.#before = before; return wrap(n);
  }
  nextNode() { return this.#step(true); } previousNode() { return this.#step(false); } detach() { }
}
pub('NodeIterator', NodeIterator);
return { TreeWalker, NodeIterator };
});

// ---------------------------------------------------------------- Document
const createInfo = new Map(); // tag as given -> info
const cloneDocument = (doc, deep) => { const id = op.createFragment(); if (deep) for (const k of op.childIds(idOf(doc))) op.insert(id, op.clone(k, true), -1); return altDocument(id, doc.contentType); };
const altDocument = (id, type) => { const d = build(id, 9, null, type === 'text/html' ? HTMLDocument : XMLDocument); altDocs.set(id, d); docInfo.set(d, { type }); return d; };
const docInfo = new WeakMap();
// Name rules of the DOM standard: a letter starts a free form name; ':', '_' and non-ASCII start a strict one.
const validName = s => /^(?:[a-zA-Z][^\0\t\n\f\r \/>]*|[:_\u0080-\uffff][-.:\w\u0080-\uffff]*)$/.test(s);
const validQName = q => { const c = q.indexOf(':'); return c < 0 ? validName(q) : c > 0 && !/[\0\t\n\f\r \/>]/.test(q.slice(0, c)) && validName(q.slice(c + 1)); };
const childTag = (id, tag) => { for (let k = op.first(id); k >= 0; k = op.next(k)) if (op.nodeType(k) === 1 && (tag === null || op.local(k) === tag)) return k; return -1; };
const own = (doc, n) => { if (doc !== document) ownerDocs.set(n, doc); return n; };
const own_title = (t0) => { const root = idOf(t0); for (const t of op.byTag(root, 'title')) if (op.ns(t) === HTML_NS || t0.contentType !== 'text/html') return t; return -1; };
const own_coll = (t0, tag) => { const id = idOf(t0); return cached(t0, 'k ' + tag, () => op.byTag(id, tag)); };
class Document extends Node {
  constructor() { if (nextId === -1) { const id = op.createFragment(); nextId = id; nextType = 9; nextInfo = null; super(); while (W.length <= id) W.push(undefined); W[id] = this; altDocs.set(id, this); docInfo.set(this, { type: 'application/xml' }); } else super(); }
  createElement(tag, opt) {
    let x = createInfo.get(tag);
    if (x === undefined || x.cls !== (htmlInfo.get(x.local) || x).cls) { const s = String(tag); if (!/^[a-zA-Z_][^\s\/>\0]*$/.test(s)) throw domError('InvalidCharacterError', `Failed to execute 'createElement' on 'Document': The tag name provided ('${s}') is not a valid name.`); x = infoFor(s.toLowerCase()); createInfo.set(tag, x); }
    if ((x.dash || opt !== undefined && opt !== null) && i.ce?.active) { const el = i.ce.create(x.local, typeof opt === 'string' ? opt : opt?.is); if (el) return own(this, el); }
    if (far !== null && (x.dash || opt !== undefined && opt !== null)) { const id = far('create', x.local, typeof opt === 'string' ? opt : opt?.is); if (id >= 0) return own(this, wrap(id)); }
    const el = build(op.createElement(x.local), 1, x, x.cls);
    if (x.kind !== 0) { pending.add(idOf(el)); if (x.kind === 2) styleSeen = true; }
    return this === document ? el : own(this, el);
  }
  createElementNS(ns, q, opt) {
    q = String(q); ns = ns === null || ns === undefined ? '' : String(ns); const c = q.indexOf(':');
    if (!validQName(q)) throw domError('InvalidCharacterError', `Failed to execute 'createElementNS' on 'Document': The qualified name provided ('${q}') contains the invalid name-start character.`);
    if (ns === HTML_NS && c < 0) { if (q === q.toLowerCase()) return this.createElement(q, opt); }
    if (c > 0 && !ns) throw domError('NamespaceError', `Failed to execute 'createElementNS' on 'Document': The namespace URI provided ('') is not valid for the qualified name provided ('${q}').`);
    const x = infoForNS(ns, q, c < 0 ? q : q.slice(c + 1)); const el = build(op.createElementNS(ns, q), 1, x, x.cls);
    if (x.kind !== 0) pending.add(idOf(el)); return own(this, el);
  }
  createTextNode(s) { const n = build(op.createText(typeof s === 'string' ? s : String(s)), 3, null, Text); return this === document ? n : own(this, n); }
  createComment(s) { return own(this, build(op.createComment(String(s)), 8, null, Comment)); }
  createDocumentFragment() { const n = build(op.createFragment(), 11, null, DocumentFragment); return this === document ? n : own(this, n); }
  createProcessingInstruction(t, d) { t = String(t); d = String(d); if (!/^[:A-Z_a-z\u00c0-\uffff][-.:\w\u00b7-\uffff]*$/.test(t) || d.includes('?>')) throw domError('InvalidCharacterError', `Failed to execute 'createProcessingInstruction' on 'Document': The target or the data ('${t}', '${d}') is not valid.`); return own(this, build(op.createPI(t, d), 7, null, ProcessingInstruction)); }
  createCDATASection(s) { if (this.contentType === 'text/html') throw domError('NotSupportedError', "Failed to execute 'createCDATASection' on 'Document': This operation is not supported for HTML documents."); return own(this, build(op.createText(String(s)), 4, null, CDATASection)); }
  createAttribute(n) { return newAttr(null, attrName(n), null, ''); }
  createAttributeNS(ns, n) { attrName(n); return newAttr(null, String(n), ns || null, ''); }
  createEvent(kind) {
    const k = String(kind).toLowerCase(), map = { event: 'Event', events: 'Event', htmlevents: 'Event', svgevents: 'Event', uievents: 'UIEvent', mouseevents: 'MouseEvent', textevent: 'TextEvent', devicemotionevent: 'DeviceMotionEvent', deviceorientationevent: 'DeviceOrientationEvent', customevent: 'CustomEvent', uievent: 'UIEvent', mouseevent: 'MouseEvent', keyboardevent: 'KeyboardEvent', messageevent: 'MessageEvent', focusevent: 'FocusEvent', touchevent: 'TouchEvent', storageevent: 'StorageEvent', hashchangeevent: 'HashChangeEvent', compositionevent: 'CompositionEvent', dragevent: 'DragEvent', beforeunloadevent: 'BeforeUnloadEvent' }[k];
    if (!map || !globalThis[map]) throw domError('NotSupportedError', `Failed to execute 'createEvent' on 'Document': The provided event type ('${kind}') is invalid.`);
    const e = new globalThis[map](''); (rawEvents ??= new WeakSet()).add(e); return e;
  }
  createRange() { return i.createRange ? i.createRange(this) : new globalThis.Range(); }
  createTreeWalker(root, show = 0xffffffff, filter = null) { need(root, 'createTreeWalker'); return new (walkers().TreeWalker)(root, show === null ? 0xffffffff : show >>> 0, filter ?? null); }
  createNodeIterator(root, show = 0xffffffff, filter = null) { need(root, 'createNodeIterator'); return new (walkers().NodeIterator)(root, show === null ? 0xffffffff : show >>> 0, filter ?? null); }
  importNode(n, deep = false) { need(n, 'importNode'); if (typeOf(n) === 9) throw domError('NotSupportedError', "Failed to execute 'importNode' on 'Document': The node provided is a document, which may not be imported."); if (!isMine(n)) return own(this, copyIn(n, deep && typeof deep === 'object' ? !deep.selfOnly : deep)); return own(this, n.cloneNode(deep && typeof deep === 'object' ? !deep.selfOnly : deep)); }
  adoptNode(n) { need(n, 'adoptNode'); if (typeOf(n) === 9) throw domError('NotSupportedError', "Failed to execute 'adoptNode' on 'Document': The node provided is of type '#document', which may not be adopted."); if (typeOf(n) !== 2) { bring(n); i.remove(n); if (this === document) ownerDocs.delete(n); else ownerDocs.set(n, this); } return n; }
  getElementById(s) { const r = op.byId(idOf(this), String(s)); return r < 0 ? null : W[r] || make(r); }
  getElementsByName(n) { n = String(n); const id = idOf(this); let m = collections.get(this); if (!m) collections.set(this, m = new Map()); let c = m.get('m ' + n); if (!c) m.set('m ' + n, c = live(NodeList, { get: () => op.byTag(id, '*').filter(e => op.getAttr(e, 'name') === n), ver: 0, items: null, conv: wrap })); return c; }
  get documentElement() { return wrap(childTag(idOf(this), null)); }
  get doctype() { for (let k = op.first(idOf(this)); k >= 0; k = op.next(k)) if (op.nodeType(k) === 10) return wrap(k); return null; }
  get head() { const h = childTag(idOf(this), 'html'); return h < 0 ? null : wrap(childTag(h, 'head')); }
  get body() { const h = childTag(idOf(this), 'html'); if (h < 0) return null; const b = childTag(h, 'body'); return wrap(b < 0 ? childTag(h, 'frameset') : b); }
  set body(v) { const o = this.body; if (o) o.replaceWith(v); else this.documentElement.appendChild(v); }
  get title() { const t = own_title(this); return t < 0 ? '' : op.textContent(t).replace(/[\t\n\f\r ]+/g, ' ').trim(); }
  set title(v) { let t = own_title(this); if (t < 0) { const h = this.head; if (!h) return; const e = this.createElement('title'); h.appendChild(e); t = idOf(e); } wrap(t).textContent = v; }
  get defaultView() { return this === document ? globalThis : null; }
  get implementation() { let m = impls.get(this); if (!m) { impls.set(this, m = Object.create(DOMImplementation.prototype)); impls.set(m, this); } return m; }
  get URL() { return this === document ? page.url : docInfo.get(this)?.url ?? page.url; }
  get documentURI() { return this.URL; }
  get baseURI() { const b = op.query(idOf(this) === 0 ? 0 : idOf(this), 'base[href]'); const own = this === document && page.base && page.url.startsWith('about:') ? page.base : this.URL; if (b < 0 || !op.cspAllows(5, b, '')) return own; const u = op.urlParse(op.getAttr(b, 'href'), own); return u ? u[0] : own; }
  get referrer() { return this === document ? page.referrer : ''; }
  get domain() { return this === document ? op.urlParse(page.url)?.[5] ?? '' : ''; }
  set domain(v) { }
  get location() { return this === document ? globalThis.location : null; }
  set location(v) { if (this === document) globalThis.location.href = v; }
  get cookie() { return this === document ? op.cookieGet() : ''; }
  set cookie(v) { if (this === document) op.cookieSet(String(v)); }
  get readyState() { return this === document ? page.readyState : 'complete'; }
  get currentScript() { return this === document ? wrap(page.currentScript) : null; }
  get contentType() { return docInfo.get(this)?.type ?? page.contentType; }
  get characterSet() { return page.charset; } get charset() { return page.charset; } get inputEncoding() { return page.charset; }
  get compatMode() { return this.doctype || this.contentType !== 'text/html' ? 'CSS1Compat' : 'BackCompat'; }
  get hidden() { return this !== document; }
  get visibilityState() { return this === document ? 'visible' : 'hidden'; }
  get webkitHidden() { return this.hidden; } get webkitVisibilityState() { return this.visibilityState; }
  hasFocus() { return this === document && i.emulated?.focus !== false; }
  get prerendering() { return false; } get wasDiscarded() { return false; }
  get lastModified() { const d = new Date(op.wall()), p = n => String(n).padStart(2, '0'); return `${p(d.getMonth() + 1)}/${p(d.getDate())}/${d.getFullYear()} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`; }
  get dir() { return this.documentElement?.getAttribute('dir') ?? ''; } set dir(v) { this.documentElement?.setAttribute('dir', v); }
  get designMode() { return 'off'; } set designMode(v) { }
  get activeElement() { const a = page.active; if (this !== document) return this.body; if (a >= 0 && op.isConnected(a)) { let r = rootOf(a), n = a; for (let h; anyShadow && (h = op.shadowHost(r)) >= 0;) { n = h; r = rootOf(h); } return wrap(n); } return this.body ?? this.documentElement; }
  get scrollingElement() { return this.compatMode === 'BackCompat' ? this.body : this.documentElement; }
  get fullscreenElement() { return null; } get fullscreenEnabled() { return false; } get pointerLockElement() { return null; } get pictureInPictureElement() { return null; } get pictureInPictureEnabled() { return false; }
  exitFullscreen() { return Promise.reject(new TypeError("Failed to execute 'exitFullscreen' on 'Document': Document not active")); }
  get forms() { return own_coll(this, 'form'); }
  get images() { return own_coll(this, 'img'); }
  get scripts() { return own_coll(this, 'script'); }
  get embeds() { return own_coll(this, 'embed'); } get plugins() { return own_coll(this, 'embed'); }
  get links() { const id = idOf(this); return cached(this, 'k links', () => op.queryAll(id, 'a[href],area[href]')); }
  get anchors() { const id = idOf(this); return cached(this, 'k anchors', () => op.queryAll(id, 'a[name]')); }
  get applets() { return cached(this, 'k applets', () => []); }
  get all() { const id = idOf(this); return cached(this, 'k all', () => op.byTag(id, '*')); }
  get styleSheets() { return i.styleSheetsOf ? i.styleSheetsOf(this) : nodeList([]); }
  get adoptedStyleSheets() { let d = docInfo.get(this); if (!d) docInfo.set(this, d = {}); return d.sheets ??= []; }
  set adoptedStyleSheets(v) { let d = docInfo.get(this); if (!d) docInfo.set(this, d = {}); d.sheets = [...v]; i.adoptedChanged?.(this); }
  get fonts() { return i.fonts ? i.fonts() : defaultFonts(); }
  elementFromPoint(x, y) { return pointHits(this, x, y)[0] ?? null; }
  elementsFromPoint(x, y) { return pointHits(this, x, y, true); }
  getSelection() { return globalThis.getSelection?.() ?? null; }
  execCommand() { return false; } queryCommandSupported() { return false; } queryCommandEnabled() { return false; } queryCommandState() { return false; } queryCommandValue() { return ''; }
  open() { if (far !== null && this === document) { far('docOpen'); return this; } if (this === document && page.readyState === 'loading') return this; for (const k of op.childIds(idOf(this))) removeId(idOf(this), k); page.opened = true; page.buffer = ''; return this; }
  write(...s) {
    s = s.map(String).join('');
    if (far !== null && this === document) { far('docWrite', s); return; }
    if (this === document && page.readyState === 'loading') { version++; op.docWrite(s); version++; return; }
    if (this === document && page.currentScript >= 0 && !page.opened) { const sc = page.currentScript, p = op.parent(sc); if (p >= 0) { const f = op.parseFragment(p, s); track(f, true); insertId(p, f, 11, op.next(sc)); } return; }
    if (!page.opened) this.open();
    page.buffer += s; if (page.writeTimer) return; page.writeTimer = true; op.microtask(() => { page.writeTimer = false; if (page.opened) this.close(); });
  }
  writeln(...s) { this.write(...s, '\n'); }
  close() {
    if (far !== null && this === document) { far('docClose'); return; }
    if (!page.opened) return; page.opened = false; const id = idOf(this), html = page.buffer; page.buffer = '';
    const f = op.parseDocument(html); track(f, true); insertId(id, f, 11, -1);
  }
}
mixin(Document, ParentNode); mixin(Document, ByTag);
defineHandlers(Document.prototype, [...GLOBAL_HANDLERS, 'readystatechange', 'visibilitychange', 'fullscreenchange', 'fullscreenerror', 'pointerlockchange', 'pointerlockerror', 'freeze', 'resume', 'prerenderingchange', 'beforecopy', 'beforecut', 'beforepaste', 'search'], sharedHandlers);
expose('Document', Document);
class HTMLDocument extends Document { constructor() { if (nextId === -1) throw illegal(); super(); } }
expose('HTMLDocument', HTMLDocument);
class XMLDocument extends Document { constructor() { if (nextId === -1) throw illegal(); super(); } }
expose('XMLDocument', XMLDocument);
let fontSet = null;
const defaultFonts = () => fontSet ??= Object.assign(new EventTarget(), { ready: Promise.resolve(), status: 'loaded', size: 0, check: () => true, load: () => Promise.resolve([]), add() { return this; }, delete: () => false, clear() { }, has: () => false, forEach() { }, [Symbol.iterator]: () => [][Symbol.iterator]() });
const impls = new WeakMap();
class DOMImplementation {
  constructor() { throw illegal(); }
  hasFeature() { return true; }
  createHTMLDocument(title) { const d = altDocument(op.parseDocument('<!DOCTYPE html><html><head></head><body></body></html>'), 'text/html'); docInfo.get(d).url = 'about:blank'; if (title !== undefined) d.title = String(title); return d; }
  createDocument(ns, q, dt = null) { const d = altDocument(op.createFragment(), ns === HTML_NS ? 'application/xhtml+xml' : ns === SVG_NS ? 'image/svg+xml' : 'application/xml'); docInfo.get(d).url = 'about:blank'; if (dt) d.appendChild(dt); if (q) d.appendChild(d.createElementNS(ns, q)); return d; }
  createDocumentType(q, p, s) { const n = build(op.createDoctype(String(q), String(p), String(s)), 10, null, DocumentType); doctypeIds.set(n, [String(p), String(s)]); return own(impls.get(this) ?? document, n); }
}
expose('DOMImplementation', DOMImplementation);

// ---------------------------------------------------------------- DOMParser, XMLSerializer
const ENT = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
const parseXML = src => { // returns a fragment id, throws a string on malformed input
  const root = op.createFragment(), stack = [{ id: root, name: '', ns: { '': '', xml: XML_NS, xmlns: XMLNS_NS } }]; let k = 0, seen = false;
  const text = s => s.replace(/&(#x[0-9a-fA-F]+|#\d+|\w+);?/g, (m, e) => { if (!m.endsWith(';')) throw 'EntityRef: expecting \';\''; if (e[0] === '#') return String.fromCodePoint(e[1] === 'x' ? parseInt(e.slice(2), 16) : +e.slice(1)); if (!(e in ENT)) throw `Entity '${e}' not defined`; return ENT[e]; });
  const top = () => stack[stack.length - 1];
  const until = (s, from) => { const e = src.indexOf(s, from); if (e < 0) throw 'Premature end of data'; return e; };
  if (src.charCodeAt(0) === 0xfeff) k = 1;
  const TAG = /<([^\s\/>=]+)((?:\s+[^\s=\/>]+\s*=\s*(?:"[^"<]*"|'[^'<]*'))*)\s*(\/?)>/y, ATTR = /([^\s=]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  while (k < src.length) {
    const lt = src.indexOf('<', k), raw = src.slice(k, lt < 0 ? src.length : lt);
    if (raw) { if (stack.length > 1) op.insert(top().id, op.createText(text(raw.replace(/\r\n?/g, '\n'))), -1); else if (raw.trim()) throw seen ? 'Extra content at the end of the document' : "Start tag expected, '<' not found"; }
    if (lt < 0) break; k = lt;
    if (src.startsWith('<!--', k)) { const e = until('-->', k + 4); op.insert(top().id, op.createComment(src.slice(k + 4, e)), -1); k = e + 3; }
    else if (src.startsWith('<![CDATA[', k)) { const e = until(']]>', k); op.insert(top().id, op.createText(src.slice(k + 9, e)), -1); k = e + 3; }
    else if (src.startsWith('<?', k)) { const e = until('?>', k), m = /^(\S+)\s*([^]*)$/.exec(src.slice(k + 2, e)); if (m && m[1].toLowerCase() !== 'xml') op.insert(top().id, op.createPI(m[1], m[2]), -1); k = e + 2; }
    else if (src.startsWith('<!DOCTYPE', k)) { let e = until('>', k); const b = src.indexOf('[', k); if (b >= 0 && b < e) e = until('>', until(']', b)); const m = /^<!DOCTYPE\s+([^\s>\[]+)(?:\s+PUBLIC\s+["']([^"']*)["']\s*["']([^"']*)["']|\s+SYSTEM\s+["']([^"']*)["'])?/.exec(src.slice(k, e + 1)); if (m) op.insert(root, op.createDoctype(m[1], m[2] ?? '', m[3] ?? m[4] ?? ''), -1); k = e + 1; }
    else if (src[k + 1] === '/') { const e = until('>', k), n = src.slice(k + 2, e).trim(); if (stack.length < 2 || top().name !== n) throw `Opening and ending tag mismatch: ${top().name} and ${n}`; stack.pop(); k = e + 1; }
    else {
      TAG.lastIndex = k; const m = TAG.exec(src); if (!m) throw 'StartTag: invalid element name or attributes';
      if (stack.length === 1 && seen) throw 'Extra content at the end of the document'; seen = true;
      let ns = top().ns; const at = []; for (const a of m[2].matchAll(ATTR)) { const v = text(a[2] ?? a[3]); if (at.some(x => x[0] === a[1])) throw `Attribute ${a[1]} redefined`; at.push([a[1], v]); if (a[1] === 'xmlns') ns = { ...ns, '': v }; else if (a[1].startsWith('xmlns:')) ns = { ...ns, [a[1].slice(6)]: v }; }
      const c = m[1].indexOf(':'), pre = c > 0 ? m[1].slice(0, c) : ''; if (!(pre in ns)) throw `Namespace prefix ${pre} on ${m[1].slice(c + 1)} is not defined`;
      const id = op.createElementNS(ns[pre], m[1]);
      for (const [n, v] of at) { const q = n.indexOf(':'), p = q > 0 ? n.slice(0, q) : ''; op.setAttrNS(id, n === 'xmlns' ? XMLNS_NS : p ? ns[p] ?? null : null, n, v); }
      op.insert(top().id, id, -1); k += m[0].length; if (!m[3]) stack.push({ id, name: m[1], ns });
    }
  }
  if (stack.length > 1) throw `Premature end of data in tag ${top().name}`;
  if (!seen) throw 'Document is empty';
  return root;
};
i.parseXML = (src, type = 'application/xml') => {
  let id; try { id = parseXML(src); } catch (e) {
    if (typeof e !== 'string') throw e;
    id = op.createFragment(); const h = op.createElementNS(HTML_NS, 'html'), b = op.createElementNS(HTML_NS, 'body'), p = op.createElementNS(HTML_NS, 'parsererror');
    op.insert(p, op.createText('This page contains the following errors: ' + e), -1); op.insert(b, p, -1); op.insert(h, b, -1); op.insert(id, h, -1);
  }
  return altDocument(id, type);
};
i.parseHTMLDocument = src => altDocument(op.parseDocument(src), 'text/html');
expose('DOMParser', class DOMParser {
  parseFromString(src, type) {
    src = String(src);
    if (type === 'text/html') return i.parseHTMLDocument(src);
    if (!['text/xml', 'application/xml', 'application/xhtml+xml', 'image/svg+xml'].includes(type)) throw new TypeError(`Failed to execute 'parseFromString' on 'DOMParser': The provided value '${type}' is not a valid enum value of type SupportedType.`);
    return i.parseXML(src, type);
  }
});
const escText = s => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/\u00a0/g, '&#xa0;');
const escAttr = s => escText(s).replace(/"/g, '&quot;').replace(/\t/g, '&#9;').replace(/\n/g, '&#xA;').replace(/\r/g, '&#xD;');
const toXML = (id, ns) => {
  const out = [], todo = [id, ns]; // node and its namespaces, or a finished end tag and null
  while (todo.length) { const n = todo.pop(), x = todo.pop(); out.push(n === null ? x : nodeXML(x, n, todo)); }
  return out.join('');
};
const nodeXML = (id, ns, todo) => {
  switch (op.nodeType(id)) {
    case 3: return escText(op.data(id));
    case 8: return `<!--${op.data(id)}-->`;
    case 7: return `<?${op.name(id)} ${op.data(id)}?>`;
    case 10: { const w = wrap(id); return `<!DOCTYPE ${w.name}${w.publicId ? ` PUBLIC "${w.publicId}" "${w.systemId}"` : w.systemId ? ` SYSTEM "${w.systemId}"` : ''}>`; }
    case 1: {
      const n = op.name(id), my = op.ns(id), pre = op.prefix(id), a = op.attrs(id); let s = '<' + n, inner = ns;
      const has = x => { for (let k = 0; k < a.length; k += 3) if (a[k] === x) return true; return false; };
      if (pre) { if (!has('xmlns:' + pre) && !ns.includes(` ${pre}=${my} `)) { s += ` xmlns:${pre}="${escAttr(my)}"`; inner += ` ${pre}=${my} `; } }
      else { if (!has('xmlns') && my !== ns.split('\n')[0]) s += ` xmlns="${escAttr(my)}"`; inner = my + '\n' + ns.split('\n').slice(1).join('\n'); }
      for (let k = 0; k < a.length; k += 3) { s += ` ${a[k]}="${escAttr(a[k + 2])}"`; if (a[k].startsWith('xmlns:')) inner += ` ${a[k].slice(6)}=${a[k + 2]} `; else if (a[k].startsWith('xlink:') && !has('xmlns:xlink') && !inner.includes(' xlink=')) { s += ` xmlns:xlink="${XLINK_NS}"`; inner += ` xlink=${XLINK_NS} `; } }
      const t = op.template(id), kids = op.childIds(t >= 0 ? t : id);
      if (!kids.length) return my === HTML_NS && !/^(area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/.test(op.local(id)) ? `${s}></${n}>` : my === HTML_NS ? s + ' />' : s + '/>';
      todo.push(`</${n}>`, null); for (let k = kids.length; k--;) todo.push(kids[k], inner); return s + '>';
    }
    default: { const kids = op.childIds(id); for (let k = kids.length; k--;) todo.push(kids[k], ns); return ''; }
  }
};
expose('XMLSerializer', class XMLSerializer { serializeToString(n) { if (!isNode(n)) throw new TypeError("Failed to execute 'serializeToString' on 'XMLSerializer': parameter 1 is not of type 'Node'."); return typeOf(n) === 2 ? escAttr(n.value) : toXML(idOf(n), '\n'); } });

// ---------------------------------------------------------------- XPath 1.0
const xpMixin = () => ({
  createExpression(src, resolver = null) { const { XP, XPathExpression, xpExprs } = xpath(), e = Object.create(XPathExpression.prototype); xpExprs.set(e, XP.compile(String(src), resolver)); return e; },
  createNSResolver(n) { return n; },
  evaluate(src, ctx, resolver = null, type = 0) { const { XP, xpRun } = xpath(); return xpRun(XP.compile(String(src), resolver), ctx, type); },
});
const xpath = i.lib('XPathResult XPathExpression XPathEvaluator', () => {
const XP = (() => {
  const TOK = /\s*(?:(\d+(?:\.\d*)?|\.\d+)|("[^"]*"|'[^']*')|(\.\.|::|\/\/|!=|<=|>=|[.\/@()\[\],|+\-=<>*$])|([A-Za-z_\u0080-\uffff][\w.\-\u0080-\uffff]*(?::(?!:)(?:[A-Za-z_\u0080-\uffff][\w.\-\u0080-\uffff]*|\*))?))/y;
  const bad = s => domError('SyntaxError', `Failed to execute 'evaluate' on 'Document': The string '${s}' is not a valid XPath expression.`);
  const lex = src => { const out = []; TOK.lastIndex = 0; let k = 0; while (/\S/.test(src.slice(k))) { TOK.lastIndex = k; const m = TOK.exec(src); if (!m) throw bad(src); k = TOK.lastIndex; const prev = out[out.length - 1], op2 = prev && !(prev.t === 'op' || prev.t === 's' && /^(::|\/\/|[\/@(\[,|+\-=<>]|!=|<=|>=)$/.test(prev.v)); if (m[1] !== undefined) out.push({ t: 'n', v: +m[1] }); else if (m[2] !== undefined) out.push({ t: 'l', v: m[2].slice(1, -1) }); else if (m[3] !== undefined) out.push(m[3] === '*' && op2 ? { t: 'op', v: '*' } : { t: 's', v: m[3] }); else out.push(op2 && /^(and|or|div|mod)$/.test(m[4]) ? { t: 'op', v: m[4] } : { t: 'w', v: m[4] }); } return out; };
  const AXES = new Set(['ancestor', 'ancestor-or-self', 'attribute', 'child', 'descendant', 'descendant-or-self', 'following', 'following-sibling', 'namespace', 'parent', 'preceding', 'preceding-sibling', 'self']);
  const type = n => typeof n === 'number' ? op.nodeType(n) : 2;
  const str = n => typeof n === 'number' ? op.textContent(n) : n.v; // attributes are {el, n, v}
  const kids = n => typeof n === 'number' ? op.childIds(n) : [];
  const par = n => typeof n === 'number' ? op.parent(n) : n.el;
  const desc = (n, out) => { if (typeof n === 'number') for (let k = op.first(n); k >= 0;) { out.push(k); const f = op.first(k); k = f >= 0 ? f : after(k, n); } return out; };
  const axis = (a, n) => {
    const o = [];
    switch (a) {
      case 'self': return [n]; case 'child': return kids(n); case 'parent': { const p = par(n); return p < 0 ? [] : [p]; }
      case 'descendant': return desc(n, o); case 'descendant-or-self': return desc(n, [n]);
      case 'ancestor-or-self': o.push(n); case 'ancestor': for (let p = par(n); p >= 0; p = op.parent(p)) o.push(p); return o;
      case 'attribute': { if (type(n) !== 1) return o; const t = op.attrs(n); for (let k = 0; k < t.length; k += 3) o.push(attrOf(n, t[k], t[k + 2])); return o; }
      case 'following-sibling': if (type(n) !== 2) for (let s = op.next(n); s >= 0; s = op.next(s)) o.push(s); return o;
      case 'preceding-sibling': if (type(n) !== 2) for (let s = op.prev(n); s >= 0; s = op.prev(s)) o.push(s); return o;
      case 'following': for (let p = type(n) === 2 ? n.el : n; p >= 0; p = op.parent(p)) for (let s = op.next(p); s >= 0; s = op.next(s)) { o.push(s); desc(s, o); } return o;
      case 'preceding': for (let p = type(n) === 2 ? n.el : n; p >= 0; p = op.parent(p)) for (let s = op.prev(p); s >= 0; s = op.prev(s)) { const d = desc(s, [s]); o.push(...d.reverse()); } return o;
      default: return o;
    }
  };
  let attrCache = new Map();
  const attrOf = (el, n, v) => { const k = el + ' ' + n; let a = attrCache.get(k); if (!a) attrCache.set(k, a = { el, n, v }); return a; };
  // Many nodes of one tree: collect them on one walk instead of comparing their ways to the root.
  const byWalk = set => {
    if (!set.every(n => typeof n === 'number')) return null;
    const left = new Set(set), root = rootOf(set[0]), r = []; if (left.delete(root)) r.push(root);
    for (let n = op.first(root); n >= 0 && left.size;) { if (left.delete(n)) r.push(n); const f = op.first(n); n = f >= 0 ? f : after(n, root); }
    return left.size ? null : r;
  };
  const order = set => { // document order
    if (set.length < 2) return set;
    if (set.length > 32) { const r = byWalk(set); if (r) return r; }
    const key = n => { const p = []; if (typeof n !== 'number') { p.push(-1); n = n.el; } for (let q; (q = op.parent(n)) >= 0; n = q) p.push(index(q, n)); return p.reverse(); }, memo = new Map();
    const index = (q, n) => { let m = memo.get(q); if (!m) { memo.set(q, m = new Map()); op.childIds(q).forEach((c, k) => m.set(c, k)); } return m.get(n); };
    return set.map(n => [key(n), n]).sort(([a], [b]) => { for (let k = 0; ; k++) { if (k >= a.length || k >= b.length) return a.length - b.length; if (a[k] !== b[k]) return a[k] - b[k]; } }).map(x => x[1]);
  };
  const S = v => Array.isArray(v) ? v.length ? str(v[0]) : '' : typeof v === 'number' ? Object.is(v, -0) ? '0' : String(v) : String(v);
  const Nm = v => typeof v === 'number' ? v : typeof v === 'boolean' ? +v : (v = S(v).trim(), /^-?(\d+(\.\d*)?|\.\d+)$/.test(v) ? +v : NaN);
  const B = v => Array.isArray(v) ? v.length > 0 : typeof v === 'number' ? v !== 0 && v === v : !!v;
  const cmp = (o, a, b) => {
    const f = { '=': (x, y) => x === y, '!=': (x, y) => x !== y, '<': (x, y) => x < y, '>': (x, y) => x > y, '<=': (x, y) => x <= y, '>=': (x, y) => x >= y }[o], eq = o === '=' || o === '!=';
    const A = Array.isArray(a), C = Array.isArray(b);
    if (A && C) { const y = b.map(n => eq ? str(n) : Nm(str(n))); return a.some(n => { const x = eq ? str(n) : Nm(str(n)); return y.some(z => f(x, z)); }); }
    if (A || C) { const other = A ? b : a; if (typeof other === 'boolean') return f(A ? B(a) : a, C ? B(b) : b); return (A ? a : b).some(n => { const s = eq && typeof other === 'string' ? str(n) : Nm(str(n)), o2 = eq && typeof other === 'string' ? other : Nm(other); return A ? f(s, o2) : f(o2, s); }); }
    if (!eq) return f(Nm(a), Nm(b)); if (typeof a === 'boolean' || typeof b === 'boolean') return f(B(a), B(b)); if (typeof a === 'number' || typeof b === 'number') return f(Nm(a), Nm(b)); return f(S(a), S(b));
  };
  const nameOf = n => typeof n === 'number' ? op.name(n) : n.n, first = (a, c) => a.length ? a[0](c)[0] : c.n;
  const F = {
    last: (a, c) => c.size, position: (a, c) => c.pos, count: (a, c) => a[0](c).length, id: (a, c) => { const v = a[0](c), l = (Array.isArray(v) ? v.map(str).join(' ') : S(v)).split(/\s+/).filter(Boolean); return order([...new Set(l.map(x => op.byId(0, x)).filter(x => x >= 0))]); },
    'local-name': (a, c) => { const n = first(a, c); return n === undefined || type(n) > 2 ? '' : nameOf(n).replace(/^.*:/, ''); }, name: (a, c) => { const n = first(a, c); return n === undefined || type(n) > 2 ? '' : nameOf(n); }, 'namespace-uri': (a, c) => { const n = first(a, c); return typeof n === 'number' && type(n) === 1 ? op.ns(n) || '' : ''; },
    string: (a, c) => a.length ? S(a[0](c)) : str(c.n), concat: (a, c) => a.map(x => S(x(c))).join(''), 'starts-with': (a, c) => S(a[0](c)).startsWith(S(a[1](c))), contains: (a, c) => S(a[0](c)).includes(S(a[1](c))),
    'substring-before': (a, c) => { const s = S(a[0](c)), k = s.indexOf(S(a[1](c))); return k < 0 ? '' : s.slice(0, k); }, 'substring-after': (a, c) => { const s = S(a[0](c)), t = S(a[1](c)), k = s.indexOf(t); return k < 0 ? '' : s.slice(k + t.length); },
    substring: (a, c) => { const s = [...S(a[0](c))], r = x => Math.floor(x + 0.5), b = r(Nm(a[1](c))), e = a[2] ? b + r(Nm(a[2](c))) : Infinity; return s.filter((_, k) => k + 1 >= b && k + 1 < e).join(''); }, 'string-length': (a, c) => [...(a.length ? S(a[0](c)) : str(c.n))].length, 'normalize-space': (a, c) => (a.length ? S(a[0](c)) : str(c.n)).replace(/[ \t\r\n]+/g, ' ').replace(/^ | $/g, ''),
    translate: (a, c) => { const f = [...S(a[1](c))], t = [...S(a[2](c))]; return [...S(a[0](c))].map(x => { const k = f.indexOf(x); return k < 0 ? x : t[k] ?? ''; }).join(''); },
    boolean: (a, c) => B(a[0](c)), not: (a, c) => !B(a[0](c)), true: () => true, false: () => false, lang: (a, c) => { const l = S(a[0](c)).toLowerCase(); for (let n = typeof c.n === 'number' ? c.n : c.n.el; n >= 0; n = op.parent(n)) { const v = type(n) === 1 ? op.getAttr(n, 'xml:lang') ?? op.getAttr(n, 'lang') : null; if (v !== null) { const w = v.toLowerCase(); return w === l || w.startsWith(l + '-'); } } return false; },
    number: (a, c) => a.length ? Nm(a[0](c)) : Nm(str(c.n)), sum: (a, c) => a[0](c).reduce((t, n) => t + Nm(str(n)), 0), floor: (a, c) => Math.floor(Nm(a[0](c))), ceiling: (a, c) => Math.ceil(Nm(a[0](c))), round: (a, c) => Math.floor(Nm(a[0](c)) + 0.5),
  };
  const compile = (src, resolver) => {
    const t = lex(src); let k = 0; if (!t.length) throw bad(src);
    const is = (v, d = 0) => t[k + d] !== undefined && t[k + d].t !== 'l' && t[k + d].t !== 'n' && t[k + d].v === v, eat = v => { if (!is(v)) throw bad(src); k++; };
    const opAt = l => t[k] && (t[k].t === 'op' || t[k].t === 's') && l.includes(t[k].v);
    const chain = (next, ops, f) => () => { let a = next(); while (opAt(ops)) { const o = t[k++].v, x = a, y = next(); a = f(o, x, y); } return a; };
    const nsOf = p => { const u = resolver ? typeof resolver === 'function' ? resolver(p) : resolver.lookupNamespaceURI(p) : null; if (!u) throw domError('NamespaceError', `Failed to execute 'evaluate' on 'Document': The string '${src}' contains unresolvable namespaces.`); return u; };
    const steps = () => {
      const out = [];
      for (;;) {
        let a = 'child', tst = null; const preds = [];
        if (is('.')) { k++; a = 'self'; } else if (is('..')) { k++; a = 'parent'; }
        else {
          if (is('@')) { k++; a = 'attribute'; } else if (is('::', 1)) { a = t[k].v; if (!AXES.has(a)) throw bad(src); k += 2; }
          const w = t[k]; if (!w || w.t !== 'w' && w.v !== '*' || w.t === 'l') throw bad(src); k++; const main = a === 'attribute' ? 2 : 1;
          if (w.t === 'w' && is('(') && /^(node|text|comment|processing-instruction)$/.test(w.v)) { eat('('); let arg = null; if (t[k] && t[k].t === 'l') arg = t[k++].v; eat(')'); const ty = { text: 3, comment: 8, 'processing-instruction': 7 }[w.v]; tst = w.v === 'node' ? null : n => type(n) === ty && (arg === null || op.name(n) === arg); }
          else if (w.v === '*') tst = n => type(n) === main;
          else { const c = w.v.indexOf(':'); if (c < 0) { const low = w.v.toLowerCase(); tst = main === 2 ? n => n.n === w.v || n.n === low : n => type(n) === 1 && (op.ns(n) === HTML_NS ? op.local(n) === low : !op.ns(n) && op.local(n) === w.v); } else { const u = nsOf(w.v.slice(0, c)), l = w.v.slice(c + 1); tst = main === 2 ? n => n.n === w.v : n => type(n) === 1 && op.ns(n) === u && (l === '*' || op.local(n) === l); } }
        }
        while (is('[')) { k++; const e = or(); eat(']'); preds.push(e); }
        const rev = a.startsWith('ancestor') || a.startsWith('preceding');
        out.push(set => { const seen = new Set(); for (const n of set) { let l = axis(a, n); if (tst) l = l.filter(tst); for (const p of preds) l = filter(l, p); for (const x of l) seen.add(x); } const r = [...seen]; return set.length > 1 || rev ? order(r) : r; });
        if (is('//')) { k++; out.push(allBelow); } else if (is('/')) k++; else return out;
      }
    };
    const allBelow = set => { const s = new Set(); for (const n of set) if (!s.has(n)) for (const x of desc(n, [n])) s.add(x); return [...s]; };
    const filter = (l, p) => l.filter((n, x) => { const v = p({ n, pos: x + 1, size: l.length }); return typeof v === 'number' ? v === x + 1 : B(v); });
    const run = (set, st) => { for (const f of st) set = f(set); return set; };
    const startsStep = () => { const w = t[k]; return w !== undefined && (w.t === 'w' || w.t === 's' && ['.', '..', '@', '*'].includes(w.v)); };
    const path = () => {
      const w = t[k]; if (!w) throw bad(src);
      if (is('/') || is('//')) { const deep = is('//'); k++; const st = deep || startsStep() ? steps() : []; return c => { let r = typeof c.n === 'number' ? c.n : c.n.el; r = rootOf(r); return run(deep ? allBelow([r]) : [r], st); }; }
      let base = null;
      if (w.t === 'n' || w.t === 'l') { k++; base = () => w.v; } else if (is('(')) { k++; base = or(); eat(')'); }
      else if (w.t === 'w' && is('(', 1) && !/^(node|text|comment|processing-instruction)$/.test(w.v)) { const f = F[w.v]; if (!f) throw bad(src); k += 2; const args = []; if (!is(')')) for (;;) { args.push(or()); if (is(',')) k++; else break; } eat(')'); base = c => f(args, c); }
      if (!base) { if (!startsStep()) throw bad(src); const st = steps(); return c => run([c.n], st); }
      const preds = []; while (is('[')) { k++; preds.push(or()); eat(']'); }
      let st = null; if (is('//')) { k++; st = [allBelow, ...steps()]; } else if (is('/')) { k++; st = steps(); }
      if (!preds.length && !st) return base;
      return c => { let l = base(c); if (!Array.isArray(l)) throw bad(src); for (const p of preds) l = filter(l, p); return st ? run(l, st) : l; };
    };
    const union = chain(path, ['|'], (o, a, b) => c => order([...new Set([...a(c), ...b(c)])]));
    const unary = () => { let neg = 0; while (is('-')) { k++; neg++; } const e = union(); return neg ? c => neg % 2 ? -Nm(e(c)) : Nm(e(c)) : e; };
    const mul = chain(unary, ['*', 'div', 'mod'], (o, a, b) => c => { const x = Nm(a(c)), y = Nm(b(c)); return o === '*' ? x * y : o === 'div' ? x / y : x % y; });
    const add = chain(mul, ['+', '-'], (o, a, b) => c => o === '+' ? Nm(a(c)) + Nm(b(c)) : Nm(a(c)) - Nm(b(c)));
    const rel = chain(add, ['<', '>', '<=', '>='], (o, a, b) => c => cmp(o, a(c), b(c))), eq = chain(rel, ['=', '!='], (o, a, b) => c => cmp(o, a(c), b(c)));
    const and = chain(eq, ['and'], (o, a, b) => c => B(a(c)) && B(b(c))), or = chain(and, ['or'], (o, a, b) => c => B(a(c)) || B(b(c)));
    const e = or(); if (k < t.length) throw bad(src); return e;
  };
  return { compile, S, Nm, B, reset: () => { attrCache = new Map(); }, node: n => typeof n === 'number' ? wrap(n) : wrap(n.el).getAttributeNode(n.n) };
})();
const resultState = new WeakMap();
const resultOf = (r, ok, what) => { const s = resultState.get(r); if (!ok.includes(s.type)) throw new TypeError(`Failed to ${what} on 'XPathResult': The result type is not compatible.`); return s; };
class XPathResult {
  constructor() { throw illegal(); }
  get resultType() { return resultState.get(this).type; }
  get numberValue() { return resultOf(this, [1], "read the 'numberValue' property").v; }
  get stringValue() { return resultOf(this, [2], "read the 'stringValue' property").v; }
  get booleanValue() { return resultOf(this, [3], "read the 'booleanValue' property").v; }
  get singleNodeValue() { const v = resultOf(this, [8, 9], "read the 'singleNodeValue' property").v; return v.length ? XP.node(v[0]) : null; }
  get snapshotLength() { return resultOf(this, [6, 7], "read the 'snapshotLength' property").v.length; }
  get invalidIteratorState() { const s = resultState.get(this); return (s.type === 4 || s.type === 5) && s.ver !== version; }
  iterateNext() { const s = resultOf(this, [4, 5], "execute 'iterateNext'"); if (s.ver !== version) throw domError('InvalidStateError', "Failed to execute 'iterateNext' on 'XPathResult': The document has mutated since the result was returned."); return s.at < s.v.length ? XP.node(s.v[s.at++]) : null; }
  snapshotItem(n) { const v = resultOf(this, [6, 7], "execute 'snapshotItem'").v; n >>>= 0; return n < v.length ? XP.node(v[n]) : null; }
}
constants(XPathResult, { ANY_TYPE: 0, NUMBER_TYPE: 1, STRING_TYPE: 2, BOOLEAN_TYPE: 3, UNORDERED_NODE_ITERATOR_TYPE: 4, ORDERED_NODE_ITERATOR_TYPE: 5, UNORDERED_NODE_SNAPSHOT_TYPE: 6, ORDERED_NODE_SNAPSHOT_TYPE: 7, ANY_UNORDERED_NODE_TYPE: 8, FIRST_ORDERED_NODE_TYPE: 9 });
pub('XPathResult', XPathResult);
const xpRun = (f, ctx, type) => {
  need(ctx, 'evaluate'); XP.reset(); let v = f({ n: idOf(ctx), pos: 1, size: 1 }); type = type >>> 0;
  if (type === 0) type = Array.isArray(v) ? 4 : typeof v === 'number' ? 1 : typeof v === 'string' ? 2 : 3;
  if (type > 3 && !Array.isArray(v)) throw new TypeError("Failed to execute 'evaluate' on 'Document': The result is not a node set, and therefore cannot be converted to the desired type.");
  v = type === 1 ? XP.Nm(v) : type === 2 ? XP.S(v) : type === 3 ? XP.B(v) : v;
  const r = Object.create(XPathResult.prototype); resultState.set(r, { type, v, at: 0, ver: version }); return r;
};
const xpExprs = new WeakMap();
class XPathExpression { constructor() { throw illegal(); } evaluate(ctx, type = 0) { return xpRun(xpExprs.get(this), ctx, type); } }
pub('XPathExpression', XPathExpression);
class XPathEvaluator { } mixin(XPathEvaluator, xpMixin()); pub('XPathEvaluator', XPathEvaluator);
return { XPathResult, XPathExpression, XPathEvaluator, XP, xpRun, xpExprs };
});
mixin(Document, xpMixin());

// ---------------------------------------------------------------- MutationObserver
const observed = new Map(); // node id -> [{mo, opts}]
const moQueue = new Set(); let moScheduled = false, moDeliver;
let parserSeen = 0; // ids below this were reported or existed before the first observer
expose('MutationRecord', class MutationRecord { constructor() { throw illegal(); } });
const record = i.record = (type, target, a, b, c, d) => {
  if (moForward !== null) moForward('record', type, target, a, b, c, d);
  if (type === 'childList' && parserHook) for (const x of a) byScript.add(x);
  let rec = null; const seen = new Set();
  for (let n = target; n >= 0; n = op.parent(n)) {
    let regs = observed.get(n); if (transient.size) { const t = transient.get(n); if (t) regs = regs ? [...regs, ...t] : t; } if (regs === undefined) continue;
    for (const { mo, opts } of regs) {
      if (n !== target && !opts.subtree || !opts[type]) continue;
      if (type === 'attributes' && opts.attributeFilter && !opts.attributeFilter.includes(a)) continue;
      if (rec === null) {
        rec = { type, target: wrap(target), addedNodes: EMPTY, removedNodes: EMPTY, previousSibling: null, nextSibling: null, attributeName: null, attributeNamespace: null, oldValue: null };
        if (type === 'childList') { rec.addedNodes = idList(a); rec.removedNodes = idList(b); rec.previousSibling = wrap(c); rec.nextSibling = wrap(d); }
        else { rec.addedNodes = idList(EMPTY); rec.removedNodes = idList(EMPTY); if (type === 'attributes') { rec.attributeName = a; rec.attributeNamespace = c || null; } }
        setPrototypeOf(rec, globalThis.MutationRecord.prototype);
      }
      const old = type === 'attributes' && opts.attributeOldValue || type === 'characterData' && opts.characterDataOldValue;
      const prev = seen.has(mo); seen.add(mo);
      if (prev) { if (old) mo.last().oldValue = b; continue; }
      mo.push(old ? Object.setPrototypeOf({ ...rec, oldValue: b }, globalThis.MutationRecord.prototype) : rec);
      moQueue.add(mo);
      if (!moScheduled) { moScheduled = true; op.microtask(moDeliver); }
    }
  }
};
moDeliver = () => { moScheduled = false; transient.clear(); const q = [...moQueue]; moQueue.clear(); for (const m of q) m.deliver(); };
const parserNodes = () => {
  // The parser creates nodes with growing ids; every new one with a parent and no wrapper came from it
  const max = op.createFragment();
  if (moCount) for (let id = parserSeen; id < max; id++) { if (W[id] !== undefined || byScript.has(id)) continue; const p = op.parent(id); if (p >= 0 && op.isConnected(p)) record('childList', p, [id], EMPTY, op.prev(id), op.next(id)); }
  parserSeen = max + 1; byScript.clear();
};
const byScript = new Set();
const watchParser = () => { if (page.readyState === 'loading' && !i.needsParserHook) { i.needsParserHook = true; parserSeen = op.createFragment(); } };
i.moWatch = n => { moCount += n; hooksChanged(); if (n > 0) watchParser(); }; // an isolated world has observers
expose('MutationObserver', class MutationObserver {
  #cb; #recs = []; #nodes = new Set(); #self;
  constructor(cb) {
    if (typeof cb !== 'function') throw new TypeError("Failed to construct 'MutationObserver': parameter 1 is not of type 'Function'.");
    this.#cb = cb;
    this.#self = { push: r => { this.#recs.push(r); }, last: () => this.#recs[this.#recs.length - 1], deliver: () => { const r = this.#recs; if (!r.length) return; this.#recs = []; try { this.#cb.call(this, r, this); } catch (e) { reportException(e); } } };
  }
  observe(node, o) {
    if (!isNode(node)) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': parameter 1 is not of type 'Node'.");
    o = { ...o };
    if (o.attributes === undefined && (o.attributeOldValue !== undefined || o.attributeFilter !== undefined)) o.attributes = true;
    if (o.characterData === undefined && o.characterDataOldValue !== undefined) o.characterData = true;
    if (!o.childList && !o.attributes && !o.characterData) throw new TypeError("Failed to execute 'observe' on 'MutationObserver': The options object must set at least one of 'attributes', 'characterData', or 'childList' to true.");
    if (o.attributeFilter) o.attributeFilter = [...o.attributeFilter];
    const id = idOf(node); let regs = observed.get(id); if (!regs) observed.set(id, regs = []);
    const old = regs.find(r => r.mo === this.#self); if (old) { old.opts = o; return; }
    regs.push({ mo: this.#self, opts: o }); this.#nodes.add(id); moCount++; slow = true; if (far !== null) { if (moCount === 1) far('watch', true); return; }
    watchParser();
  }
  disconnect() { for (const id of this.#nodes) { const r = observed.get(id).filter(x => x.mo !== this.#self); if (r.length) observed.set(id, r); else observed.delete(id); moCount--; } if (far !== null && this.#nodes.size && moCount === 0) far('watch', false); this.#nodes.clear(); this.#recs = []; for (const [k, l] of transient) { const r = l.filter(x => x.mo !== this.#self); if (r.length) transient.set(k, r); else transient.delete(k); } hooksChanged(); }
  takeRecords() { const r = this.#recs; this.#recs = []; return r; }
});
defineProperty(globalThis, 'WebKitMutationObserver', { value: globalThis.MutationObserver, writable: true, configurable: true });

// ---------------------------------------------------------------- IntersectionObserver, ResizeObserver
// Both look again after a scroll, a resize and a change of the document (hooks.geometry), once per frame.
const ios = new Set(), ros = new Set(); let geoScheduled = false, geoTold = false;
let geoStart = -Infinity, geoEnd = -Infinity, geoAsked = 0, geoHeld = 0, geoCost = 0, geoUsual = 0; // times in ms: last check, when the next one was asked for, how long checks held up a loaded page, how long the last one took, and the shorter one of the last two
const GEO_HOLD = 500;
const geoRun = () => {
  geoScheduled = false; geoStart = op.now(); geoTold = false; for (const o of [...ros, ...ios]) if (o.check()) geoTold = true;
  geoEnd = op.now(); const cost = geoEnd - geoStart; geoUsual = Math.min(cost, geoCost); geoCost = cost;
  if (page.readyState === 'complete') geoHeld += geoStart - geoAsked + geoUsual;
};
const geoCheck = i.checkObservers = () => {
  if (geoScheduled || !ios.size && !ros.size) return; geoScheduled = true;
  // The load of the page waits for a check: the answer to a report can bring more content. A page that changes all the
  // time must not hold it up, so there is a limit, which starts again with a new target or after a quiet second.
  // Every check lays the page out. A check that found nothing new is followed by a break of three times its length.
  // One slow check does not count: the first one also loads the fonts, and a list would stop when it is scrolled in the break.
  const now = geoAsked = op.now(); if (now - geoEnd > 1000) geoHeld = 0;
  const hold = geoHeld < GEO_HOLD, next = Math.max(geoStart + 16, geoTold && hold ? 0 : geoEnd + Math.min(500, 3 * geoUsual));
  const wait = Math.max(0, next - now); if (i.soon) i.soon(geoRun, wait, !hold); else later(geoRun);
};
const watching = (set, self) => { set.add(self); op.scrolled(); geoTold = true; geoHeld = 0; geoCheck(); };
// Polyfills look for these names on the prototype before they trust the built-in observer
const members = (C, of, names) => { for (const n of names.split(' ')) defineProperty(C.prototype, n, { get() { return of(this)[n]; }, enumerable: true, configurable: true }); };
class IntersectionObserverEntry { #o; constructor(o) { this.#o = o; } static { members(this, e => e.#o, 'time rootBounds boundingClientRect intersectionRect isIntersecting isVisible intersectionRatio target'); } }
expose('IntersectionObserverEntry', IntersectionObserverEntry);
const margins = s => { const a = String(s || '0px').trim().split(/\s+/).map(x => { if (!/^-?[\d.]+(px|%)$|^0$/.test(x)) throw domError('SyntaxError', "Failed to construct 'IntersectionObserver': rootMargin must be specified in pixels or percent."); return x; }); return [a[0], a[1] ?? a[0], a[2] ?? a[0], a[3] ?? a[1] ?? a[0]]; };
expose('IntersectionObserver', class IntersectionObserver {
  #cb; #root; #margin; #th; #targets = new Map(); #recs = []; #self;
  constructor(cb, o = {}) {
    if (typeof cb !== 'function') throw new TypeError("Failed to construct 'IntersectionObserver': parameter 1 is not of type 'Function'.");
    this.#cb = cb; this.#root = o?.root ?? null; this.#margin = margins(o?.rootMargin);
    this.#th = (Array.isArray(o?.threshold) ? [...o.threshold] : [o?.threshold ?? 0]).map(Number).sort((a, b) => a - b); if (!this.#th.length) this.#th = [0];
    if (this.#th.some(t => !(t >= 0 && t <= 1))) throw new RangeError("Failed to construct 'IntersectionObserver': Threshold values must be numbers between 0 and 1");
    this.#self = { check: () => this.#check() };
  }
  get root() { return this.#root; } get rootMargin() { return this.#margin.join(' '); } get thresholds() { return [...this.#th]; }
  observe(el) { if (!isNode(el) || typeOf(el) !== 1) throw new TypeError("Failed to execute 'observe' on 'IntersectionObserver': parameter 1 is not of type 'Element'."); if (this.#targets.has(el)) return; this.#targets.set(el, -1); watching(ios, this.#self); }
  unobserve(el) { this.#targets.delete(el); }
  disconnect() { this.#targets.clear(); this.#recs = []; ios.delete(this.#self); }
  takeRecords() { const r = this.#recs; this.#recs = []; return r; }
  #check() {
    const els = [...this.#targets.keys()]; if (!els.length) return false;
    const s = op.sights(!this.#root ? -1 : typeOf(this.#root) === 1 ? idOf(this.#root) : -2, Int32Array.from(els, idOf)), m = this.#margin;
    const [ox, oy, far] = s.subarray(4), px = (m, size) => far ? 0 : m.endsWith('%') ? parseFloat(m) / 100 * size : parseFloat(m), left = s[0] - px(m[3], s[2]), top = s[1] - px(m[0], s[3]), right = s[0] + s[2] + px(m[1], s[2]), bottom = s[1] + s[3] + px(m[2], s[3]);
    els.forEach((el, n) => {
      const [seen, x, y, w, h, cl, ct, cr, cb] = s.subarray(7 + 9 * n), x0 = Math.max(x, left, cl), x1 = Math.min(x + w, right, cr), y0 = Math.max(y, top, ct), y1 = Math.min(y + h, bottom, cb);
      const hit = seen === 1 && x1 >= x0 && y1 >= y0, ratio = !hit ? 0 : w * h ? (x1 - x0) * (y1 - y0) / (w * h) : 1;
      // how many thresholds are reached; 0 = not intersecting, whatever is visible
      let step = 0; if (hit) for (const t of this.#th) if (ratio >= t) step++;
      if (step === this.#targets.get(el)) return; this.#targets.set(el, step);
      this.#recs.push(new IntersectionObserverEntry({ time: op.now(), target: el, isIntersecting: step > 0, isVisible: false, intersectionRatio: ratio, boundingClientRect: new DOMRect(x, y, w, h), intersectionRect: hit ? new DOMRect(x0, y0, x1 - x0, y1 - y0) : new DOMRect(), rootBounds: far ? null : new DOMRect(left + ox, top + oy, right - left, bottom - top) }));
    });
    const recs = this.takeRecords(); if (!recs.length) return false; try { this.#cb.call(this, recs, this); } catch (e) { reportException(e); } return true;
  }
});
class ResizeObserverEntry { #o; constructor(o) { this.#o = o; } static { members(this, e => e.#o, 'target contentRect borderBoxSize contentBoxSize devicePixelContentBoxSize'); } }
expose('ResizeObserverEntry', ResizeObserverEntry);
expose('ResizeObserver', class ResizeObserver {
  #cb; #targets = new Map(); #self;
  constructor(cb) { if (typeof cb !== 'function') throw new TypeError("Failed to construct 'ResizeObserver': parameter 1 is not of type 'Function'."); this.#cb = cb; this.#self = { check: () => this.#check() }; }
  observe(el, o) {
    if (!isNode(el) || typeOf(el) !== 1) throw new TypeError("Failed to execute 'observe' on 'ResizeObserver': parameter 1 is not of type 'Element'.");
    const box = String(o?.box ?? 'content-box'); if (!/^(content|border|device-pixel-content)-box$/.test(box)) throw new TypeError(`Failed to execute 'observe' on 'ResizeObserver': Failed to read the 'box' property from 'ResizeObserverOptions': The provided value '${box}' is not a valid enum value of type ResizeObserverBoxOptions.`);
    if (this.#targets.get(el)?.box === box) return; this.#targets.set(el, { box, w: -1, h: -1 }); watching(ros, this.#self);
  }
  unobserve(el) { this.#targets.delete(el); }
  disconnect() { this.#targets.clear(); ros.delete(this.#self); }
  #check() {
    const els = [...this.#targets.keys()], out = []; if (!els.length) return false;
    const s = op.sizes(Int32Array.from(els, idOf)), dpr = page.dpr || 1;
    els.forEach((el, n) => {
      const t = this.#targets.get(el), [bw, bh, w, h, pl, pt] = s.subarray(6 * n), border = t.box === 'border-box', nw = border ? bw : w, nh = border ? bh : h;
      if (nw === t.w && nh === t.h) return; t.w = nw; t.h = nh;
      out.push(new ResizeObserverEntry({ target: el, contentRect: new DOMRectReadOnly(pl, pt, w, h), borderBoxSize: [{ inlineSize: bw, blockSize: bh }], contentBoxSize: [{ inlineSize: w, blockSize: h }], devicePixelContentBoxSize: [{ inlineSize: w * dpr, blockSize: h * dpr }] }));
    });
    if (!out.length) return false; try { this.#cb.call(this, out, this); } catch (e) { reportException(e); } return true;
  }
});

// ---------------------------------------------------------------- window
class Window extends EventTarget { constructor() { throw illegal(); } }
expose('Window', Window);
defineHandlers(globalThis, [...GLOBAL_HANDLERS, ...WINDOW_HANDLERS], sharedHandlers); sharedHandlers = null;
for (const n of ['addEventListener', 'removeEventListener', 'dispatchEvent']) defineProperty(globalThis, n, { value: EventTarget.prototype[n], writable: true, configurable: true, enumerable: true });
for (const n of ['window', 'self', 'frames', 'parent', 'top']) defineProperty(globalThis, n, { value: globalThis, writable: true, configurable: true, enumerable: true });
defineProperty(globalThis, 'document', { get: () => document, enumerable: true, configurable: true });
defineProperty(globalThis, 'event', { get: () => page.event, set(v) { defineProperty(globalThis, 'event', { value: v, writable: true, configurable: true, enumerable: true }); }, enumerable: true, configurable: true });
i.setWindowProto = () => { try { setPrototypeOf(globalThis, Window.prototype); } catch { /* the global object can have a fixed prototype */ } };

// ---------------------------------------------------------------- hooks
i.setFar = f => { far = f; slow = anyShadow = true; pending.add = id => { f('pend', id); return pending; }; pending.has = id => f('pending', id); };
const chain = (name, fn) => { const old = hooks[name]; hooks[name] = old ? (...a) => { old(...a); return fn(...a); } : fn; };
chain('init', env => {
  Object.assign(page, { url: env.url, base: env.base, referrer: env.referrer || '', width: env.width, height: env.height, dpr: env.dpr, contentType: env.contentType || 'text/html', charset: env.charset || 'UTF-8', readyState: 'loading' });
  page.setTimeout = typeof globalThis.setTimeout === 'function' ? globalThis.setTimeout.bind(globalThis) : null;
  i.setWindowProto();
  if (i.formNamed && globalThis.HTMLFormElement) { // form.fieldName; the link sits behind the real members of HTMLFormElement
    const P = globalThis.HTMLFormElement.prototype, base = Object.getPrototypeOf(P);
    setPrototypeOf(P, new Proxy(Object.create(base), { get(t, k, r) { if (typeof k === 'string' && isNode(r) && !(k in t)) return i.formNamed(r, k); return Reflect.get(t, k, r); } }));
  }
  const html = /html/.test(page.contentType) || !/xml/.test(page.contentType);
  document = i.document = build(0, 9, null, html ? HTMLDocument : XMLDocument);
  if (!html) docInfo.set(document, { type: page.contentType });
});
chain('setUrl', url => { page.url = url; });
chain('readyState', s => { version++; if (page.readyState === s) return; page.readyState = s; fireEvent(document, 'readystatechange'); });
chain('domContentLoaded', () => { version++; fireEvent(document, 'DOMContentLoaded', { bubbles: true }); });
chain('load', () => { version++; fireEvent(globalThis, 'load'); fireEvent(globalThis, 'pageshow', { persisted: false }, globalThis.PageTransitionEvent); geoCheck(); });
hooks.beforeUnload = touched => fireEvent(globalThis, 'beforeunload', { cancelable: true }, BeforeUnloadEvent) || !touched || op.dialog('beforeunload', '', '') === true;
chain('unload', () => { fireEvent(globalThis, 'pagehide', { persisted: false }, globalThis.PageTransitionEvent); fireEvent(globalThis, 'unload'); });
chain('currentScript', id => { version++; page.currentScript = id; });
hooks.fire = (id, type, o) => { const el = id < 0 ? globalThis : wrap(id); return fireEvent(el, type, o ?? undefined, type === 'error' && el === globalThis ? ErrorEvent : Event); };
hooks.violation = (id, v) => { v = JSON.parse(v); const el = id >= 0 && op.isConnected(id) ? wrap(id) : document ?? globalThis; fireEvent(el, 'securitypolicyviolation', { ...v, referrer: page.referrer, bubbles: true, composed: true }, globalThis.SecurityPolicyViolationEvent); };
chain('parserInserted', () => { version++; if (moCount) parserNodes(); i.ce?.scan(); });
chain('resize', (w, h, dpr) => { page.width = w; page.height = h; page.dpr = dpr; fireEvent(globalThis, 'resize'); geoCheck(); });
