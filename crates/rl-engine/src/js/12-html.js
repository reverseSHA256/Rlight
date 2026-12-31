// HTML element classes, forms, custom elements, CSSOM, geometry, ranges and default actions.
// Builds on rl.i from 10-dom.js. Adds to rl.i: formEntries(form, submitter), requestSubmit, submitForm, insertText(el, text),
// setUserValue(el, v), setFiles(el, files), selectOptions(select, options), focusElement(el|null), evalMedia(query), formOwner(el).
'use strict';
const op = rl.op, I = rl.i, hooks = rl.hooks, G = globalThis;
// The real functions: classes are made while the page runs, and pages replace these (zone.js)
const Real = { defineProperty: Object.defineProperty, getOwnPropertyDescriptor: Object.getOwnPropertyDescriptor, getOwnPropertyDescriptors: Object.getOwnPropertyDescriptors, setPrototypeOf: Object.setPrototypeOf, create: Object.create, ownKeys: Reflect.ownKeys, names: Object.getOwnPropertyNames };
const { Element, Node, Document, DocumentFragment, EventTarget, Event } = G;
const HTML_NS = 'http://www.w3.org/1999/xhtml', SVG_NS = 'http://www.w3.org/2000/svg', MATH_NS = 'http://www.w3.org/1998/Math/MathML';
const idOf = n => I.idOf(n);
const N = id => id == null || id === -1 ? null : I.wrap(id);
const ga = (el, n) => op.getAttr(idOf(el), n);
const has = (el, n) => op.getAttr(idOf(el), n) !== null;
const setAttribute = Element.prototype.setAttribute, removeAttribute = Element.prototype.removeAttribute;
const sa = (el, n, v) => setAttribute.call(el, n, v);
const ra = (el, n) => removeAttribute.call(el, n);
const err = (msg, name) => new G.DOMException(msg, name);
const notSupported = what => err(what + ' is not supported by this browser', 'NotSupportedError');
const lc = s => s.replace(/[A-Z]/g, c => c.toLowerCase());
const tag = el => op.local(idOf(el));
const isHTML = (el, t) => !!el && el.nodeType === 1 && el.namespaceURI === HTML_NS && (t === undefined || tag(el) === t);
const states = new WeakMap();
const st = I.elementState = el => { let s = states.get(el); if (!s) states.set(el, s = I.farState === undefined ? {} : I.farState(idOf(el))); return s; };
// Set in isolated worlds (40-worlds.js): I.far(name, ...args) runs in the main world, which owns form state, focus, scrolling and selection.
const def = (o, props) => { for (const k of Real.ownKeys(Real.getOwnPropertyDescriptors(props))) { const d = Real.getOwnPropertyDescriptor(props, k); d.enumerable = typeof k === 'string'; Real.defineProperty(o, k, d); } };
/** Members of web classes are enumerable. Alone for a class whose name on window is made by I.lib. */
const pub = (name, v) => { if (v.prototype) { for (const k of Real.names(v.prototype)) { const d = Real.getOwnPropertyDescriptor(v.prototype, k); if (k !== 'constructor' && !d.enumerable && d.configurable) Real.defineProperty(v.prototype, k, { ...d, enumerable: true }); } Real.defineProperty(v.prototype, Symbol.toStringTag, { value: name, configurable: true }); } return v; };
const expose = (name, v) => { pub(name, v); Object.defineProperty(G, name, { value: v, writable: true, configurable: true, enumerable: false }); return v; };
const descend = (root, sel) => op.queryAll(idOf(root), sel).map(N);
const microtask = fn => op.microtask ? op.microtask(fn) : Promise.resolve().then(fn);
const task = fn => G.setTimeout ? G.setTimeout(fn, 0) : microtask(fn);
const fire = (t, type, init) => I.fireEvent(t, type, init || {}, init && init.ctor || Event);
const absURL = v => { const r = op.urlParse(v, G.document.baseURI); return r ? r[0] : v; };
const INTERNAL = Symbol('internal');
const illegal = k => { if (k !== INTERNAL) throw new TypeError('Illegal constructor'); };

// ---------- attribute reflection ----------
const toLong = v => { v = Number(v); return Number.isFinite(v) ? v | 0 : 0; };
const parseIntAttr = s => { const m = s === null ? null : /^[\t\n\f\r ]*([+-]?\d+)/.exec(s); if (!m) return null; const n = parseInt(m[1], 10); return n > 2147483647 || n < -2147483648 ? null : n; };
const R = {
  str: a => ({ get() { return ga(this, a) ?? ''; }, set(v) { sa(this, a, v); } }),
  bool: a => ({ get() { return has(this, a); }, set(v) { v ? sa(this, a, '') : ra(this, a); } }),
  url: a => ({ get() { const v = ga(this, a); return v === null ? '' : absURL(v); }, set(v) { sa(this, a, v); } }),
  long: (a, d = 0) => ({ get() { return parseIntAttr(ga(this, a)) ?? d; }, set(v) { sa(this, a, String(toLong(v))); } }),
  ulong: (a, d = 0, min = 0) => ({ get() { const n = parseIntAttr(ga(this, a)); return n === null || n < min ? d : n; }, set(v) { v = Number(v) >>> 0; sa(this, a, String(v > 2147483647 || v < min ? d : v)); } }),
  limit: a => ({ get() { const n = parseIntAttr(ga(this, a)); return n === null || n < 0 ? -1 : n; }, set(v) { v = toLong(v); if (v < 0) throw err('The value provided (' + v + ') is negative.', 'IndexSizeError'); sa(this, a, String(v)); } }),
  dbl: (a, d = 0) => ({ get() { const n = parseFloat(ga(this, a)); return Number.isFinite(n) ? n : d; }, set(v) { v = Number(v); if (!Number.isFinite(v)) throw new TypeError('The provided double value is non-finite.'); sa(this, a, String(v)); } }),
  enm: (a, vals, missing = '', invalid = missing) => ({ get() { const v = ga(this, a); if (v === null) return missing; const l = lc(v); return vals.includes(l) ? l : invalid; }, set(v) { v === null && missing === null ? ra(this, a) : sa(this, a, v); } }),
  nstr: a => ({ get() { return ga(this, a); }, set(v) { v == null ? ra(this, a) : sa(this, a, v); } }),
};
const reflect = (C, map) => { for (const type in map) { const m = map[type]; for (const e of Array.isArray(m) ? m : [m]) for (const k of e.split(' ')) { const [p, a] = k.split('='); Real.defineProperty(C.prototype, p, { ...R[type](a || lc(p)), enumerable: true, configurable: true }); } } };
const refl = (C, p, d) => Real.defineProperty(C.prototype, p, { ...d, enumerable: true, configurable: true });

const ARIA = 'Atomic AutoComplete BrailleLabel BrailleRoleDescription Busy Checked ColCount ColIndex ColIndexText ColSpan Current Description Disabled Expanded HasPopup Hidden Invalid KeyShortcuts Label Level Live Modal MultiLine MultiSelectable Orientation Placeholder PosInSet Pressed ReadOnly Relevant Required RoleDescription RowCount RowIndex RowIndexText RowSpan Selected SetSize Sort ValueMax ValueMin ValueNow ValueText';
if (!('ariaLabel' in Element.prototype)) for (const n of ARIA.split(' ')) refl(Element, 'aria' + n, R.nstr('aria-' + lc(n)));
if (!('role' in Element.prototype)) refl(Element, 'role', R.nstr('role'));

// ---------- CSS values ----------
const NAMED = 'black000000 silverc0c0c0 gray808080 whiteffffff maroon800000 redff0000 purple800080 fuchsiaff00ff green008000 lime00ff00 olive808000 yellowffff00 navy000080 blue0000ff teal008080 aqua00ffff orangeffa500 aliceblue=f0f8ff antiquewhite=faebd7 aquamarine=7fffd4 azure=f0ffff beige=f5f5dc bisque=ffe4c4 blanchedalmond=ffebcd blueviolet=8a2be2 brown=a52a2a burlywood=deb887 cadetblue=5f9ea0 chartreuse=7fff00 chocolate=d2691e coral=ff7f50 cornflowerblue=6495ed cornsilk=fff8dc crimson=dc143c cyan=00ffff darkblue=00008b darkcyan=008b8b darkgoldenrod=b8860b darkgray=a9a9a9 darkgreen=006400 darkgrey=a9a9a9 darkkhaki=bdb76b darkmagenta=8b008b darkolivegreen=556b2f darkorange=ff8c00 darkorchid=9932cc darkred=8b0000 darksalmon=e9967a darkseagreen=8fbc8f darkslateblue=483d8b darkslategray=2f4f4f darkslategrey=2f4f4f darkturquoise=00ced1 darkviolet=9400d3 deeppink=ff1493 deepskyblue=00bfff dimgray=696969 dimgrey=696969 dodgerblue=1e90ff firebrick=b22222 floralwhite=fffaf0 forestgreen=228b22 gainsboro=dcdcdc ghostwhite=f8f8ff gold=ffd700 goldenrod=daa520 greenyellow=adff2f grey=808080 honeydew=f0fff0 hotpink=ff69b4 indianred=cd5c5c indigo=4b0082 ivory=fffff0 khaki=f0e68c lavender=e6e6fa lavenderblush=fff0f5 lawngreen=7cfc00 lemonchiffon=fffacd lightblue=add8e6 lightcoral=f08080 lightcyan=e0ffff lightgoldenrodyellow=fafad2 lightgray=d3d3d3 lightgreen=90ee90 lightgrey=d3d3d3 lightpink=ffb6c1 lightsalmon=ffa07a lightseagreen=20b2aa lightskyblue=87cefa lightslategray=778899 lightslategrey=778899 lightsteelblue=b0c4de lightyellow=ffffe0 limegreen=32cd32 linen=faf0e6 magenta=ff00ff mediumaquamarine=66cdaa mediumblue=0000cd mediumorchid=ba55d3 mediumpurple=9370db mediumseagreen=3cb371 mediumslateblue=7b68ee mediumspringgreen=00fa9a mediumturquoise=48d1cc mediumvioletred=c71585 midnightblue=191970 mintcream=f5fffa mistyrose=ffe4e1 moccasin=ffe4b5 navajowhite=ffdead oldlace=fdf5e6 olivedrab=6b8e23 orangered=ff4500 orchid=da70d6 palegoldenrod=eee8aa palegreen=98fb98 paleturquoise=afeeee palevioletred=db7093 papayawhip=ffefd5 peachpuff=ffdab9 peru=cd853f pink=ffc0cb plum=dda0dd powderblue=b0e0e6 rebeccapurple=663399 rosybrown=bc8f8f royalblue=4169e1 saddlebrown=8b4513 salmon=fa8072 sandybrown=f4a460 seagreen=2e8b57 seashell=fff5ee sienna=a0522d skyblue=87ceeb slateblue=6a5acd slategray=708090 slategrey=708090 snow=fffafa springgreen=00ff7f steelblue=4682b4 tan=d2b48c thistle=d8bfd8 tomato=ff6347 turquoise=40e0d0 violet=ee82ee wheat=f5deb3 whitesmoke=f5f5f5 yellowgreen=9acd32';
const COLORS = new Map(NAMED.split(' ').map(s => s.includes('=') ? s.split('=') : [s.slice(0, -6), s.slice(-6)]));
const hexRGBA = h => { if (h.length < 6) h = [...h].map(c => c + c).join(''); const n = [0, 2, 4, 6].map(i => parseInt(h.slice(i, i + 2) || 'ff', 16)); return n; };
// -> [r,g,b,a(0..1)] or null
const parseColor = s => {
  s = lc(String(s).trim());
  if (COLORS.has(s)) { const c = hexRGBA(COLORS.get(s)); return [c[0], c[1], c[2], 1]; }
  if (s === 'transparent') return [0, 0, 0, 0];
  if (/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.test(s)) { const c = hexRGBA(s.slice(1)); return [c[0], c[1], c[2], Math.round(c[3] / 255 * 1000) / 1000]; }
  const m = /^(rgb|hsl)a?\(([^()]*)\)$/.exec(s);
  if (!m) return null;
  const p = m[2].split(/[\s,\/]+/).filter(Boolean);
  if (p.length < 3 || p.length > 4 || p.some(x => !/^[+-]?[\d.]+(e[+-]?\d+)?(%|deg)?$/.test(x) && x !== 'none')) return null;
  const f = x => x === 'none' ? 0 : parseFloat(x), a = p[3] === undefined ? 1 : Math.min(1, Math.max(0, p[3].endsWith('%') ? f(p[3]) / 100 : f(p[3])));
  if (m[1] === 'rgb') return [...p.slice(0, 3).map(x => Math.min(255, Math.max(0, Math.round(x.endsWith('%') ? f(x) * 2.55 : f(x))))), a];
  const h = ((f(p[0]) % 360) + 360) % 360, S = Math.min(100, Math.max(0, f(p[1]))) / 100, L = Math.min(100, Math.max(0, f(p[2]))) / 100;
  const k = n => (n + h / 30) % 12, g = n => Math.round(255 * (L - S * Math.min(L, 1 - L) * Math.max(-1, Math.min(k(n) - 3, 9 - k(n), 1))));
  return [g(0), g(8), g(4), a];
};
const colorText = c => c[3] === 1 ? `rgb(${c[0]}, ${c[1]}, ${c[2]})` : `rgba(${c[0]}, ${c[1]}, ${c[2]}, ${c[3]})`;

const PROPS = `accent-color align-content align-items align-self alignment-baseline all animation animation-delay animation-direction animation-duration animation-fill-mode animation-iteration-count animation-name animation-play-state animation-timeline animation-timing-function appearance aspect-ratio backdrop-filter backface-visibility background background-attachment background-blend-mode background-clip background-color background-image background-origin background-position background-position-x background-position-y background-repeat background-size baseline-shift block-size border border-block border-block-color border-block-end border-block-end-color border-block-end-style border-block-end-width border-block-start border-block-start-color border-block-start-style border-block-start-width border-block-style border-block-width border-bottom border-bottom-color border-bottom-left-radius border-bottom-right-radius border-bottom-style border-bottom-width border-collapse border-color border-end-end-radius border-end-start-radius border-image border-image-outset border-image-repeat border-image-slice border-image-source border-image-width border-inline border-inline-color border-inline-end border-inline-end-color border-inline-end-style border-inline-end-width border-inline-start border-inline-start-color border-inline-start-style border-inline-start-width border-inline-style border-inline-width border-left border-left-color border-left-style border-left-width border-radius border-right border-right-color border-right-style border-right-width border-spacing border-start-end-radius border-start-start-radius border-style border-top border-top-color border-top-left-radius border-top-right-radius border-top-style border-top-width border-width bottom box-decoration-break box-shadow box-sizing break-after break-before break-inside caption-side caret-color clear clip clip-path clip-rule color color-interpolation color-scheme column-count column-fill column-gap column-rule column-rule-color column-rule-style column-rule-width column-span column-width columns contain contain-intrinsic-size container container-name container-type content content-visibility counter-increment counter-reset counter-set cursor cx cy d direction display dominant-baseline empty-cells fill fill-opacity fill-rule filter flex flex-basis flex-direction flex-flow flex-grow flex-shrink flex-wrap float flood-color flood-opacity font font-family font-feature-settings font-kerning font-optical-sizing font-size font-size-adjust font-stretch font-style font-synthesis font-variant font-variant-caps font-variant-ligatures font-variant-numeric font-variation-settings font-weight gap grid grid-area grid-auto-columns grid-auto-flow grid-auto-rows grid-column grid-column-end grid-column-gap grid-column-start grid-gap grid-row grid-row-end grid-row-gap grid-row-start grid-template grid-template-areas grid-template-columns grid-template-rows height hyphens image-orientation image-rendering inline-size inset inset-block inset-block-end inset-block-start inset-inline inset-inline-end inset-inline-start isolation justify-content justify-items justify-self left letter-spacing lighting-color line-break line-height list-style list-style-image list-style-position list-style-type margin margin-block margin-block-end margin-block-start margin-bottom margin-inline margin-inline-end margin-inline-start margin-left margin-right margin-top marker marker-end marker-mid marker-start mask mask-clip mask-composite mask-image mask-mode mask-origin mask-position mask-repeat mask-size mask-type max-block-size max-height max-inline-size max-width min-block-size min-height min-inline-size min-width mix-blend-mode object-fit object-position offset offset-distance offset-path offset-rotate opacity order orphans outline outline-color outline-offset outline-style outline-width overflow overflow-anchor overflow-clip-margin overflow-wrap overflow-x overflow-y overscroll-behavior overscroll-behavior-x overscroll-behavior-y padding padding-block padding-block-end padding-block-start padding-bottom padding-inline padding-inline-end padding-inline-start padding-left padding-right padding-top page page-break-after page-break-before page-break-inside paint-order perspective perspective-origin place-content place-items place-self pointer-events position quotes r resize right rotate row-gap ruby-position rx ry scale scroll-behavior scroll-margin scroll-margin-bottom scroll-margin-left scroll-margin-right scroll-margin-top scroll-padding scroll-padding-bottom scroll-padding-left scroll-padding-right scroll-padding-top scroll-snap-align scroll-snap-stop scroll-snap-type scrollbar-color scrollbar-gutter scrollbar-width shape-image-threshold shape-margin shape-outside shape-rendering stop-color stop-opacity stroke stroke-dasharray stroke-dashoffset stroke-linecap stroke-linejoin stroke-miterlimit stroke-opacity stroke-width tab-size table-layout text-align text-align-last text-anchor text-combine-upright text-decoration text-decoration-color text-decoration-line text-decoration-skip-ink text-decoration-style text-decoration-thickness text-emphasis text-emphasis-color text-emphasis-position text-emphasis-style text-indent text-orientation text-overflow text-rendering text-shadow text-size-adjust text-transform text-underline-offset text-underline-position text-wrap top touch-action transform transform-box transform-origin transform-style transition transition-behavior transition-delay transition-duration transition-property transition-timing-function translate unicode-bidi user-select vector-effect vertical-align view-transition-name visibility white-space widows width will-change word-break word-spacing word-wrap writing-mode x y z-index zoom`.split(' ');
const WEBKIT = 'align-content align-items align-self animation animation-delay animation-direction animation-duration animation-fill-mode animation-iteration-count animation-name animation-play-state animation-timing-function appearance backface-visibility background-clip background-origin background-size border-radius box-align box-flex box-orient box-pack box-shadow box-sizing clip-path column-count column-gap column-rule column-width columns filter flex flex-basis flex-direction flex-flow flex-grow flex-shrink flex-wrap font-smoothing justify-content line-clamp mask mask-image mask-position mask-repeat mask-size opacity order perspective perspective-origin print-color-adjust shape-outside tap-highlight-color text-decoration text-fill-color text-size-adjust text-stroke text-stroke-color text-stroke-width transform transform-origin transform-style transition transition-delay transition-duration transition-property transition-timing-function user-select'.split(' ').map(p => '-webkit-' + p);
const KNOWN = new Set([...PROPS, ...WEBKIT]);
const camel = p => p.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
const WIDE = /^(inherit|initial|unset|revert|revert-layer)$/;
const LEN = /^([+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?(px|em|rem|ex|ch|cap|ic|lh|rlh|vw|vh|vi|vb|vmin|vmax|[sld]v[whib]|[sld]vmin|[sld]vmax|cq[whib]|cqmin|cqmax|cm|mm|q|in|pt|pc|%)|[+-]?0+(\.0+)?|(calc|min|max|clamp|env|var|round|abs|anchor|anchor-size|fit-content)\(.*\))$/i;
const LENPROP = /^((min-|max-)?(width|height|inline-size|block-size)|top|left|right|bottom|margin(-.+)?|padding(-.+)?|inset(-.+)?|font-size|text-indent|border(-.+)?-radius|flex-basis|outline-offset|(row-|column-|grid-(row|column)-)?gap)$/;
const LENKEY = /^(auto|none|normal|content|min-content|max-content|fit-content|stretch|-webkit-fill-available|-moz-available|medium|small|large|x-small|xx-small|x-large|xx-large|xxx-large|smaller|larger|hanging|each-line|math)$/i;
const KEYW = {
  display: 'none block inline inline-block flex inline-flex grid inline-grid table inline-table table-row table-cell table-row-group table-header-group table-footer-group table-column table-column-group table-caption list-item contents flow-root flow ruby ruby-base ruby-text math run-in -webkit-box -webkit-inline-box -webkit-flex -webkit-inline-flex',
  position: 'static relative absolute fixed sticky -webkit-sticky', visibility: 'visible hidden collapse', float: 'none left right inline-start inline-end',
  clear: 'none left right both inline-start inline-end', 'box-sizing': 'content-box border-box', 'flex-direction': 'row row-reverse column column-reverse', 'flex-wrap': 'nowrap wrap wrap-reverse',
  'overflow-x': 'visible hidden scroll auto clip overlay', 'overflow-y': 'visible hidden scroll auto clip overlay', 'pointer-events': 'auto none visiblepainted visiblefill visiblestroke visible painted fill stroke all bounding-box',
  'text-align': 'left right center justify start end match-parent -webkit-auto -webkit-center -webkit-left -webkit-right -webkit-match-parent', 'object-fit': 'fill contain cover none scale-down', isolation: 'auto isolate', direction: 'ltr rtl',
  'table-layout': 'auto fixed', 'border-collapse': 'separate collapse', 'user-select': 'auto text none contain all', 'white-space': 'normal nowrap pre pre-wrap pre-line break-spaces', 'text-transform': 'none capitalize uppercase lowercase full-width full-size-kana math-auto', 'font-style': null, resize: 'none both horizontal vertical block inline',
};
for (const k in KEYW) if (KEYW[k]) KEYW[k] = new Set(KEYW[k].split(' '));
const NUMPROP = /^(opacity|fill-opacity|stroke-opacity|flex-grow|flex-shrink|order|z-index|orphans|widows|zoom)$/;
const balanced = v => { let q = '', d = []; for (let i = 0; i < v.length; i++) { const c = v[i]; if (c === '\\') { i++; continue; } if (q) { if (c === q) q = ''; continue; } if (c === '"' || c === "'") q = c; else if (c === '(' || c === '[' || c === '{') d.push(c === '(' ? ')' : c === '[' ? ']' : '}'); else if (c === ')' || c === ']' || c === '}') { if (d.pop() !== c) return false; } else if (!d.length && (c === ';' || c === '!')) return false; } return !q && !d.length; };
// Returns the normalized value, or null when the declaration is not valid.
const cssValue = (p, v) => {
  v = v.trim();
  if (!v) return p.startsWith('--') ? v : null;
  if (!balanced(v)) return null;
  if (p.startsWith('--')) return v;
  if (!KNOWN.has(p)) return null;
  if (/\bvar\(|\benv\(/.test(v)) return v;
  const l = lc(v);
  if (WIDE.test(l)) return l;
  if (/(^|-)color$/.test(p) && p !== 'scrollbar-color' || p === 'fill' || p === 'stroke') {
    if (p === 'border-color') { const parts = splitWS(v).map(x => cssValue('color', x)); return parts.length < 5 && parts.every(Boolean) ? parts.join(' ') : null; }
    if (COLORS.has(l) || l === 'transparent' || l === 'currentcolor' || (p === 'accent-color' || p === 'caret-color') && l === 'auto') return l;
    const c = parseColor(v); if (c) return colorText(c);
    if (/^(rgb|hsl|hwb|lab|lch|oklab|oklch|color|color-mix|light-dark|url)a?\(/.test(l) && !/^(rgb|hsl)a?\([^()]*\)$/.test(l)) return v;
    if (/^(canvas|canvastext|linktext|visitedtext|activetext|buttonface|buttontext|buttonborder|field|fieldtext|highlight|highlighttext|selecteditem|selecteditemtext|mark|marktext|graytext|accentcolor|accentcolortext)$/.test(l)) return l;
    return (p === 'fill' || p === 'stroke') && /^(none|context-fill|context-stroke)$/.test(l) ? l : null;
  }
  if (KEYW[p]) return KEYW[p].has(l) || p === 'display' && /^(block|inline|run-in) (flow|flow-root|flex|grid|table|ruby)$/.test(l) ? l : null;
  if (NUMPROP.test(p)) { if (/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?%?$/.test(l)) return l.endsWith('%') ? l : String(Number(l)); return /^(calc|min|max|clamp)\(/.test(l) || p === 'z-index' && l === 'auto' || p === 'zoom' && /^(normal|reset)$/.test(l) ? l : null; }
  if (LENPROP.test(p)) {
    const parts = splitWS(v); if (parts.length > (/^(margin|padding|inset|border-radius)$/.test(p) ? 9 : 2)) return null;
    for (let i = 0; i < parts.length; i++) { const x = parts[i]; if (x === '/' && p.endsWith('radius')) continue; if (!LEN.test(x) && !LENKEY.test(x)) return null; if (/^[+-]?0+(\.0+)?$/.test(x)) parts[i] = '0px'; }
    return parts.join(' ');
  }
  return v.replace(/\s+/g, ' ');
};
const splitWS = v => { const out = []; let cur = '', d = 0, q = ''; for (const c of v) { if (q) { cur += c; if (c === q) q = ''; continue; } if (c === '"' || c === "'") q = c; if (c === '(') d++; if (c === ')') d--; if (!d && /\s/.test(c)) { if (cur) out.push(cur); cur = ''; } else cur += c; } if (cur) out.push(cur); return out; };
const SIDES = ['top', 'right', 'bottom', 'left'];
const SHORT = {};
for (const p of ['margin', 'padding', 'scroll-margin', 'scroll-padding']) SHORT[p] = SIDES.map(s => p + '-' + s);
SHORT.inset = SIDES;
for (const k of ['width', 'style', 'color']) SHORT['border-' + k] = SIDES.map(s => `border-${s}-${k}`);
SHORT['border-radius'] = ['top-left', 'top-right', 'bottom-right', 'bottom-left'].map(s => `border-${s}-radius`);
SHORT.overflow = ['overflow-x', 'overflow-y']; SHORT.gap = ['row-gap', 'column-gap'];
SHORT.flex = ['flex-grow', 'flex-shrink', 'flex-basis'];
for (const s of SIDES) SHORT['border-' + s] = ['width', 'style', 'color'].map(k => `border-${s}-${k}`);
SHORT.border = [...SHORT['border-width'], ...SHORT['border-style'], ...SHORT['border-color']];
SHORT.outline = ['outline-width', 'outline-style', 'outline-color'];
const FOUR = p => /^(margin|padding|inset|scroll-margin|scroll-padding|border-(width|style|color|radius))$/.test(p);
const STYLES = /^(none|hidden|dotted|dashed|solid|double|groove|ridge|inset|outset|auto)$/i;
// Splits a shorthand value into longhand values, null when it cannot be split here.
const expand = (p, v) => {
  const L = SHORT[p]; if (!L) return null;
  if (/\bvar\(/.test(v)) return null;
  if (WIDE.test(v)) return L.map(k => [k, v]);
  const t = splitWS(v);
  if (FOUR(p)) { if (t.includes('/')) return null; const [a, b = a, c = a, d = b] = t; return [a, b, c, d].map((x, i) => [L[i], x]); }
  if (p === 'overflow' || p === 'gap') return t.length > 2 ? null : [[L[0], t[0]], [L[1], t[1] ?? t[0]]];
  if (p === 'flex') {
    if (v === 'none') return [[L[0], '0'], [L[1], '0'], [L[2], 'auto']];
    if (v === 'auto') return [[L[0], '1'], [L[1], '1'], [L[2], 'auto']];
    const n = t.filter(x => /^[\d.]+$/.test(x)), b = t.find(x => !/^[\d.]+$/.test(x));
    return [[L[0], n[0] ?? '1'], [L[1], n[1] ?? '1'], [L[2], b ?? (n[2] !== undefined ? '0px' : '0%')]];
  }
  let w = 'medium', s = 'none', c = 'currentcolor';
  for (const x of t) { if (STYLES.test(x)) s = lc(x); else if (LEN.test(x) || /^(thin|medium|thick)$/i.test(x)) w = /^0+$/.test(x) ? '0px' : x; else { const k = cssValue('color', x); if (k === null) return null; c = k; } }
  if (p === 'border') return [...SIDES.map(k => [`border-${k}-width`, w]), ...SIDES.map(k => [`border-${k}-style`, s]), ...SIDES.map(k => [`border-${k}-color`, c])];
  return [[L[0], w], [L[1], s], [L[2], c]];
};
const stripComments = s => s.replace(/\/\*[\s\S]*?(\*\/|$)/g, ' ');
// Splits text at a top-level separator.
const splitTop = (s, sep) => { const out = []; let d = 0, q = '', a = 0; for (let i = 0; i < s.length; i++) { const c = s[i]; if (c === '\\') { i++; continue; } if (q) { if (c === q) q = ''; continue; } if (c === '"' || c === "'") q = c; else if (c === '(' || c === '[' || c === '{') d++; else if (c === ')' || c === ']' || c === '}') d--; else if (c === sep && d <= 0) { out.push(s.slice(a, i)); a = i + 1; } } out.push(s.slice(a)); return out; };
const parseDecls = text => {
  const m = new Map();
  for (const d of splitTop(stripComments(text), ';')) {
    const i = d.indexOf(':'); if (i < 0) continue;
    let p = d.slice(0, i).trim(), v = d.slice(i + 1).trim(), imp = false;
    if (!p.startsWith('--')) p = lc(p);
    const im = /\s*!\s*important\s*$/i.exec(v); if (im) { imp = true; v = v.slice(0, im.index); }
    v = cssValue(p, v); if (v === null) continue;
    putDecl(m, p, v, imp);
  }
  return m;
};
const putDecl = (m, p, v, imp) => {
  const longs = SHORT[p];
  if (longs) { for (const k of longs) m.delete(k); for (const k in SHORT) if (k !== p && m.has(k) && SHORT[k].every(x => longs.includes(x))) m.delete(k); }
  // A longhand written after its shorthand splits the stored shorthand.
  for (const k in SHORT) if (k !== p && m.has(k) && SHORT[k].some(x => x === p || longs && longs.includes(x))) { const e = expand(k, m.get(k)[0]), im = m.get(k)[1]; if (e) { m.delete(k); for (const [a, b] of e) m.set(a, [b, im]); } }
  if (!m.has(p)) m.set(p, [v, imp]); else { const o = m.get(p); o[0] = v; o[1] = imp; }
};
const getDecl = (m, p) => {
  if (m.has(p)) return m.get(p);
  for (const k in SHORT) if (m.has(k) && SHORT[k].includes(p)) { const e = expand(k, m.get(k)[0]); if (e) return [e.find(x => x[0] === p)[1], m.get(k)[1]]; }
  if (p === 'background-color' && m.has('background')) { for (const t of splitWS(m.get('background')[0])) { const c = cssValue('color', t); if (c) return [c, m.get('background')[1]]; } return ['initial', m.get('background')[1]]; }
  if (SHORT[p]) {
    const v = SHORT[p].map(k => getDecl(m, k)); if (v.some(x => !x) || v.some(x => x[1] !== v[0][1])) return undefined;
    const s = v.map(x => x[0]);
    if (FOUR(p)) { const [a, b, c, d] = s; return [b === d ? a === c ? a === b ? a : `${a} ${b}` : `${a} ${b} ${c}` : s.join(' '), v[0][1]]; }
    if (p === 'overflow' || p === 'gap') return [s[0] === s[1] ? s[0] : s.join(' '), v[0][1]];
    if (p === 'border') { const [w, y, c] = [s.slice(0, 4), s.slice(4, 8), s.slice(8)]; if ([w, y, c].some(x => new Set(x).size > 1)) return undefined; return [[w[0], y[0], c[0]].filter(x => !/^(medium|none|currentcolor)$/.test(x)).join(' ') || 'medium', v[0][1]]; }
    return [s.join(' '), v[0][1]];
  }
};
const declText = m => { let s = ''; for (const [p, [v, i]] of m) s += (s ? ' ' : '') + p + ': ' + v + (i ? ' !important' : '') + ';'; return s; };

// backing: {map(), write(map)|null, get(prop)}
const BACK = new WeakMap();
const B = d => { const b = BACK.get(d); if (!b) throw new TypeError('Illegal invocation'); return b; };
class CSSStyleDeclaration {
  constructor(k) { illegal(k); }
  get cssText() { const b = B(this); return b.computed ? '' : declText(b.map()); }
  set cssText(v) { const b = B(this); if (!b.write) throw err('The declaration block is read-only.', 'NoModificationAllowedError'); b.write(parseDecls(String(v))); }
  get length() { const b = B(this); return b.computed ? PROPS.length : b.names().length; }
  get parentRule() { return B(this).rule || null; }
  item(i) { const b = B(this); return (b.computed ? PROPS : b.names())[i >>> 0] ?? ''; }
  getPropertyValue(p) { p = String(p); if (!p.startsWith('--')) p = lc(p); const b = B(this); if (b.computed) return b.computed(p); return getDecl(b.map(), p)?.[0] ?? ''; }
  getPropertyPriority(p) { p = String(p); if (!p.startsWith('--')) p = lc(p); const b = B(this); return !b.computed && getDecl(b.map(), p)?.[1] ? 'important' : ''; }
  setProperty(p, v, pr = '') {
    const b = B(this); if (!b.write) throw err("Failed to execute 'setProperty' on 'CSSStyleDeclaration': These styles are computed, and therefore the '" + p + "' property is read-only.", 'NoModificationAllowedError');
    p = String(p); if (!p.startsWith('--')) p = lc(p); v = v === null ? '' : String(v); pr = lc(String(pr ?? ''));
    if (v.trim() === '') { this.removeProperty(p); return; }
    if (pr && pr !== 'important') return;
    v = cssValue(p, v); if (v === null) return;
    const m = b.map(); putDecl(m, p, v, !!pr); b.write(m);
  }
  removeProperty(p) {
    const b = B(this); if (!b.write) throw err('These styles are computed, and therefore read-only.', 'NoModificationAllowedError');
    p = String(p); if (!p.startsWith('--')) p = lc(p);
    const m = b.map(), old = getDecl(m, p); if (!old) return '';
    if (!m.delete(p)) for (const k in SHORT) if (m.has(k) && SHORT[k].includes(p)) { const e = expand(k, m.get(k)[0]), im = m.get(k)[1]; m.delete(k); for (const [a, v] of e || []) if (a !== p) m.set(a, [v, im]); }
    for (const k of SHORT[p] || []) m.delete(k);
    b.write(m); return old[0];
  }
  *[Symbol.iterator]() { for (let i = 0; i < this.length; i++) yield this.item(i); }
}
expose('CSSStyleDeclaration', CSSStyleDeclaration);
// CSS names are answered by the proxy around a declaration: accessors for all of them would be over a thousand functions in every page.
const cssNames = new Map(); // name in a script -> CSS name | null
const cssName = k => {
  if (typeof k !== 'string') return null;
  let p = cssNames.get(k); if (p !== undefined) return p;
  p = k === 'cssFloat' ? 'float' : k.replace(/^webkit(?=[A-Z])/, 'Webkit').replace(/[A-Z]/g, c => '-' + c.toLowerCase());
  p = p === 'float' || KNOWN.has(p) ? p : null; if (p !== null) cssNames.set(k, p); return p;
};
const INDEXED = { // numeric access for declaration blocks and rule lists
  get(t, k, r) { if (typeof k === 'string' && /^\d+$/.test(k)) { const v = t.item(+k); return v === '' || v === null ? undefined : v; } const v = Reflect.get(t, k, t); return typeof v === 'function' && k !== 'constructor' ? bindTo(t, v) : v; },
  set(t, k, v) { return Reflect.set(t, k, v, t); },
  has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? +k < t.length : k in t; },
  ownKeys(t) { return [...Array.from({ length: t.length }, (_, i) => String(i)), ...Reflect.ownKeys(t)]; },
  getOwnPropertyDescriptor(t, k) { if (typeof k === 'string' && /^\d+$/.test(k) && +k < t.length) return { value: t.item(+k), enumerable: true, configurable: true, writable: false }; return Reflect.getOwnPropertyDescriptor(t, k); },
};
const bound = new WeakMap();
const bindTo = (t, f) => { let m = bound.get(t); if (!m) bound.set(t, m = new Map()); let b = m.get(f); if (!b) m.set(f, b = f.bind(t)); return b; };
const STYLE = {
  get(t, k, r) { const p = cssName(k); return p !== null ? t.getPropertyValue(p) : k in Object.prototype && t[k] === Object.prototype[k] ? t[k] : INDEXED.get(t, k, r); },
  set(t, k, v) { const p = cssName(k); if (p === null) return Reflect.set(t, k, v, t); t.setProperty(p, v); return true; },
  has(t, k) { return cssName(k) !== null || INDEXED.has(t, k); },
  ownKeys(t) { return [...new Set([...INDEXED.ownKeys(t), ...Array.from(KNOWN, camel), 'cssFloat'])]; },
  getOwnPropertyDescriptor(t, k) { const p = cssName(k); return p === null ? INDEXED.getOwnPropertyDescriptor(t, k) : { value: t.getPropertyValue(p), writable: true, enumerable: k === p ? !p.includes('-') : true, configurable: true }; },
};
const makeStyle = b => {
  b.names = () => { const out = []; for (const [p, [v]] of b.map()) { const e = SHORT[p] && expand(p, v); if (e) for (const x of e) out.push(x[0]); else out.push(p); } return out; };
  const d = new CSSStyleDeclaration(INTERNAL); BACK.set(d, b); const px = new Proxy(d, STYLE); BACK.set(px, b); return px;
};
const inlineStyle = el => {
  const s = st(el); if (s.style) return s.style;
  let text = null, map = new Map();
  return s.style = makeStyle({
    map() { const t = ga(el, 'style') ?? ''; if (t !== text) { text = t; map = parseDecls(t); } return map; },
    write(m) { map = m; text = declText(m); sa(el, 'style', text); },
  });
};
const computedStyle = (el, pseudo) => {
  const id = idOf(el), of = pseudo === 'before' ? 1 : pseudo === 'after' ? 2 : 0, get = p => (of ? op.computed(id, p, of) : op.computed(id, p)) ?? '';
  return makeStyle({ map: () => new Map(), write: null, computed(p) {
    if (pseudo && (!of || p === 'content')) return p === 'content' ? of && op.isConnected(id) && get(p) || 'none' : '';
    if (!op.isConnected(id)) return '';
    if (p === 'float' || KNOWN.has(p) || p.startsWith('--')) {
      let v = get(p);
      if (v === '' && SHORT[p]) { const m = new Map(); for (const k of SHORT[p]) { const x = get(k); if (x) m.set(k, [x, false]); } v = getDecl(m, p)?.[0] ?? ''; }
      return v;
    }
    return '';
  } });
};
def(G, { getComputedStyle(el, pseudo) {
  if (I.isNode(el) && !I.isMine(el)) { const w = el.ownerDocument?.defaultView; if (w && w !== G) return w.getComputedStyle(el, pseudo); }
  if (!(el instanceof Element)) throw new TypeError("Failed to execute 'getComputedStyle' on 'Window': parameter 1 is not of type 'Element'.");
  const p = pseudo && /^::?(before|after|marker|placeholder|selection|backdrop|first-line|first-letter)/i.exec(pseudo);
  if (p) return computedStyle(el, lc(p[1]));
  const s = st(el); return s.computed || (s.computed = computedStyle(el, false));
} });

// ---------- media queries ----------
let prefs = { print: false, dark: false, reduced: false }; { const old = hooks.init; hooks.init = env => { if (env.media) prefs = env.media; return old?.(env); }; }
const viewport = () => ({ w: G.innerWidth || 0, h: G.innerHeight || 0, dpr: G.devicePixelRatio || 1, mobile: I.emulated?.touch > 0 || !!I.env?.mobile });
const lenPx = s => { const m = /^([+-]?[\d.]+)([a-z]*)$/i.exec(s.trim()); if (!m) return NaN; const n = +m[1], v = viewport(); switch (lc(m[2])) { case '': return n === 0 ? 0 : NaN; case 'px': return n; case 'em': case 'rem': return n * 16; case 'in': return n * 96; case 'cm': return n * 96 / 2.54; case 'mm': return n * 96 / 25.4; case 'pt': return n * 4 / 3; case 'pc': return n * 16; case 'vw': return n * v.w / 100; case 'vh': return n * v.h / 100; case 'ch': case 'ex': return n * 8; } return NaN; };
const ratio = s => { const m = /^\s*([\d.]+)\s*(?:\/\s*([\d.]+))?\s*$/.exec(s); return m ? +m[1] / (m[2] === undefined ? 1 : +m[2]) : NaN; };
const resolution = s => { const m = /^([\d.]+)(dppx|dpi|dpcm|x)$/i.exec(s.trim()); return m ? +m[1] / ({ dpi: 96, dpcm: 96 / 2.54 }[lc(m[2])] || 1) : NaN; };
const RANGE = {
  width: [() => viewport().w, lenPx], height: [() => viewport().h, lenPx], 'device-width': [() => G.screen?.width ?? viewport().w, lenPx], 'device-height': [() => G.screen?.height ?? viewport().h, lenPx],
  'aspect-ratio': [() => viewport().w / viewport().h, ratio], 'device-aspect-ratio': [() => (G.screen?.width ?? viewport().w) / (G.screen?.height ?? viewport().h), ratio],
  resolution: [() => viewport().dpr, resolution], '-webkit-device-pixel-ratio': [() => viewport().dpr, Number], color: [() => 8, Number], 'color-index': [() => 0, Number], monochrome: [() => 0, Number],
};
const FEATURE = {
  orientation: () => viewport().h >= viewport().w ? 'portrait' : 'landscape', hover: () => viewport().mobile ? 'none' : 'hover', 'any-hover': () => viewport().mobile ? 'none' : 'hover',
  pointer: () => viewport().mobile ? 'coarse' : 'fine', 'any-pointer': () => viewport().mobile ? 'coarse' : 'fine', 'prefers-color-scheme': () => prefs.dark ? 'dark' : 'light', 'prefers-reduced-motion': () => prefs.reduced ? 'reduce' : 'no-preference',
  'prefers-contrast': () => 'no-preference', 'prefers-reduced-transparency': () => 'no-preference', 'prefers-reduced-data': () => 'no-preference', 'forced-colors': () => 'none', 'inverted-colors': () => 'none',
  'color-gamut': () => ['srgb'], 'dynamic-range': () => 'standard', 'display-mode': () => 'browser', scripting: () => 'enabled', update: () => 'fast', grid: () => '0', 'overflow-block': () => 'scroll', 'overflow-inline': () => 'scroll', scan: () => 'progressive', '-webkit-transform-3d': () => '1',
};
const cmp = { '<': (a, b) => a < b, '<=': (a, b) => a <= b + 1e-9, '>': (a, b) => a > b, '>=': (a, b) => a >= b - 1e-9, '=': (a, b) => Math.abs(a - b) < 1e-6 };
const flip = { '<': '>', '<=': '>=', '>': '<', '>=': '<=', '=': '=' };
// true / false, or null when unknown (unknown stays unknown under "not")
const mediaFeature = s => {
  s = lc(s.trim());
  let m = /^(min-|max-|-webkit-min-|-webkit-max-)?([a-z0-9-]+)\s*:\s*(.+)$/.exec(s);
  if (m) {
    let [, pre, name, val] = m; if (pre && pre.startsWith('-webkit-')) { name = '-webkit-' + name; pre = pre.slice(8); }
    const r = RANGE[name]; if (r) { const v = r[1](val); if (Number.isNaN(v)) return null; return cmp[pre === 'min-' ? '>=' : pre === 'max-' ? '<=' : '='](r[0](), v); }
    if (pre || !FEATURE[name]) return null; const f = FEATURE[name](); return Array.isArray(f) ? f.includes(val) : f === val;
  }
  m = /^([a-z-]+)$/.exec(s); if (m) { if (RANGE[s]) return RANGE[s][0]() !== 0; if (FEATURE[s]) { const f = FEATURE[s](); return !(f === 'none' || f === '0' || f === 'no-preference'); } return null; }
  m = /^(.+?)\s*(<=|>=|<|>|=)\s*(.+?)(?:\s*(<=|>=|<|>)\s*(.+))?$/.exec(s); if (!m) return null;
  let [, a, o1, b, o2, c] = m;
  if (RANGE[a] && !o2) { const v = RANGE[a][1](b); return Number.isNaN(v) ? null : cmp[o1](RANGE[a][0](), v); }
  if (!RANGE[b]) return null; const x = RANGE[b][0](), v1 = RANGE[b][1](a); if (Number.isNaN(v1)) return null;
  if (!cmp[flip[o1]](x, v1)) return false; if (!o2) return true; const v2 = RANGE[b][1](c); return Number.isNaN(v2) ? null : cmp[o2](x, v2);
};
const tokensOf = s => { const out = []; let i = 0; while (i < s.length) { const c = s[i]; if (/\s/.test(c)) { i++; continue; } if (c === '(') { let d = 0, j = i; for (; j < s.length; j++) { if (s[j] === '(') d++; else if (s[j] === ')' && --d === 0) break; } out.push(s.slice(i, j + 1)); i = j + 1; } else { let j = i, d = 0; while (j < s.length && (d || !/\s/.test(s[j]))) { if (s[j] === '(') d++; if (s[j] === ')') d--; j++; } out.push(s.slice(i, j)); i = j; } } return out; };
// Shared by @media and @supports: `leaf` decides one parenthesized or function item.
const condition = (toks, leaf) => {
  const item = t => { if (t[0] !== '(') return leaf(t); const inner = t.slice(1, -1).trim(); return inner[0] === '(' || /^not[\s(]/i.test(inner) ? condition(tokensOf(inner), leaf) : leaf(inner, true); };
  if (lc(toks[0] || '') === 'not') { if (toks.length !== 2) return null; const v = item(toks[1]); return v === null ? null : !v; }
  let v = toks.length ? item(toks[0]) : null, o = null;
  for (let i = 1; i < toks.length; i += 2) { const w = lc(toks[i]); if (w !== 'and' && w !== 'or' || o && o !== w || i + 1 >= toks.length) return null; o = w; const r = item(toks[i + 1]); v = w === 'and' ? (v === false || r === false ? false : v === null || r === null ? null : true) : (v === true || r === true ? true : v === null || r === null ? null : false); }
  return v;
};
const mediaQuery = q => {
  let t = tokensOf(q.trim()); if (!t.length) return true;
  let neg = false; const f = lc(t[0]);
  if (f === 'only' || f === 'not' && t[1] && t[1][0] !== '(') { neg = f === 'not'; t = t.slice(1); }
  let r = true;
  if (t[0] && t[0][0] !== '(' && lc(t[0]) !== 'not') { const ty = lc(t[0]); r = ty === 'all' || ty === (prefs.print ? 'print' : 'screen'); t = t.slice(1); if (t.length) { if (lc(t[0]) !== 'and') return false; t = t.slice(1); } }
  if (t.length) { const c = condition(t, (x, paren) => paren ? mediaFeature(x) : null); if (c === null) return false; r = r && c; }
  return neg ? !r : r;
};
const evalMedia = I.evalMedia = text => { const s = stripComments(String(text)).trim(); return s === '' || splitTop(s, ',').some(mediaQuery); };
const normMedia = s => splitTop(stripComments(String(s)), ',').map(x => x.trim().replace(/\s+/g, ' ').replace(/\s*:\s*/g, ': ')).join(', ');
const MQL = new WeakMap(), mqls = new Set();
class MediaQueryList extends EventTarget {
  constructor(k, q) { illegal(k); super(); MQL.set(this, { q: normMedia(q), last: evalMedia(q), on: null }); }
  get media() { return MQL.get(this).q; }
  get matches() { return evalMedia(MQL.get(this).q); }
  get onchange() { return MQL.get(this).on; }
  set onchange(f) { const s = MQL.get(this); s.on = typeof f === 'function' ? f : null; mqls.add(this); }
  addListener(f) { if (f) this.addEventListener('change', f); }
  removeListener(f) { if (f) this.removeEventListener('change', f); }
  addEventListener(t, ...a) { mqls.add(this); return super.addEventListener(t, ...a); }
}
expose('MediaQueryList', MediaQueryList);
class MediaQueryListEvent extends Event {
  #m; #q; constructor(t, i = {}) { super(t, i); this.#m = !!i.matches; this.#q = String(i.media ?? ''); }
  get matches() { return this.#m; } get media() { return this.#q; }
}
expose('MediaQueryListEvent', MediaQueryListEvent);
// To be called after the viewport changes.
I.setMedia = p => { prefs = p; I.mediaChanged(); };
hooks.media = (print, dark, reduced) => { I.setMedia({ print, dark, reduced }); I.peers?.media(print, dark, reduced); };
I.mediaChanged = () => { for (const m of mqls) { const s = MQL.get(m), now = evalMedia(s.q); if (now !== s.last) { s.last = now; const e = new MediaQueryListEvent('change', { matches: now, media: s.q }); if (I.setTrusted) I.setTrusted(e); if (s.on) try { s.on.call(m, e); } catch (x) { G.reportError?.(x); } m.dispatchEvent(e); } } };
def(G, { matchMedia(q) { if (!mqls.on) { mqls.on = true; G.addEventListener('resize', () => I.mediaChanged()); } if (!arguments.length) throw new TypeError("Failed to execute 'matchMedia' on 'Window': 1 argument required, but only 0 present."); return new MediaQueryList(INTERNAL, q); } });

const supportsDecl = (p, v) => { p = String(p).trim(); if (!p.startsWith('--')) p = lc(p); return cssValue(p, String(v).replace(/!\s*important\s*$/i, '')) !== null; };
const supportsCond = s => condition(tokensOf(stripComments(s).trim()), (x, paren) => {
  if (paren) { const i = x.indexOf(':'); return i < 0 ? null : supportsDecl(x.slice(0, i), x.slice(i + 1)); }
  const m = /^selector\((.*)\)$/is.exec(x); if (m) { try { op.query(0, m[1]); return true; } catch { return false; } }
  return /^(font-tech|font-format)\(/i.test(x) ? false : null;
}) === true;
const CSSns = {
  supports(a, b) { if (arguments.length > 1) return supportsDecl(a, b); a = String(a); return supportsCond(a) || /^[^()]*:/.test(a) && supportsCond('(' + a + ')'); },
  escape(v) {
    if (!arguments.length) throw new TypeError("Failed to execute 'escape' on 'CSS': 1 argument required, but only 0 present.");
    const s = String(v); let o = '';
    for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); if (c === 0) o += '\uFFFD'; else if (c < 32 || c === 127 || c >= 48 && c <= 57 && (i === 0 || i === 1 && s[0] === '-')) o += '\\' + c.toString(16) + ' '; else if (i === 0 && c === 45 && s.length === 1) o += '\\-'; else if (c >= 128 || /[-\w]/.test(s[i])) o += s[i]; else o += '\\' + s[i]; }
    return o;
  },
};
Object.defineProperty(CSSns, Symbol.toStringTag, { value: 'CSS' });
Object.defineProperty(G, 'CSS', { value: CSSns, writable: true, configurable: true });

// ---------- style sheets ----------
const RS = new WeakMap(); // rule state
class CSSRule {
  constructor(k, s) { illegal(k); RS.set(this, s); }
  get cssText() { return RS.get(this).text(this); }
  set cssText(_) {}
  get parentRule() { return RS.get(this).parent || null; }
  get parentStyleSheet() { return RS.get(this).sheet || null; }
  get type() { return RS.get(this).type; }
}
expose('CSSRule', CSSRule);
['STYLE', 'CHARSET', 'IMPORT', 'MEDIA', 'FONT_FACE', 'PAGE', 'KEYFRAMES', 'KEYFRAME', , 'NAMESPACE', 'COUNTER_STYLE', 'SUPPORTS'].forEach((n, i) => { for (const o of [CSSRule, CSSRule.prototype]) Object.defineProperty(o, n + '_RULE', { value: i + 1, enumerable: true }); });
const touch = r => { const s = RS.get(r).sheet; if (s) sheetChanged(s); };
const ruleStyle = (r, body) => { const s = RS.get(r); let m = null; return s.style || (s.style = makeStyle({ rule: r, map: () => m || (m = parseDecls(body)), write(x) { m = x; touch(r); } })); };
const block = r => { const t = r.style.cssText; return t ? `{ ${t} }` : '{ }'; };
const listOf = (C, arr) => { const l = new C(INTERNAL, arr); return new Proxy(l, INDEXED); };
class CSSRuleList { #a; constructor(k, a) { illegal(k); this.#a = a; } get length() { return this.#a.length; } item(i) { return this.#a[i >>> 0] ?? null; } [Symbol.iterator]() { return this.#a[Symbol.iterator](); } }
expose('CSSRuleList', CSSRuleList);
class CSSGroupingRule extends CSSRule {
  get cssRules() { const s = RS.get(this); return s.list || (s.list = listOf(CSSRuleList, s.rules)); }
  insertRule(t, i = 0) { const s = RS.get(this); i = insertInto(s.rules, t, i, s.sheet, this); touch(this); return i; }
  deleteRule(i) { const s = RS.get(this); deleteFrom(s.rules, i); touch(this); }
}
class CSSStyleRule extends CSSGroupingRule { get selectorText() { return RS.get(this).sel; } set selectorText(v) { try { op.query(0, String(v)); } catch { return; } RS.get(this).sel = String(v); touch(this); } get style() { return ruleStyle(this, RS.get(this).body); } set style(v) { this.style.cssText = v; } }
class CSSConditionRule extends CSSGroupingRule { get conditionText() { return RS.get(this).cond; } }
class CSSMediaRule extends CSSConditionRule { get media() { const s = RS.get(this); return s.media || (s.media = mediaList(() => s.cond, v => { s.cond = v; touch(this); })); } get matches() { return evalMedia(RS.get(this).cond); } }
class CSSSupportsRule extends CSSConditionRule { get matches() { return supportsCond(RS.get(this).cond); } }
class CSSContainerRule extends CSSConditionRule {}
class CSSLayerBlockRule extends CSSGroupingRule { get name() { return RS.get(this).cond; } }
class CSSLayerStatementRule extends CSSRule { get nameList() { return Object.freeze(RS.get(this).cond.split(',').map(s => s.trim())); } }
class CSSImportRule extends CSSRule { get href() { return RS.get(this).href; } get media() { const s = RS.get(this); return s.media || (s.media = mediaList(() => s.cond, v => { s.cond = v; })); } get styleSheet() { return null; } get layerName() { return null; } get supportsText() { return null; } }
class CSSFontFaceRule extends CSSRule { get style() { const s = RS.get(this); if (s.style) return s.style; let m = null; return s.style = makeStyle({ rule: this, map: () => m || (m = rawDecls(s.body)), write(x) { m = x; } }); } }
class CSSPageRule extends CSSGroupingRule { get selectorText() { return RS.get(this).cond; } get style() { return ruleStyle(this, RS.get(this).body); } }
class CSSNamespaceRule extends CSSRule { get namespaceURI() { return RS.get(this).href; } get prefix() { return RS.get(this).cond; } }
class CSSPropertyRule extends CSSRule { get name() { return RS.get(this).cond; } #d(k) { return rawDecls(RS.get(this).body).get(k)?.[0] ?? null; } get syntax() { return (this.#d('syntax') ?? '').replace(/^["']|["']$/g, ''); } get inherits() { return this.#d('inherits') === 'true'; } get initialValue() { return this.#d('initial-value'); } }
class CSSKeyframeRule extends CSSRule { get keyText() { return RS.get(this).sel; } set keyText(v) { RS.get(this).sel = String(v); touch(this); } get style() { return ruleStyle(this, RS.get(this).body); } }
class CSSKeyframesRule extends CSSRule {
  get name() { return RS.get(this).cond; } set name(v) { RS.get(this).cond = String(v); touch(this); }
  get cssRules() { const s = RS.get(this); return s.list || (s.list = listOf(CSSRuleList, s.rules)); } get length() { return RS.get(this).rules.length; }
  appendRule(t) { const s = RS.get(this); s.rules.push(...parseRules(String(t), s.sheet, this, true)); touch(this); }
  findRule(k) { return RS.get(this).rules.findLast(r => r.keyText === String(k)) ?? null; }
  deleteRule(k) { const s = RS.get(this), i = s.rules.findLastIndex(r => r.keyText === String(k)); if (i >= 0) s.rules.splice(i, 1); touch(this); }
}
for (const [n, C] of Object.entries({ CSSGroupingRule, CSSStyleRule, CSSConditionRule, CSSMediaRule, CSSSupportsRule, CSSContainerRule, CSSLayerBlockRule, CSSLayerStatementRule, CSSImportRule, CSSFontFaceRule, CSSPageRule, CSSNamespaceRule, CSSPropertyRule, CSSKeyframeRule, CSSKeyframesRule })) expose(n, C);
const rawDecls = b => { const m = new Map(); for (const d of splitTop(stripComments(b), ';')) { const i = d.indexOf(':'); if (i > 0) m.set(lc(d.slice(0, i).trim()), [d.slice(i + 1).trim(), false]); } return m; };
const inner = r => RS.get(r).rules.map(x => '  ' + x.cssText + '\n').join('');
const group = pre => r => `@${pre}${RS.get(r).cond ? ' ' + RS.get(r).cond : ''} {\n${inner(r)}}`;
// Parses rules. Selectors that do not parse are dropped like in a browser.
function parseRules(text, sheet, parent, keyframes) {
  const s = stripComments(text), out = []; let i = 0;
  const skipTo = stops => { let d = 0, q = '', a = i; for (; i < s.length; i++) { const c = s[i]; if (c === '\\') { i++; continue; } if (q) { if (c === q || c === '\n') q = ''; continue; } if (c === '"' || c === "'") q = c; else if (!d && stops.includes(c)) break; else if (c === '(' || c === '[' || c === '{') d++; else if (c === ')' || c === ']' || c === '}') d--; } return s.slice(a, i); };
  const mk = (C, st) => out.push(new C(INTERNAL, { sheet, parent, ...st }));
  while (i < s.length) {
    if (/\s/.test(s[i])) { i++; continue; }
    if (s.startsWith('<!--', i)) { i += 4; continue; } if (s.startsWith('-->', i)) { i += 3; continue; }
    if (s[i] === '}') { i++; continue; }
    const pre = skipTo('{;').trim(), end = s[i]; i++;
    if (pre[0] === '@') {
      const m = /^@([-\w]+)\s*([\s\S]*)$/.exec(pre); if (!m) { if (end === '{') { skipTo('}'); i++; } continue; }
      const name = lc(m[1]), cond = m[2].trim().replace(/\s+/g, ' ');
      if (end !== '{') {
        if (name === 'import') { const h = /^(?:url\(\s*)?(["']?)(.*?)\1\s*\)?(?:\s+(.*))?$/.exec(cond); if (h) mk(CSSImportRule, { type: 3, href: h[2], cond: h[3] || '', text: r => `@import url("${RS.get(r).href}")${RS.get(r).cond ? ' ' + RS.get(r).cond : ''};` }); }
        else if (name === 'layer') mk(CSSLayerStatementRule, { type: 0, cond, text: () => `@layer ${cond};` });
        else if (name === 'namespace') { const h = /^(\S*?)\s*(?:url\(\s*)?["']?([^"')]*)["']?\s*\)?$/.exec(cond); mk(CSSNamespaceRule, { type: 10, cond: h?.[1] ?? '', href: h?.[2] ?? '', text: () => `@namespace ${cond};` }); }
        continue;
      }
      const body = skipTo('}'); i++;
      const kids = r => { RS.get(r).rules = parseRules(body, sheet, r, false); };
      const grp = (C, type, pre2) => { mk(C, { type, cond, text: group(pre2) }); kids(out[out.length - 1]); };
      if (name === 'media') { mk(CSSMediaRule, { type: 4, cond: normMedia(cond), text: group('media') }); kids(out[out.length - 1]); }
      else if (name === 'supports') grp(CSSSupportsRule, 12, 'supports');
      else if (name === 'container') grp(CSSContainerRule, 0, 'container');
      else if (name === 'layer') grp(CSSLayerBlockRule, 0, 'layer');
      else if (name === 'font-face') mk(CSSFontFaceRule, { type: 5, body, text: r => `@font-face ${block(r)}` });
      else if (name === 'page') mk(CSSPageRule, { type: 6, cond, body, rules: [], text: r => `@page ${cond ? cond + ' ' : ''}${block(r)}` });
      else if (name === 'property') mk(CSSPropertyRule, { type: 0, cond, body, text: () => `@property ${cond} { ${body.trim().replace(/\s+/g, ' ')} }` });
      else if (/^(-webkit-|-moz-)?keyframes$/.test(name)) { mk(CSSKeyframesRule, { type: 7, cond: cond.replace(/^["']|["']$/g, ''), text: group('keyframes') }); const r = out[out.length - 1]; RS.get(r).rules = parseRules(body, sheet, r, true); }
      continue;
    }
    if (end !== '{') continue;
    const body = skipTo('}'); i++;
    if (keyframes) { mk(CSSKeyframeRule, { type: 8, sel: pre.replace(/\bfrom\b/gi, '0%').replace(/\bto\b/gi, '100%').replace(/\s*,\s*/g, ', '), body, text: r => `${RS.get(r).sel} ${block(r)}` }); continue; }
    if (!pre || !(parent instanceof CSSStyleRule) && !validSelector(pre)) continue;
    let decls = body, nested = '';
    if (body.includes('{')) { const p = splitNested(body); decls = p[0]; nested = p[1]; }
    mk(CSSStyleRule, { type: 1, sel: pre.replace(/\s+/g, ' ').replace(/\s*,\s*/g, ', '), body: decls, rules: [], text: r => { const x = RS.get(r); return x.rules.length ? `${x.sel} {\n  ${r.style.cssText}\n${inner(r)}}` : `${x.sel} ${block(r)}`; } });
    if (nested) { const r = out[out.length - 1]; RS.get(r).rules = parseRules(nested, sheet, r, false); }
  }
  return out;
}
const validSelector = s => { try { op.query(0, s.replace(/::[-\w]+(\([^)]*\))?/g, '') .replace(/(^|[\s>+~,])(?=$|[\s>+~,])/g, '$1*') || '*'); return true; } catch { return /::|:(-webkit-|-moz-|host|part|slotted)|&/.test(s); } };
const splitNested = b => { let d = '', n = '', i = 0; while (i < b.length) { let j = i, q = '', depth = 0; for (; j < b.length; j++) { const c = b[j]; if (q) { if (c === q) q = ''; continue; } if (c === '"' || c === "'") q = c; else if (c === '(') depth++; else if (c === ')') depth--; else if (!depth && (c === ';' || c === '{')) break; } if (b[j] !== '{') { d += b.slice(i, j + 1); i = j + 1; continue; } let k = j + 1, e = 1; for (; k < b.length && e; k++) { if (b[k] === '{') e++; else if (b[k] === '}') e--; } n += b.slice(i, k); i = k; } return [d, n]; };
const insertInto = (rules, text, i, sheet, parent) => {
  i = i >>> 0; if (i > rules.length) throw err(`Failed to execute 'insertRule' on 'CSSStyleSheet': The index provided (${i}) is larger than the maximum index (${rules.length}).`, 'IndexSizeError');
  const r = parseRules(String(text), sheet, parent, false); if (r.length !== 1) throw err(`Failed to execute 'insertRule' on 'CSSStyleSheet': Failed to parse the rule '${text}'.`, 'SyntaxError');
  rules.splice(i, 0, r[0]); return i;
};
const deleteFrom = (rules, i) => { i = i >>> 0; if (i >= rules.length) throw err(`The index provided (${i}) is larger than the maximum index (${rules.length - 1}).`, 'IndexSizeError'); const [r] = rules.splice(i, 1); RS.get(r).sheet = null; RS.get(r).parent = null; };
const mediaList = (get, set) => {
  const parts = () => get() ? splitTop(get(), ',').map(s => s.trim()) : [];
  const m = new MediaList(INTERNAL, parts, set, get); return new Proxy(m, INDEXED);
};
class MediaList {
  #p; #s; #g; constructor(k, p, s, g) { illegal(k); this.#p = p; this.#s = s; this.#g = g; }
  get mediaText() { return normMedia(this.#g() || ''); } set mediaText(v) { this.#s(normMedia(v)); }
  get length() { return this.#p().length; } item(i) { return this.#p()[i >>> 0] ?? null; }
  appendMedium(m) { const p = this.#p(); m = normMedia(m); if (!p.includes(m)) this.#s([...p, m].join(', ')); }
  deleteMedium(m) { const p = this.#p(), i = p.indexOf(normMedia(m)); if (i < 0) throw err('The medium was not found.', 'NotFoundError'); p.splice(i, 1); this.#s(p.join(', ')); }
  toString() { return this.mediaText; } [Symbol.iterator]() { return this.#p()[Symbol.iterator](); }
}
expose('MediaList', MediaList);
class StyleSheet { get type() { return 'text/css'; } get href() { return SS.get(this).href; } get ownerNode() { return SS.get(this).owner; } get parentStyleSheet() { return null; } get title() { return SS.get(this).title || null; } get media() { return SS.get(this).media; } get disabled() { return SS.get(this).disabled; } set disabled(v) { SS.get(this).disabled = !!v; sheetChanged(this); } }
expose('StyleSheet', StyleSheet);
const SS = new WeakMap();
const sheetRules = sh => { const s = SS.get(sh); if (!s.rules) { if (s.owner && tag(s.owner) === 'link') { const t = op.sheetText ? op.sheetText(idOf(s.owner)) : null; if (t === null) throw err("Failed to read the 'cssRules' property from 'CSSStyleSheet': Cannot access rules", 'SecurityError'); s.text = t; } s.rules = parseRules(s.text || '', sh, null, false); } return s.rules; };
// Tells Rust that rules changed through script. `sheetSet` is optional: without it only the text of
// <style> elements reaches layout.
const sheetChanged = sh => { const s = SS.get(sh); if (s.owner) { if (op.sheetSet) op.sheetSet(idOf(s.owner), s.disabled ? '' : sheetText(sh, null)); else op.styleChanged(idOf(s.owner)); } else for (const r of s.adopters || []) adopt(r); };
// `closed` for a sheet whose rules script may not read: null stands for its own text
const sheetText = (sh, closed = '') => { try { return sheetRules(sh).map(r => r.cssText).join('\n'); } catch { return closed; } };
const adopt = root => { if (op.sheetSet) op.sheetSet(idOf(root), (adopted.get(root) || []).filter(s => !s.disabled).map(s => { const t = sheetText(s), m = s.media.mediaText; return m ? `@media ${m} {${t}}` : t; }).join('\n')); };
class CSSStyleSheet extends StyleSheet {
  constructor(o = {}, own) {
    super();
    if (o === INTERNAL) { SS.set(this, own); return; }
    let m = typeof o?.media === 'string' ? normMedia(o.media) : o?.media?.mediaText ?? '';
    SS.set(this, { href: null, owner: null, title: '', disabled: !!o?.disabled, rules: [], constructed: true, adopters: new Set(), media: mediaList(() => m, v => { m = v; }) });
  }
  get ownerRule() { return null; }
  get cssRules() { const s = SS.get(this); sheetRules(this); return s.list || (s.list = listOf(CSSRuleList, s.rules)); }
  get rules() { return this.cssRules; }
  insertRule(t, i = 0) { if (!arguments.length) throw new TypeError("Failed to execute 'insertRule' on 'CSSStyleSheet': 1 argument required, but only 0 present."); i = insertInto(sheetRules(this), t, i, this, null); sheetChanged(this); return i; }
  deleteRule(i) { deleteFrom(sheetRules(this), i); sheetChanged(this); }
  addRule(sel, style, i) { this.insertRule(`${sel} { ${style ?? ''} }`, i ?? sheetRules(this).length); return -1; }
  removeRule(i = 0) { this.deleteRule(i); }
  replaceSync(t) { const s = SS.get(this); if (!s.constructed) throw err("Can't call replaceSync on non-constructed CSSStyleSheets.", 'NotAllowedError'); s.rules.splice(0, s.rules.length, ...parseRules(String(t), this, null, false).filter(r => !(r instanceof CSSImportRule))); sheetChanged(this); }
  replace(t) { try { this.replaceSync(t); return Promise.resolve(this); } catch (e) { return Promise.reject(e); } }
}
expose('CSSStyleSheet', CSSStyleSheet);
const ownedSheet = el => {
  const s = st(el), t = tag(el), id = idOf(el);
  if (!op.isConnected(id) || !op.cspAllows(9, id, '')) { s.sheet = null; return null; }
  if (t === 'link') { if (!/(^|\s)stylesheet(\s|$)/i.test(ga(el, 'rel') || '') || !ga(el, 'href') || has(el, 'disabled') || s.loadFailed) return null; const h = absURL(ga(el, 'href')); if (!s.sheet || SS.get(s.sheet).href !== h) s.sheet = new CSSStyleSheet(INTERNAL, { href: h, owner: el, title: ga(el, 'title') || '', disabled: false, media: mediaList(() => ga(el, 'media') ?? '', v => sa(el, 'media', v)) }); return s.sheet; }
  const ty = lc(ga(el, 'type') || ''); if (ty && ty !== 'text/css') return null;
  const text = op.textContent(id) ?? '';
  if (!s.sheet || SS.get(s.sheet).text !== text) s.sheet = new CSSStyleSheet(INTERNAL, { href: null, owner: el, text, title: ga(el, 'title') || '', disabled: false, media: mediaList(() => ga(el, 'media') ?? '', v => sa(el, 'media', v)) });
  return s.sheet;
};
class StyleSheetList { #f; constructor(k, f) { illegal(k); this.#f = f; } get length() { return this.#f().length; } item(i) { return this.#f()[i >>> 0] ?? null; } [Symbol.iterator]() { return this.#f()[Symbol.iterator](); } }
expose('StyleSheetList', StyleSheetList);
const adopted = new WeakMap(), sheetLists = new WeakMap();
const adoptedArray = root => {
  const check = v => { if (!(v instanceof CSSStyleSheet)) throw new TypeError("Failed to convert value to 'CSSStyleSheet'."); if (!SS.get(v).constructed) throw err("Can't adopt non-constructed stylesheets.", 'NotAllowedError'); SS.get(v).adopters.add(root); return v; };
  let a = adopted.get(root); if (a && a.proxy) return a;
  const arr = []; adopted.set(root, arr);
  arr.proxy = new Proxy(arr, { set(t, k, v) { if (typeof k === 'string' && /^\d+$/.test(k)) check(v); t[k] = v; if (k === 'length' || /^\d+$/.test(String(k))) adopt(root); return true; } });
  Object.defineProperty(arr, 'proxy', { enumerable: false }); arr.check = check; Object.defineProperty(arr, 'check', { enumerable: false });
  return arr;
};
const sheetMixin = {
  get adoptedStyleSheets() { return adoptedArray(this).proxy; },
  set adoptedStyleSheets(v) { const a = adoptedArray(this), n = [...v]; n.forEach(a.check); a.splice(0, a.length, ...n); adopt(this); },
  get styleSheets() { let l = sheetLists.get(this); if (!l) sheetLists.set(this, l = listOf(StyleSheetList, () => descend(this, 'style,link').map(ownedSheet).filter(Boolean))); return l; },
};
def(Document.prototype, sheetMixin);
if (G.ShadowRoot) def(G.ShadowRoot.prototype, sheetMixin);

// ---------- geometry ----------
class DOMRectReadOnly {
  #r; constructor(x = 0, y = 0, w = 0, h = 0) { this.#r = [+x, +y, +w, +h]; }
  static fromRect(o = {}) { return new this(o.x, o.y, o.width, o.height); }
  static { R.rect = r => r.#r; }
  get x() { return this.#r[0]; } get y() { return this.#r[1]; } get width() { return this.#r[2]; } get height() { return this.#r[3]; }
  get top() { return Math.min(this.y, this.y + this.height); } get bottom() { return Math.max(this.y, this.y + this.height); }
  get left() { return Math.min(this.x, this.x + this.width); } get right() { return Math.max(this.x, this.x + this.width); }
  toJSON() { const { x, y, width, height, top, right, bottom, left } = this; return { x, y, width, height, top, right, bottom, left }; }
}
class DOMRect extends DOMRectReadOnly {}
['x', 'y', 'width', 'height'].forEach((k, i) => Object.defineProperty(DOMRect.prototype, k, { get() { return R.rect(this)[i]; }, set(v) { R.rect(this)[i] = +v; }, enumerable: true, configurable: true }));
if (!G.DOMRect) { expose('DOMRectReadOnly', DOMRectReadOnly); expose('DOMRect', DOMRect); }
class DOMRectList { #a; constructor(k, a) { illegal(k); this.#a = a; } get length() { return this.#a.length; } item(i) { return this.#a[i >>> 0] ?? null; } [Symbol.iterator]() { return this.#a[Symbol.iterator](); } }
expose('DOMRectList', DOMRectList);
const mkRect = (x, y, w, h) => new G.DOMRect(x, y, w, h);
const scrollPos = () => I.scrollPos ? I.scrollPos() : [+G.scrollX || 0, +G.scrollY || 0];
const pageRect = el => { const r = op.rect(idOf(el)); return r || [0, 0, 0, 0]; };
const rendered = r => r[2] !== 0 || r[3] !== 0 || r[0] !== 0 || r[1] !== 0;
const px = (el, p) => parseFloat(op.computed(idOf(el), p)) || 0;
const isRootish = el => { const d = el.ownerDocument; return el === d.documentElement ? 1 : el === d.body && d.compatMode === 'BackCompat' ? 2 : 0; };
const contentExtent = (el, axis) => Math.round(op.extent(idOf(isRootish(el) ? el.ownerDocument.documentElement : el))[axis]); // what can be scrolled to
const elScroll = el => { if (I.far !== undefined) return I.far('elScroll', idOf(el)); const s = st(el); return s.scroll || (s.scroll = [0, 0]); };
const setScroll = (el, x, y) => {
  if (I.far !== undefined) { I.far('setScroll', idOf(el), x ?? null, y ?? null); return; }
  if (isRootish(el)) { G.scrollTo?.(x ?? scrollPos()[0], y ?? scrollPos()[1]); return; }
  const s = elScroll(el), o = [s[0], s[1]];
  if (x !== null) s[0] = Math.max(0, Math.min(+x || 0, el.scrollWidth - el.clientWidth)); if (y !== null) s[1] = Math.max(0, Math.min(+y || 0, el.scrollHeight - el.clientHeight));
  if (s[0] || s[1]) scrolled.add(el); else scrolled.delete(el);
  if (o[0] !== s[0] || o[1] !== s[1]) { op.scrollAt(idOf(el), s[0], s[1]); task(() => fire(el, 'scroll')); rl.hooks.geometry(); }
};
const scrolled = new Set(); // boxes that are not at their start
const keepScroll = () => { for (const el of [...scrolled]) if (op.isConnected(idOf(el))) setScroll(el, ...elScroll(el)); else scrolled.delete(el); };
const SCROLLS = /^(auto|scroll|hidden)$/;
const scrollArgs = a => a.length === 1 ? (a[0] && typeof a[0] === 'object' ? [a[0].left ?? null, a[0].top ?? null] : [null, null]) : [a[0], a[1]];
// Border box in the window. Scroll positions, position fixed and sticky are in it, see geometry.rs.
const viewRect = el => op.windowRect(idOf(el));
const outer = e => { const p = e.parentNode; return p && p.nodeType === 11 ? p.host ?? null : p && p.nodeType === 1 ? p : null; }; // also out of a shadow root
const intoView = (el, b, n) => {
  if (!op.isConnected(idOf(el))) return; const H = G.innerHeight || 0, W = G.innerWidth || 0;
  const f = (pos, size, view, mode) => mode === 'start' ? pos : mode === 'end' ? pos + size - view : mode === 'center' || mode === 'needed' && (pos < 0 || pos + size > view) ? pos + size / 2 - view / 2 : mode === 'needed' ? 0 : pos < 0 ? pos : pos + size > view ? Math.min(pos, pos + size - view) : 0;
  let pinned = false; // a fixed box does not move with the window
  for (let e = el, p; (p = outer(e)); e = p) { // boxes that scroll, from the inside out
    if (op.computed(idOf(e), 'position') === 'fixed') { pinned = true; break; }
    if (p === el.ownerDocument.body || isRootish(p)) break;
    if (!SCROLLS.test(op.computed(idOf(p), 'overflow-x')) && !SCROLLS.test(op.computed(idOf(p), 'overflow-y'))) continue;
    const q = viewRect(p), m = viewRect(el);
    setScroll(p, p.scrollLeft + f(m[0] - q[0] - p.clientLeft, m[2], p.clientWidth, n), p.scrollTop + f(m[1] - q[1] - p.clientTop, m[3], p.clientHeight, b));
  }
  if (pinned) return; const r = viewRect(el), [sx, sy] = scrollPos();
  I.scrollTo(Math.max(0, sx + f(r[0], r[2], W, n)), Math.max(0, sy + f(r[1], r[3], H, b)));
};
def(Element.prototype, {
  getBoundingClientRect() { return mkRect(...viewRect(this)); },
  getClientRects() { const l = op.isConnected(idOf(this)) ? op.windowRect(idOf(this), true) : []; return listOf(DOMRectList, (l.length > 1 ? l.slice(1) : l).map(r => mkRect(...r))); },
  get clientWidth() { if (isRootish(this)) return G.innerWidth || 0; const r = pageRect(this); return r[2] ? Math.max(0, Math.round(r[2] - px(this, 'border-left-width') - px(this, 'border-right-width'))) : 0; },
  get clientHeight() { if (isRootish(this)) return G.innerHeight || 0; const r = pageRect(this); return r[3] ? Math.max(0, Math.round(r[3] - px(this, 'border-top-width') - px(this, 'border-bottom-width'))) : 0; },
  get clientTop() { return Math.round(px(this, 'border-top-width')); }, get clientLeft() { return Math.round(px(this, 'border-left-width')); },
  get scrollWidth() { return isRootish(this) ? Math.max(G.innerWidth || 0, contentExtent(this, 0)) : rendered(pageRect(this)) ? Math.max(this.clientWidth, contentExtent(this, 0)) : 0; },
  get scrollHeight() { return isRootish(this) ? Math.max(G.innerHeight || 0, contentExtent(this, 1)) : rendered(pageRect(this)) ? Math.max(this.clientHeight, contentExtent(this, 1)) : 0; },
  get scrollTop() { return isRootish(this) ? scrollPos()[1] : elScroll(this)[1]; }, set scrollTop(v) { setScroll(this, null, v); },
  get scrollLeft() { return isRootish(this) ? scrollPos()[0] : elScroll(this)[0]; }, set scrollLeft(v) { setScroll(this, v, null); },
  scrollTo(...a) { const [x, y] = scrollArgs(a); setScroll(this, x, y); }, scroll(...a) { const [x, y] = scrollArgs(a); setScroll(this, x, y); },
  scrollBy(...a) { const [x, y] = scrollArgs(a); setScroll(this, this.scrollLeft + (+x || 0), this.scrollTop + (+y || 0)); },
  scrollIntoView(o) {
    const b = o === false ? 'end' : o && typeof o === 'object' ? o.block || 'start' : 'start', n = o && typeof o === 'object' ? o.inline || 'nearest' : 'nearest'; intoView(this, b, n);
  },
  scrollIntoViewIfNeeded(c = true) { const m = c ? 'needed' : 'nearest'; intoView(this, m, m); },
  checkVisibility(o = {}) { if (!op.isConnected(idOf(this))) return false; for (let e = this, from = null; e; from = e, e = e.parentElement) if (op.computed(idOf(e), 'display') === 'none' || from && (op.computed(idOf(e), 'content-visibility') === 'hidden' || isHTML(e, 'details') && !has(e, 'open') && from !== [...e.children].find(c => tag(c) === 'summary'))) return false; if ((o.visibilityProperty || o.checkVisibilityCSS) && /hidden|collapse/.test(op.computed(idOf(this), 'visibility'))) return false; if (o.opacityProperty || o.checkOpacity) for (let e = this; e; e = e.parentElement) if (op.computed(idOf(e), 'opacity') === '0') return false; return true; },
});

// ---------- live collections ----------
const HC = G.HTMLCollection;
// `list` returns nodes. Lists are cached until the tree or an attribute changes.
const collProxy = (C, list, extra) => I.collection(null, list, C, { conv: null, ...extra });
const L = c => I.itemsOf(c);
const byName = list => k => k === '' ? undefined : list().find(e => ga(e, 'id') === k || ga(e, 'name') === k);
const cachedColl = (el, key, list) => { const s = st(el); s.colls ||= {}; return s.colls[key] ||= collProxy(HC, list, { named: byName(list) }); };
const subList = (name, Base, props) => { const C = { [name]: class extends Base {} }[name]; def(C.prototype, props); return expose(name, C); };
const RadioNodeList = subList('RadioNodeList', G.NodeList, {
  get value() { return L(this).find(e => e.type === 'radio' && e.checked)?.value ?? ''; }, set value(v) { const e = this.s.get().find(x => x.type === 'radio' && x.value === String(v)); if (e) e.checked = true; },
});
const formNamed = list => k => { const f = () => list().filter(e => ga(e, 'id') === k || ga(e, 'name') === k), m = k ? f() : []; return !m.length ? undefined : m.length === 1 ? m[0] : collProxy(RadioNodeList, f, { name: false }); };
const HTMLFormControlsCollection = subList('HTMLFormControlsCollection', HC, {});
const HTMLOptionsCollection = subList('HTMLOptionsCollection', HC, {
  get selectedIndex() { return this.s.select.selectedIndex; }, set selectedIndex(v) { this.s.select.selectedIndex = v; }, add(o, b) { this.s.select.add(o, b); }, remove(i) { this.s.select.remove(i); },
});
const optionsColl = sel => { const l = () => optionsOf(sel), setLength = n => { const o = l(); for (let i = o.length; i > n; i--) o[i - 1].remove(); for (let i = o.length; i < n; i++) sel.appendChild(G.document.createElement('option')); };
  return collProxy(HTMLOptionsCollection, l, { select: sel, named: byName(l), setLength, set(i, v) { const o = l(); if (v === null) o[i]?.remove(); else if (o[i]) o[i].replaceWith(v); else { setLength(i); sel.appendChild(v); } } }); };

// ---------- events some pages construct ----------
const evClass = (name, Base, fields) => { if (G[name]) return G[name]; const V = new WeakMap(); const C = { [name]: class extends Base { constructor(t, i = {}) { super(t, i); const v = {}; for (const k in fields) v[k] = i?.[k] ?? fields[k]; V.set(this, v); } } }[name]; for (const k in fields) refl(C, k, { get() { return V.get(this)[k]; } }); return expose(name, C); };
const SubmitEvent = evClass('SubmitEvent', Event, { submitter: null }), FormDataEvent = evClass('FormDataEvent', Event, { formData: null }), ToggleEvent = evClass('ToggleEvent', Event, { oldState: '', newState: '' });

// ---------- HTMLElement ----------
const CE = { byName: new Map(), byCtor: new Map(), when: new Map(), sel: '', roots: new Set() };
const DONE = Symbol('constructed');
let fresh = null; // definition of the element that is being made by `new X()`
I.constructElement = nt => {
  const d = CE.byCtor.get(nt); if (!d) return null;
  if (d.stack.length) { const el = d.stack[d.stack.length - 1]; if (el === DONE) throw new TypeError('This instance is already constructed'); Object.setPrototypeOf(el, nt.prototype); d.stack[d.stack.length - 1] = DONE; return el; }
  fresh = d; return op.createElement(d.local);
};
class HTMLElement extends Element { constructor() { super(); if (fresh !== null) { const d = fresh; fresh = null; const s = st(this); s.def = d; s.ce = 'custom'; op.setState(idOf(this), 8, 8); if (d.name !== d.local) s.is = d.name; } } }
I.HTMLElement = HTMLElement;
expose('HTMLElement', HTMLElement);
// Element classes are made on first use, when a script meets such an element or reads the name on window: most pages need few of them.
// Name without HTML...Element, then its tags
const HTML_SPEC = ' Anchor/a/ Area/area/ BR/br/ Base/base/ Body/body/ Button/button/ Canvas/canvas/ DList/dl/ Data/data/ DataList/datalist/ Details/details/ Dialog/dialog/ Directory/dir/ Div/div/ Embed/embed/ FieldSet/fieldset/ Font/font/ Form/form/ Frame/frame/ FrameSet/frameset/ HR/hr/ Head/head/ Heading/h1/h2/h3/h4/h5/h6/ Html/html/ IFrame/iframe/ Image/img/ Input/input/ LI/li/ Label/label/ Legend/legend/ Link/link/ Map/map/ Marquee/marquee/ Media/ Menu/menu/ Meta/meta/ Meter/meter/ Mod/ins/del/ OList/ol/ Object/object/ OptGroup/optgroup/ Option/option/ Output/output/ Paragraph/p/ Param/param/ Picture/picture/ Pre/pre/listing/xmp/ Progress/progress/ Quote/q/blockquote/ Script/script/ Select/select/ Slot/slot/ Source/source/ Span/span/ Style/style/ TableCaption/caption/ TableCell/td/th/ TableCol/col/colgroup/ Table/table/ TableRow/tr/ TableSection/tbody/thead/tfoot/ Template/template/ TextArea/textarea/ Time/time/ Title/title/ Track/track/ UList/ul/ Unknown/ Audio/audio/ Video/video/ ';
const TAG = /^[a-zA-Z0-9]+$/, nameOf = (spec, t) => { const i = TAG.test(t) ? spec.indexOf('/' + t + '/') : -1; if (i < 0) return null; const a = spec.lastIndexOf(' ', i) + 1; return spec.slice(a, spec.indexOf('/', a)); };
const setups = new Map(), early = I.earlyClasses;
/** Members of a class that is not made yet. They are added in this order when it is. */
const on = (name, f) => { const l = setups.get(name); if (l) l.push(f); else setups.set(name, [f]); };
const newClass = (name, Base) => { const C = { [name]: class extends Base {} }[name]; Real.defineProperty(C.prototype, Symbol.toStringTag, { value: name, configurable: true }); if (I.platformClass) I.platformClass(C); else early.push(C); return C; };
const H = new Proxy({ HTMLElement }, { get(made, name) {
  let C = made[name]; if (C !== undefined) return C;
  made[name] = C = newClass(name, name === 'HTMLAudioElement' || name === 'HTMLVideoElement' ? H.HTMLMediaElement : HTMLElement);
  const l = setups.get(name); if (l) { setups.delete(name); for (let i = 0; i < l.length; i++) l[i](C); } return C;
} });
reflect(HTMLElement, { str: 'title lang accessKey nonce', bool: 'inert autofocus', nstr: [] });
const ENUMS = {
  HTMLElement: { dir: ['ltr rtl auto'], enterKeyHint: ['enter done go next previous search send'], inputMode: ['none text tel url email numeric decimal search'] },
};
for (const k in ENUMS.HTMLElement) refl(HTMLElement, k, R.enm(lc(k), ENUMS.HTMLElement[k][0].split(' ')));
const datasetOf = el => { const s = st(el); if (s.dataset) return s.dataset; const at = k => 'data-' + k.replace(/[A-Z]/g, c => '-' + c.toLowerCase());
  const keys = () => { const a = op.attrs(idOf(el)), o = []; for (let i = 0; i < a.length; i += 3) if (a[i].startsWith('data-') && !/[A-Z]/.test(a[i])) o.push(a[i].slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())); return o; };
  return s.dataset = new Proxy(Object.create(G.DOMStringMap.prototype), {
    get(t, k) { if (typeof k !== 'string') return Reflect.get(t, k); return ga(el, at(k)) ?? Reflect.get(t, k); },
    set(t, k, v) { k = String(k); if (/-[a-z]/.test(k)) throw err(`Failed to set a named property on 'DOMStringMap': '${k}' is not a valid property name.`, 'SyntaxError'); sa(el, at(k), v); return true; },
    has(t, k) { return typeof k === 'string' && has(el, at(k)) || k in t; }, deleteProperty(t, k) { if (typeof k === 'string') ra(el, at(k)); return true; }, ownKeys: () => keys(),
    getOwnPropertyDescriptor(t, k) { const v = typeof k === 'string' ? ga(el, at(k)) : null; return v === null ? undefined : { value: v, writable: true, enumerable: true, configurable: true }; },
  }); };
if (!G.DOMStringMap) expose('DOMStringMap', class DOMStringMap { constructor(k) { illegal(k); } });
const BLOCK = new Set('address article aside blockquote body center dd details dialog dir div dl dt fieldset figcaption figure footer form frameset h1 h2 h3 h4 h5 h6 header hgroup hr html legend li listing main menu nav ol optgroup option p plaintext pre search section summary ul xmp table caption tbody thead tfoot tr'.split(' '));
const NOTEXT = new Set('script style noscript template head title meta link textarea select audio video canvas iframe object svg datalist'.split(' '));
const innerTextOf = root => {
  const out = []; // strings, or numbers = required line breaks
  const up = []; let c, pre; // the elements around `c`: a list instead of recursion, because pages choose the depth
  let turn = '', seen = true, last = ' '; // text-transform, visibility, and the letter before
  const cased = s => turn === 'uppercase' ? s.toUpperCase() : turn === 'lowercase' ? s.toLowerCase() : s.replace(/\p{L}[\p{L}\p{M}\p{N}'\u2019]*/gu, (w, at) => (at ? /[\p{L}\p{N}'\u2019]/u.test(s[at - 1]) : /[\p{L}\p{N}'\u2019]/u.test(last)) ? w : w[0].toUpperCase() + w.slice(1));
  const visit = id => {
    const t = op.nodeType(id);
    if (t === 3) { if (!seen) return; const d = op.data(id), s = turn ? cased(d) : d; if (d) last = d[d.length - 1]; out.push(pre ? s : s.replace(/[ \t\n\r\f]+/g, ' ')); return; }
    if (t !== 1 && t !== 11) return;
    const l = t === 1 ? op.local(id) : ''; if (l === 'br') { if (seen) out.push('\n'); last = ' '; return; } if (NOTEXT.has(l)) return;
    let disp = '', white = '', shown = seen, turned = turn;
    if (t === 1) { const look = op.textLook(id); disp = look[0] || ''; if (disp === 'none' || op.getAttr(id, 'hidden') !== null && !disp) return; white = look[1] || (l === 'pre' ? 'pre' : ''); shown = !look[2] || look[2] === 'visible'; turned = look[3] === 'none' ? '' : look[3] || ''; }
    const p = white ? /^(pre|pre-wrap|break-spaces|pre-line)/.test(white) : pre;
    const block = disp ? /^(block|flex|grid|list-item|table|flow-root|table-row|table-caption|-webkit-box)$/.test(disp) : BLOCK.has(l);
    const n = !shown ? 0 : l === 'p' ? 2 : block ? 1 : 0; if (n) out.push(n); if (block) last = ' ';
    up.push({ next: c, pre, turn, seen, n, tab: shown && (disp === 'table-cell' || !disp && (l === 'td' || l === 'th')) && c !== -1, host }); c = op.first(id); host = t === 1 && op.shadow(id) >= 0; pre = p; turn = turned; seen = shown;
  };
  let host = op.shadow(idOf(root)) >= 0; // of an element with a shadow tree only what has a slot there is shown
  c = op.first(idOf(root)); if (c !== -1) { const look = op.textLook(idOf(root)); pre = /^pre/.test(look[1] || ''); seen = !look[2] || look[2] === 'visible'; turn = look[3] === 'none' ? '' : look[3] || ''; }
  for (;;) {
    if (c !== -1) { const id = c; c = op.next(id); if (!host || I.slotFor(id) >= 0) visit(id); continue; }
    if (!up.length) break; const u = up.pop(); if (u.tab) out.push('\t'); if (u.n) out.push(u.n); c = u.next; pre = u.pre; turn = u.turn; seen = u.seen; host = u.host;
  }
  // `end` is the last letter so far. Looking at it in the text itself would copy the whole text for every piece.
  const parts = []; let req = 0, end = '';
  const cutSpaces = () => { while (parts.length) { const p = parts[parts.length - 1]; let n = p.length; while (n && p[n - 1] === ' ') n--; if (n) { parts[parts.length - 1] = p.slice(0, n); return; } parts.pop(); } };
  for (const x of out) {
    if (typeof x === 'number') { req = Math.max(req, x); continue; }
    let y = x;
    if (req) { if (y === ' ' || y === '') continue; if (end) { cutSpaces(); parts.push('\n'.repeat(req)); end = '\n'; } y = y.replace(/^ /, ''); req = 0; } else if (!end || /\s/.test(end)) y = y.replace(/^ /, '');
    if (y) { parts.push(y); end = y[y.length - 1]; }
  }
  const s = parts.join('');
  return s.replace(/ +\n/g, '\n').replace(/ $/, '');
};
const textFragment = (el, v) => { const d = el.ownerDocument || G.document, f = d.createDocumentFragment(); String(v).split(/\r\n|\r|\n/).forEach((x, i) => { if (i) f.appendChild(d.createElement('br')); if (x) f.appendChild(d.createTextNode(x)); }); return f; };
const isDisabled = el => { if (!/^(button|input|select|textarea|optgroup|option|fieldset)$/.test(tag(el)) && !st(el).def?.formAssociated) return false; if (has(el, 'disabled')) return true; if (tag(el) === 'option') { const p = el.parentElement; return isHTML(p, 'optgroup') && has(p, 'disabled'); } for (let f = el.parentElement; f; f = f.parentElement) if (isHTML(f, 'fieldset') && has(f, 'disabled')) { const lg = [...f.children].find(c => isHTML(c, 'legend')); if (!lg || !lg.contains(el)) return true; } return false; };
const focusable = el => { if (!op.isConnected(idOf(el)) || isDisabled(el)) return false; const t = tag(el); if (parseIntAttr(ga(el, 'tabindex')) !== null) return true; if (t === 'input') return el.type !== 'hidden'; if (t === 'a' || t === 'area') return has(el, 'href'); return /^(button|select|textarea|i?frame|summary)$/.test(t) || t === 'dialog' && has(el, 'open') || el.isContentEditable === true || (t === 'audio' || t === 'video') && has(el, 'controls'); };
const curActive = () => { const a = I.page.active; return a >= 0 && op.isConnected(a) ? N(a) : null; };
I.focusElement = el => {
  if (I.far !== undefined) { I.far('focus', el ? idOf(el) : -1); return; }
  const o = curActive(), F = G.FocusEvent; if (o === el || el && !focusable(el)) return;
  I.setActive(null);
  if (o) { I.beforeBlur?.(o); fire(o, 'blur', { ctor: F, relatedTarget: el, composed: true }); fire(o, 'focusout', { ctor: F, relatedTarget: el, bubbles: true, composed: true }); }
  if (!el || I.page.active !== -1) return;
  I.setActive(el); fire(el, 'focus', { ctor: F, relatedTarget: o, composed: true });
  if (curActive() === el) fire(el, 'focusin', { ctor: F, relatedTarget: o, bubbles: true, composed: true });
};
const focusMixin = {
  get tabIndex() { const n = parseIntAttr(ga(this, 'tabindex')); return n ?? (focusable(this) || /^(button|input|select|textarea|i?frame)$/.test(tag(this)) ? 0 : -1); }, set tabIndex(v) { sa(this, 'tabindex', String(toLong(v))); },
  focus() { I.focusElement(this); }, blur() { if (curActive() === this) I.focusElement(null); }, get dataset() { return datasetOf(this); }, get style() { return inlineStyle(this); }, set style(v) { inlineStyle(this).cssText = v; },
};
def(HTMLElement.prototype, focusMixin);
const popOpen = el => !!st(el).popover;
def(HTMLElement.prototype, {
  get hidden() { const v = ga(this, 'hidden'); return v === null ? false : lc(v) === 'until-found' ? 'until-found' : true; }, set hidden(v) { v === 'until-found' ? sa(this, 'hidden', v) : v ? sa(this, 'hidden', '') : ra(this, 'hidden'); },
  get draggable() { const v = ga(this, 'draggable'); return v === 'true' || v !== 'false' && (tag(this) === 'img' || tag(this) === 'a' && has(this, 'href')); }, set draggable(v) { sa(this, 'draggable', String(!!v)); },
  get spellcheck() { return ga(this, 'spellcheck') !== 'false'; }, set spellcheck(v) { sa(this, 'spellcheck', String(!!v)); },
  get translate() { for (let e = this; e; e = e.parentElement) { const v = ga(e, 'translate'); if (v === 'no') return false; if (v === 'yes' || v === '') return true; } return true; }, set translate(v) { sa(this, 'translate', v ? 'yes' : 'no'); },
  get contentEditable() { const v = ga(this, 'contenteditable'); if (v === null) return 'inherit'; const l = lc(v); return l === '' || l === 'true' ? 'true' : l === 'false' || l === 'plaintext-only' ? l : 'inherit'; },
  set contentEditable(v) { v = lc(String(v)); if (v === 'inherit') ra(this, 'contenteditable'); else if (/^(true|false|plaintext-only)$/.test(v)) sa(this, 'contenteditable', v); else throw err(`The value provided ('${v}') is not one of 'true', 'false', 'plaintext-only', or 'inherit'.`, 'SyntaxError'); },
  get isContentEditable() { for (let e = this; e && e.nodeType === 1; e = e.parentElement) { const v = ga(e, 'contenteditable'); if (v !== null) { const l = lc(v); if (l === 'false') return false; if (l === '' || l === 'true' || l === 'plaintext-only') return true; } } return this.ownerDocument?.designMode === 'on'; },
  get innerText() { return op.isConnected(idOf(this)) && op.computed(idOf(this), 'display') !== 'none' ? innerTextOf(this) : this.textContent; }, set innerText(v) { this.replaceChildren(textFragment(this, v ?? '')); },
  get outerText() { return this.innerText; }, set outerText(v) { if (!this.parentNode) throw err('The element has no parent.', 'NoModificationAllowedError'); const f = textFragment(this, v); if (!f.firstChild) f.appendChild(this.ownerDocument.createTextNode('')); this.replaceWith(f); },
  get accessKeyLabel() { return ''; },
  click() { if (isDisabled(this) || st(this).clicking) return; st(this).clicking = true; try { const E = G.PointerEvent || G.MouseEvent || Event; this.dispatchEvent(new E('click', { bubbles: true, cancelable: true, composed: true, view: G, detail: 1, pointerId: -1 })); } finally { st(this).clicking = false; } },
  attachInternals() { const s = st(this); if (!s.def || s.def.disableInternals) throw err("Failed to execute 'attachInternals' on 'HTMLElement': Unable to attach ElementInternals to non-custom elements.", 'NotSupportedError'); if (s.internals) throw err('ElementInternals for the specified element was already attached.', 'NotSupportedError'); return s.internals = new (internals().ElementInternals)(INTERNAL, this); },
  get offsetWidth() { return Math.round(pageRect(this)[2]); }, get offsetHeight() { return Math.round(pageRect(this)[3]); },
  get offsetParent() { if (tag(this) === 'body' || !rendered(pageRect(this)) || op.computed(idOf(this), 'position') === 'fixed') return null; const stat = op.computed(idOf(this), 'position') || 'static'; for (let e = this.parentElement; e; e = e.parentElement) { if (tag(e) === 'body' || tag(e) === 'frameset') return e; if ((op.computed(idOf(e), 'position') || 'static') !== 'static') return e; if (stat === 'static' && /^(td|th|table)$/.test(tag(e))) return e; } return null; },
  get offsetTop() { return offsetOf(this, 1); }, get offsetLeft() { return offsetOf(this, 0); },
  get popover() { const v = ga(this, 'popover'); return v === null ? null : /^(|auto)$/i.test(v) ? 'auto' : /^hint$/i.test(v) ? 'hint' : 'manual'; }, set popover(v) { v == null ? ra(this, 'popover') : sa(this, 'popover', v); },
  showPopover() { if (I.far !== undefined) { I.far('popover', idOf(this), true); return; } if (this.popover === null) throw err('Not supported on elements that do not have a valid value for the popover attribute.', 'NotSupportedError'); if (!this.isConnected) throw err('Invalid on disconnected popover elements.', 'InvalidStateError'); if (popOpen(this)) return; if (!fire(this, 'beforetoggle', { ctor: ToggleEvent, cancelable: true, oldState: 'closed', newState: 'open' })) return; if (this.popover === 'auto') { for (const p of [...openPops]) if (p !== this && !p.contains(this) && p.popover === 'auto') p.hidePopover(); } st(this).popover = true; op.setState(idOf(this), 2048, 2048); openPops.add(this); onTop(this); task(() => fire(this, 'toggle', { ctor: ToggleEvent, oldState: 'closed', newState: 'open' })); },
  hidePopover() { if (I.far !== undefined) { I.far('popover', idOf(this), false); return; } if (this.popover === null) throw err('Not supported on elements that do not have a valid value for the popover attribute.', 'NotSupportedError'); if (!popOpen(this)) return; fire(this, 'beforetoggle', { ctor: ToggleEvent, oldState: 'open', newState: 'closed' }); st(this).popover = false; op.setState(idOf(this), 2048, 0); openPops.delete(this); layers.delete(this); task(() => fire(this, 'toggle', { ctor: ToggleEvent, oldState: 'open', newState: 'closed' })); },
  togglePopover(f) { if (typeof f === 'object' && f) f = f.force; const o = popOpen(this); if (o && f !== true) this.hidePopover(); else if (!o && f !== false) this.showPopover(); return popOpen(this); },
});
const openPops = new Set();
// Dialogs and popovers in the order in which they were opened: Escape closes the last one that takes it
const layers = new Set(), onTop = el => { layers.delete(el); layers.add(el); };
const escape = () => {
  for (const el of [...layers].reverse()) {
    if (openPops.has(el)) { if (el.popover === 'manual') continue; el.hidePopover(); return; }
    if (!el.isConnected || !el.open) { layers.delete(el); continue; }
    const by = lc(ga(el, 'closedby') || ''), asked = by === 'any' || by === 'closerequest';
    if (asked || st(el).modal) { if (by !== 'none') el.requestClose(''); return; }
  }
};
const offsetOf = (el, i) => { const p = el.offsetParent, r = pageRect(el); if (!p || tag(p) === 'body' && (op.computed(idOf(p), 'position') || 'static') === 'static') return Math.round(r[i]); return Math.round(r[i] - pageRect(p)[i] - px(p, i ? 'border-top-width' : 'border-left-width')); };
// ---------- URL-bearing elements ----------
const urlParts = { protocol: 1, username: 2, password: 3, host: 4, hostname: 5, port: 6, pathname: 7, search: 8, hash: 9 };
for (const n of ['HTMLAnchorElement', 'HTMLAreaElement']) on(n, () => {
  const C = H[n];
  const parse = el => { const v = ga(el, 'href'); return v === null ? null : op.urlParse(v, G.document.baseURI); };
  reflect(C, { str: 'target download ping rel hreflang type', url: 'href', enm: [] });
  refl(C, 'referrerPolicy', R.str('referrerpolicy')); refl(C, 'origin', { get() { return parse(this)?.[10] ?? ''; } });
  for (const p in urlParts) refl(C, p, { get() { return parse(this)?.[urlParts[p]] ?? (p === 'protocol' ? ':' : ''); }, set(v) { const r = parse(this); if (!r) return; const n = op.urlSet(r[0], p, String(v)); if (n) sa(this, 'href', n[0]); } });
  Real.defineProperty(C.prototype, 'toString', { value: function toString() { return this.href; }, writable: true, configurable: true });
});
on('HTMLAnchorElement', () => { def(H.HTMLAnchorElement.prototype, { get text() { return this.textContent; }, set text(v) { this.textContent = v; } }); });
const TL = G.DOMTokenList && I.tokenList;
const RELS = 'alternate dns-prefetch icon manifest modulepreload next preconnect prefetch preload search stylesheet'.split(' ');
const SANDBOX = 'allow-downloads allow-forms allow-modals allow-orientation-lock allow-pointer-lock allow-popups allow-popups-to-escape-sandbox allow-presentation allow-same-origin allow-scripts allow-storage-access-by-user-activation allow-top-navigation allow-top-navigation-by-user-activation allow-top-navigation-to-custom-protocols'.split(' ');
if (TL) { const rl2 = (C, p, a, sup) => refl(C, p, { get() { const s = st(this); return s['tl' + p] ||= TL(this, a, sup); }, set(v) { sa(this, a, v); } }); for (const n of ['HTMLAnchorElement', 'HTMLAreaElement', 'HTMLLinkElement', 'HTMLFormElement']) on(n, () => rl2(H[n], 'relList', 'rel', n === 'HTMLLinkElement' ? RELS : ['noreferrer', 'noopener', 'opener'])); on('HTMLIFrameElement', () => rl2(H.HTMLIFrameElement, 'sandbox', 'sandbox', SANDBOX)); on('HTMLOutputElement', () => rl2(H.HTMLOutputElement, 'htmlFor', 'for')); on('HTMLLinkElement', () => rl2(H.HTMLLinkElement, 'sizes', 'sizes')); }
const A = (n, m) => reflect(H[n], m);
on('HTMLAnchorElement', () => { A('HTMLAnchorElement', { str: 'charset coords name rev shape' }); }); on('HTMLAreaElement', () => { A('HTMLAreaElement', { str: 'alt coords shape', bool: 'noHref' }); });
on('HTMLBRElement', () => { A('HTMLBRElement', { str: 'clear' }); }); on('HTMLBaseElement', () => { A('HTMLBaseElement', { str: 'target' }); refl(H.HTMLBaseElement, 'href', { get() { const v = ga(this, 'href'); return v === null ? G.document.baseURI : op.urlParse(v, G.document.URL)?.[0] ?? v; }, set(v) { sa(this, 'href', v); } }); });
on('HTMLBodyElement', () => { A('HTMLBodyElement', { str: 'text link vLink aLink bgColor background' }); }); on('HTMLDataElement', () => { A('HTMLDataElement', { str: 'value' }); }); on('HTMLDivElement', () => { A('HTMLDivElement', { str: 'align' }); }); on('HTMLHeadingElement', () => { A('HTMLHeadingElement', { str: 'align' }); }); on('HTMLParagraphElement', () => { A('HTMLParagraphElement', { str: 'align' }); });
on('HTMLEmbedElement', () => { A('HTMLEmbedElement', { url: 'src', str: 'type width height align name' }); }); on('HTMLFontElement', () => { A('HTMLFontElement', { str: 'color face size' }); }); on('HTMLHRElement', () => { A('HTMLHRElement', { str: 'align color size width', bool: 'noShade' }); }); on('HTMLHtmlElement', () => { A('HTMLHtmlElement', { str: 'version' }); });
on('HTMLIFrameElement', () => { A('HTMLIFrameElement', { url: 'src longDesc', str: 'srcdoc name allow width height align scrolling frameBorder marginHeight marginWidth referrerPolicy', bool: 'allowFullscreen' }); refl(H.HTMLIFrameElement, 'loading', R.enm('loading', ['lazy', 'eager'], 'eager')); });
on('HTMLFrameElement', () => { A('HTMLFrameElement', { url: 'src longDesc', str: 'name scrolling frameBorder marginHeight marginWidth', bool: 'noResize' }); });
on('HTMLFrameSetElement', () => { A('HTMLFrameSetElement', { str: 'cols rows' }); I.defineHandlers(H.HTMLFrameSetElement.prototype, I.windowHandlers); });
on('HTMLImageElement', () => { A('HTMLImageElement', { url: 'src longDesc lowsrc', str: 'alt srcset sizes useMap referrerPolicy name align border', bool: 'isMap', ulong: 'hspace vspace', nstr: 'crossOrigin' }); refl(H.HTMLImageElement, 'loading', R.enm('loading', ['lazy', 'eager'], 'eager')); refl(H.HTMLImageElement, 'decoding', R.enm('decoding', ['sync', 'async', 'auto'], 'auto')); refl(H.HTMLImageElement, 'fetchPriority', R.enm('fetchpriority', ['high', 'low', 'auto'], 'auto')); });
on('HTMLLIElement', () => { A('HTMLLIElement', { long: 'value', str: 'type' }); }); on('HTMLLabelElement', () => { A('HTMLLabelElement', { str: 'htmlFor=for' }); }); on('HTMLLegendElement', () => { A('HTMLLegendElement', { str: 'align' }); });
on('HTMLLinkElement', () => { A('HTMLLinkElement', { url: 'href', str: 'rel media hreflang type integrity referrerPolicy charset rev target imageSrcset imageSizes', bool: 'disabled', nstr: 'crossOrigin' }); refl(H.HTMLLinkElement, 'as', R.enm('as', 'audio document embed fetch font image manifest object report script sharedworker style track video worker xslt json'.split(' '))); refl(H.HTMLLinkElement, 'fetchPriority', R.enm('fetchpriority', ['high', 'low', 'auto'], 'auto')); });
on('HTMLMapElement', () => { A('HTMLMapElement', { str: 'name' }); }); on('HTMLMetaElement', () => { A('HTMLMetaElement', { str: 'name content httpEquiv=http-equiv media scheme' }); }); on('HTMLModElement', () => { A('HTMLModElement', { url: 'cite', str: 'dateTime' }); }); on('HTMLOListElement', () => { A('HTMLOListElement', { bool: 'reversed compact', str: 'type' }); refl(H.HTMLOListElement, 'start', R.long('start', 1)); });
on('HTMLObjectElement', () => { A('HTMLObjectElement', { url: 'data codeBase', str: 'type name useMap width height align archive code standby codeType border' }); }); on('HTMLOptGroupElement', () => { A('HTMLOptGroupElement', { bool: 'disabled', str: 'label' }); }); on('HTMLParamElement', () => { A('HTMLParamElement', { str: 'name value type valueType' }); }); on('HTMLPreElement', () => { A('HTMLPreElement', { long: 'width' }); }); on('HTMLQuoteElement', () => { A('HTMLQuoteElement', { url: 'cite' }); });
on('HTMLScriptElement', () => { A('HTMLScriptElement', { url: 'src', str: 'type charset integrity referrerPolicy event htmlFor=for', bool: 'noModule defer', nstr: 'crossOrigin' }); refl(H.HTMLScriptElement, 'fetchPriority', R.enm('fetchpriority', ['high', 'low', 'auto'], 'auto'));
def(H.HTMLScriptElement.prototype, { get text() { let s = ''; for (let c = op.first(idOf(this)); c !== -1; c = op.next(c)) if (op.nodeType(c) === 3) s += op.data(c); return s; }, set text(v) { this.textContent = v; }, get async() { return has(this, 'async') || !!st(this).forceAsync; }, set async(v) { st(this).forceAsync = false; v ? sa(this, 'async', '') : ra(this, 'async'); } });
def(H.HTMLScriptElement, { supports(t) { return t === 'classic' || t === 'module' || t === 'importmap'; } }); });
on('HTMLSlotElement', () => { A('HTMLSlotElement', { str: 'name' }); }); on('HTMLSourceElement', () => { A('HTMLSourceElement', { url: 'src', str: 'type srcset sizes media', ulong: 'width height' }); }); on('HTMLStyleElement', () => { A('HTMLStyleElement', { str: 'media type' }); }); on('HTMLTimeElement', () => { A('HTMLTimeElement', { str: 'dateTime' }); }); on('HTMLTrackElement', () => { A('HTMLTrackElement', { url: 'src', str: 'srclang label', bool: 'default' }); }); on('HTMLUListElement', () => { A('HTMLUListElement', { bool: 'compact', str: 'type' }); }); on('HTMLTemplateElement', () => { A('HTMLTemplateElement', { str: 'shadowRootMode' }); });
on('HTMLTitleElement', () => { def(H.HTMLTitleElement.prototype, { get text() { return this.textContent; }, set text(v) { this.textContent = v; } }); });
on('HTMLStyleElement', () => { def(H.HTMLStyleElement.prototype, { get sheet() { return ownedSheet(this); }, get disabled() { const s = ownedSheet(this); return s ? s.disabled : false; }, set disabled(v) { const s = ownedSheet(this); if (s) s.disabled = v; } }); });
on('HTMLLinkElement', () => { def(H.HTMLLinkElement.prototype, { get sheet() { return ownedSheet(this); } }); });
on('HTMLTemplateElement', () => { if (!('content' in H.HTMLTemplateElement.prototype)) def(H.HTMLTemplateElement.prototype, { get content() { return N(op.template(idOf(this))); } }); });
on('HTMLMapElement', () => { def(H.HTMLMapElement.prototype, { get areas() { return cachedColl(this, 'areas', () => descend(this, 'area')); } }); });
// Images are only fetched when the page waits for them (onload, onerror or decode()), with --load-resources image all of them.
// The header gives the natural size. Bytes of other origins that do not allow reading are not kept.
const imageSize = b => {
  const u16 = o => b[o] << 8 | b[o + 1], l16 = o => b[o] | b[o + 1] << 8, s = String.fromCharCode(...b.subarray(0, 16));
  if (s.startsWith('\x89PNG')) return [u16(18), u16(22)];
  if (s.startsWith('GIF8')) return [l16(6), l16(8)];
  if (s.startsWith('RIFF') && s.slice(8, 12) === 'WEBP') { const k = s.slice(12, 16); if (k === 'VP8 ') return [l16(26) & 0x3fff, l16(28) & 0x3fff]; if (k === 'VP8L') { const n = b[21] | b[22] << 8 | b[23] << 16 | b[24] << 24; return [(n & 0x3fff) + 1, (n >> 14 & 0x3fff) + 1]; } return [(b[24] | b[25] << 8 | b[26] << 16) + 1, (b[27] | b[28] << 8 | b[29] << 16) + 1]; }
  if (b[0] === 0xff && b[1] === 0xd8) for (let o = 2; o + 9 < b.length;) { if (b[o] !== 0xff) return null; const m = b[o + 1]; if (m >= 0xc0 && m <= 0xcf && m !== 0xc4 && m !== 0xc8 && m !== 0xcc) return [u16(o + 7), u16(o + 5)]; o += 2 + u16(o + 2); }
  if (/<svg[\s>]/.test(String.fromCharCode(...b.subarray(0, 1000)))) return [300, 150];
  return null;
};
const loadImage = el => {
  const s = st(el), u = el.src; if (!u) return Promise.resolve(false); if (s.imgUrl === u) return s.imgDone;
  s.imgUrl = u; s.loading = true; s.natural = null;
  return s.imgDone = (async () => {
    const r = await I.loadFile('image', u, ga(el, 'crossorigin')), z = r?.bytes ? imageSize(r.bytes) : null, ok = !!z; if (z && el.src === u) { s.natural = z; s.bytes = r.readable ? r.bytes : null; s.decUrl = null; }
    if (s.imgUrl === u) { s.loading = false; fire(el, ok ? 'load' : 'error'); } return ok;
  })();
};
on('HTMLImageElement', () => { const srcAttr = Real.getOwnPropertyDescriptor(H.HTMLImageElement.prototype, 'src');
refl(H.HTMLImageElement, 'src', { get: srcAttr.get, set(v) { srcAttr.set.call(this, v); st(this).imgUrl = null; task(() => { if (this.onload || this.onerror || I.env?.load?.image) loadImage(this); }); } });
def(H.HTMLImageElement.prototype, {
  get width() { return Math.round(pageRect(this)[2]) || parseIntAttr(ga(this, 'width')) || 0; }, set width(v) { sa(this, 'width', String(v >>> 0)); }, get height() { return Math.round(pageRect(this)[3]) || parseIntAttr(ga(this, 'height')) || 0; }, set height(v) { sa(this, 'height', String(v >>> 0)); },
  get naturalWidth() { return st(this).natural?.[0] ?? 0; }, get naturalHeight() { return st(this).natural?.[1] ?? 0; }, get complete() { return !st(this).loading; }, get currentSrc() { return this.src; }, get x() { return Math.round(pageRect(this)[0]); }, get y() { return Math.round(pageRect(this)[1]); },
  decode() { return loadImage(this).then(ok => { if (!ok) throw err('The source image cannot be decoded.', 'EncodingError'); }); },
}); });
const SHORT_CTORS = {
  Image: ['img', 'HTMLImageElement', (e, [w, h]) => { if (w !== undefined) e.width = w; if (h !== undefined) e.height = h; }],
  Audio: ['audio', 'HTMLAudioElement', (e, [s]) => { sa(e, 'preload', 'auto'); if (s !== undefined) e.src = s; }],
  Option: ['option', 'HTMLOptionElement', (e, [t, v, d, s]) => { if (t !== undefined && t !== '') e.text = t; if (v !== undefined) sa(e, 'value', v); if (d) sa(e, 'selected', ''); if (s !== undefined) e.selected = !!s; }],
};
const named = name => { const [t, cls, f] = SHORT_CTORS[name], C = function (...a) { if (!new.target) throw new TypeError(`Failed to construct '${name}': Please use the 'new' operator, this DOM object constructor cannot be called as a function.`); const e = G.document.createElement(t); f(e, a); return e; }; Real.defineProperty(C, 'name', { value: name }); C.prototype = H[cls].prototype; return C; };
// Media: attributes work, playback does not.
on('HTMLMediaElement', () => { A('HTMLMediaElement', { url: 'src', bool: 'autoplay loop controls defaultMuted=muted', nstr: 'crossOrigin' }); }); on('HTMLVideoElement', () => { A('HTMLVideoElement', { ulong: 'width height', url: 'poster', bool: 'playsInline disablePictureInPicture' }); }); on('HTMLMediaElement', () => { refl(H.HTMLMediaElement, 'preload', R.enm('preload', ['none', 'metadata', 'auto'], 'metadata'));
['HAVE_NOTHING', 'HAVE_METADATA', 'HAVE_CURRENT_DATA', 'HAVE_FUTURE_DATA', 'HAVE_ENOUGH_DATA'].forEach((k, i) => { for (const o of [H.HTMLMediaElement, H.HTMLMediaElement.prototype]) Real.defineProperty(o, k, { value: i, enumerable: true }); }); ['NETWORK_EMPTY', 'NETWORK_IDLE', 'NETWORK_LOADING', 'NETWORK_NO_SOURCE'].forEach((k, i) => { for (const o of [H.HTMLMediaElement, H.HTMLMediaElement.prototype]) Real.defineProperty(o, k, { value: i, enumerable: true }); });
def(H.HTMLMediaElement.prototype, {
  play() { return Promise.reject(notSupported('Media playback')); }, pause() {}, load() { st(this).mediaUrl = null; if (I.env?.load?.media) task(() => loadMedia(this)); }, canPlayType() { return ''; }, get paused() { return true; }, get ended() { return false; }, get seeking() { return false; }, get duration() { return st(this).media?.duration ?? NaN; }, get readyState() { return st(this).media?.ready ?? 0; }, get networkState() { return st(this).media?.net ?? (this.src ? 3 : 0); }, get error() { return st(this).media?.error ?? null; }, get currentSrc() { return st(this).media?.url ?? this.src; },
  get currentTime() { return 0; }, set currentTime(v) {}, get volume() { return st(this).volume ?? 1; }, set volume(v) { v = +v; if (!(v >= 0 && v <= 1)) throw err('The volume provided is outside the range [0, 1].', 'IndexSizeError'); st(this).volume = v; }, get muted() { return st(this).muted ?? has(this, 'muted'); }, set muted(v) { st(this).muted = !!v; }, get playbackRate() { return st(this).rate ?? 1; }, set playbackRate(v) { st(this).rate = +v; },
  captureStream() { throw notSupported('Media capture'); }, setMediaKeys() { return Promise.reject(notSupported('Encrypted media')); },
}); });
on('HTMLVideoElement', () => { def(H.HTMLVideoElement.prototype, { get videoWidth() { return 0; }, get videoHeight() { return 0; }, requestPictureInPicture() { return Promise.reject(notSupported('Picture-in-picture')); }, getVideoPlaybackQuality() { return { creationTime: 0, corruptedVideoFrames: 0, droppedVideoFrames: 0, totalVideoFrames: 0 }; } }); });
on('HTMLIFrameElement', () => { def(H.HTMLIFrameElement.prototype, { get contentWindow() { return I.frameWindow ? I.frameWindow(this) : null; }, get contentDocument() { return I.frameDocument ? I.frameDocument(this) : null; }, getSVGDocument() { return null; } }); });
on('HTMLFrameElement', () => { def(H.HTMLFrameElement.prototype, { get contentWindow() { return I.frameWindow ? I.frameWindow(this) : null; }, get contentDocument() { return I.frameDocument ? I.frameDocument(this) : null; } }); });

// With --load-resources media the start of each file is read, so that events follow the real answer. Nothing is decoded or played.
class MediaError { #c; #m; constructor(k, c, m) { if (k !== MEDIA) illegal(); this.#c = c; this.#m = m; } get code() { return this.#c; } get message() { return this.#m; } }
const MEDIA = Symbol(), PART = 16384; ['MEDIA_ERR_ABORTED', 'MEDIA_ERR_NETWORK', 'MEDIA_ERR_DECODE', 'MEDIA_ERR_SRC_NOT_SUPPORTED'].forEach((k, i) => { for (const o of [MediaError, MediaError.prototype]) Object.defineProperty(o, k, { value: i + 1, enumerable: true }); });
expose('MediaError', MediaError);
// Seconds, NaN when the format is not known: WAV and MP4. MP4 keeps its index at the start or behind the data, so `more` reads another part.
const mediaLength = async (b, more) => {
  const v = b => new DataView(b.buffer, b.byteOffset, b.byteLength), name = (b, o) => String.fromCharCode(...b.subarray(o, o + 4));
  if (name(b, 0) === 'RIFF' && name(b, 8) === 'WAVE') { let rate = 0; for (let o = 12; o + 8 <= b.length;) { const n = v(b).getUint32(o + 4, true), t = name(b, o); if (t === 'fmt ' && o + 20 <= b.length) rate = v(b).getUint32(o + 16, true); if (t === 'data') return rate ? n / rate : NaN; o += 8 + n + (n & 1); } return NaN; }
  if (name(b, 4) !== 'ftyp') return NaN;
  const seek = (b, o, want) => { while (o + 16 <= b.length) { let n = v(b).getUint32(o); const t = name(b, o + 4), h = n === 1 ? 16 : 8; if (n === 1) n = Number(v(b).getBigUint64(o + 8)); if (t === want) return [o + h, true]; if (n < h) return null; o += n; } return [o, false]; };
  let at = seek(b, 0, 'moov'); if (at && !at[1]) { b = await more(at[0]); at = b && b.length > 8 ? seek(b, 0, 'moov') : null; } if (!at?.[1]) return NaN;
  at = seek(b, at[0], 'mvhd'); if (!at?.[1]) return NaN; const o = at[0], long = b[o] === 1; if (o + (long ? 32 : 20) > b.length) return NaN;
  const scale = v(b).getUint32(o + (long ? 20 : 12)); return scale ? (long ? Number(v(b).getBigUint64(o + 24)) : v(b).getUint32(o + 16)) / scale : NaN;
};
const loadMedia = async el => {
  const s = st(el), own = has(el, 'src') ? el.src : '', from = own ? [] : [...el.children].filter(c => isHTML(c, 'source') && c.src), key = own || from.map(c => c.src).join(' ');
  if (!key || s.mediaUrl === key || el.preload === 'none') return; s.mediaUrl = key;
  const m = s.media = { net: 2, ready: 0, duration: NaN, error: null, url: '' }, now = () => s.media === m && s.mediaUrl === key, cross = ga(el, 'crossorigin'); fire(el, 'loadstart');
  for (const [u, c] of own ? [[own, null]] : from.map(c => [c.src, c])) {
    m.url = u; const part = async o => { const r = await I.loadFile('media', u, cross, [o, o + PART - 1]); return r && (r.status === 206 || (r.status === 200 && !o)) && r.bytes.byteLength ? r : null; };
    const r = await part(0), type = r ? r.headers[r.headers.findIndex((h, i) => i % 2 === 0 && h.toLowerCase() === 'content-type') + 1] ?? '' : '';
    const good = r && !/^(text|image)\/|json|javascript/i.test(type), d = good ? await mediaLength(r.bytes, async o => (await part(o))?.bytes) : NaN; if (!now()) return;
    if (good) { m.duration = d; m.net = 1; fire(el, 'durationchange'); for (const [n, e] of [[1, 'loadedmetadata'], [2, 'loadeddata'], [3, 'canplay'], [4, 'canplaythrough']]) { m.ready = n; fire(el, e); } return; }
    if (c) fire(c, 'error');
  }
  m.net = 3; if (own) { m.error = new MediaError(MEDIA, 4, 'The file could not be loaded or is not audio or video'); fire(el, 'error'); }
};
on('HTMLMediaElement', () => { const mediaSrc = Real.getOwnPropertyDescriptor(H.HTMLMediaElement.prototype, 'src');
refl(H.HTMLMediaElement, 'src', { get: mediaSrc.get, set(v) { mediaSrc.set.call(this, v); if (I.env?.load?.media) { st(this).mediaUrl = null; task(() => loadMedia(this)); } } }); });
// Rust calls this once per document when it is parsed, only with --load-resources image or media.
const Watch = G.MutationObserver;
hooks.loadElements = () => {
  const want = I.env.load, scan = () => { const all = q => op.queryAll(idOf(G.document), q).map(N); if (want.image) all('img').forEach(loadImage); if (want.media) all('audio,video').forEach(loadMedia); };
  new Watch(scan).observe(G.document, { childList: true, subtree: true, attributes: true, attributeFilter: ['src'] }); scan();
};

// Text tracks hold what scripts put in; cue files are not loaded, because media does not play here.
const tracks = I.lib('TextTrack TextTrackList TextTrackCueList VTTCue', () => {
const TRACK = Symbol(), kindOf = v => /^(subtitles|captions|descriptions|chapters|metadata)$/.test(v) ? v : 'metadata';
class CueList { #l; constructor(k, l) { if (k !== TRACK) illegal(); this.#l = l; } get length() { return this.#l.length; } getCueById(x) { return this.#l.find(c => c.id === String(x)) ?? null; } [Symbol.iterator]() { return this.#l.values(); } static at(l, k) { return l.#l[k]; } }
const indexed = (o, at) => new Proxy(o, { get(t, k) { if (typeof k === 'string' && /^\d+$/.test(k)) return at(+k); const v = Reflect.get(t, k, t); return typeof v === 'function' && k !== 'constructor' ? v.bind(t) : v; }, set(t, k, v) { return Reflect.set(t, k, v, t); }, has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? at(+k) !== undefined : k in t; } });
class TextTrack extends G.EventTarget {
  #i; #mode; #cues = []; #list; #none;
  constructor(k, i, mode) { if (k !== TRACK) illegal(); super(); this.#i = i; this.#mode = mode; const l = this.#cues; this.#list = indexed(new CueList(TRACK, l), n => l[n]); this.#none = indexed(new CueList(TRACK, []), () => undefined); this.oncuechange = null; }
  get kind() { return this.#i.kind; } get label() { return this.#i.label; } get language() { return this.#i.language; } get id() { return this.#i.id; } get inBandMetadataTrackDispatchType() { return ''; }
  get mode() { return this.#mode; } set mode(v) { if (/^(disabled|hidden|showing)$/.test(v)) this.#mode = v; }
  get cues() { return this.#mode === 'disabled' ? null : this.#list; } get activeCues() { return this.#mode === 'disabled' ? null : this.#none; }
  addCue(c) { if (!this.#cues.includes(c)) { this.#cues.push(c); this.#cues.sort((a, b) => a.startTime - b.startTime); } } removeCue(c) { const k = this.#cues.indexOf(c); if (k < 0) throw err('The specified cue is not listed in the TextTrack.', 'NotFoundError'); this.#cues.splice(k, 1); }
}
class TextTrackList extends G.EventTarget {
  #m; constructor(k, m) { if (k !== TRACK) illegal(); super(); this.#m = m; this.onaddtrack = this.onchange = this.onremovetrack = null; }
  get length() { return tracksOf(this.#m).length; } getTrackById(x) { return tracksOf(this.#m).find(t => t.id === String(x)) ?? null; } [Symbol.iterator]() { return tracksOf(this.#m).values(); }
}
class VTTCue extends G.EventTarget { constructor(a, b, t) { if (arguments.length < 3) throw new TypeError(`Failed to construct 'VTTCue': 3 arguments required, but only ${arguments.length} present.`); super(); Object.assign(this, { id: '', startTime: +a, endTime: +b, text: String(t), pauseOnExit: false, region: null, vertical: '', snapToLines: true, line: 'auto', lineAlign: 'start', position: 'auto', positionAlign: 'auto', size: 100, align: 'center', onenter: null, onexit: null }); } }
const trackOf = el => st(el).track ||= new TextTrack(TRACK, { get kind() { const v = ga(el, 'kind'); return v === null ? 'subtitles' : kindOf(lc(v)); }, get label() { return ga(el, 'label') ?? ''; }, get language() { return ga(el, 'srclang') ?? ''; }, get id() { return el.id; } }, 'disabled');
const tracksOf = m => [...[...m.children].filter(c => isHTML(c, 'track')).map(trackOf), ...(st(m).added ?? [])];
pub('TextTrack', TextTrack); pub('TextTrackList', TextTrackList); pub('TextTrackCueList', CueList); pub('VTTCue', VTTCue);
return { TextTrack, TextTrackList, TextTrackCueList: CueList, VTTCue, TRACK, kindOf, indexed, trackOf, tracksOf };
});
on('HTMLTrackElement', () => { const { trackOf } = tracks(); def(H.HTMLTrackElement.prototype, { get track() { return trackOf(this); }, get kind() { return trackOf(this).kind; }, set kind(v) { sa(this, 'kind', v); }, get readyState() { return 0; } }); });
on('HTMLMediaElement', () => { const { TRACK, kindOf, indexed, tracksOf, TextTrack, TextTrackList } = tracks(); def(H.HTMLMediaElement.prototype, { get textTracks() { return st(this).tracks ||= indexed(new TextTrackList(TRACK, this), n => tracksOf(this)[n]); },
  addTextTrack(kind, label = '', language = '') { kind = String(kind); if (kind !== 'metadata' && kindOf(kind) === 'metadata') throw new TypeError(`Failed to execute 'addTextTrack' on 'HTMLMediaElement': The provided value '${kind}' is not a valid enum value of type TextTrackKind.`); const t = new TextTrack(TRACK, { kind, label: String(label), language: String(language), id: '' }, 'hidden'); (st(this).added ||= []).push(t); const l = this.textTracks; task(() => { const e = new Event('addtrack'); e.track = t; l.dispatchEvent(e); }); return t; } }); });

// ---------- web animations: clock, states, events and promises. The keyframes do not change computed styles ----------
const animating = new Map(); // element -> Set of running or paused animations
const animations = I.lib('AnimationEffect KeyframeEffect Animation', () => {
const timingOf = o => { const t = typeof o === 'number' ? { duration: o } : { ...o }, r = { delay: +(t.delay ?? 0), endDelay: +(t.endDelay ?? 0), fill: t.fill ?? 'auto', iterationStart: +(t.iterationStart ?? 0), iterations: +(t.iterations ?? 1), duration: t.duration ?? 'auto', direction: t.direction ?? 'normal', easing: t.easing ?? 'linear' }; if (r.duration !== 'auto' && !(r.duration >= 0) || !(r.iterations >= 0)) throw new TypeError("Failed to execute 'animate' on 'Element': duration and iterations must be positive numbers."); return r; };
const framesOf = k => { if (k === null || k === undefined) return []; let l; if (Symbol.iterator in Object(k)) l = [...k].map(f => ({ ...f })); else { l = []; const { offset, easing, composite, ...props } = k; for (const [p, v] of Object.entries(props)) { const a = Array.isArray(v) ? v : [v]; a.forEach((x, n) => { const at = a.length === 1 ? 1 : n / (a.length - 1); let f = l.find(q => q.offset === at); if (!f) l.push(f = { offset: at }); f[p] = String(x); }); } l.sort((x, y) => x.offset - y.offset); } return l.map((f, n) => ({ offset: null, easing: 'linear', composite: 'auto', ...f, computedOffset: f.offset ?? (l.length === 1 ? 1 : n / (l.length - 1)) })); };
class AnimationEffect { constructor(k) { illegal(k); } }
class KeyframeEffect extends AnimationEffect {
  #t; #f; constructor(target, frames, o) { super(INTERNAL); this.target = target; this.#f = framesOf(frames); this.#t = timingOf(o); this.pseudoElement = o?.pseudoElement ?? null; this.composite = o?.composite ?? 'replace'; }
  getTiming() { return { ...this.#t }; } updateTiming(o) { this.#t = timingOf({ ...this.#t, ...o }); }
  getComputedTiming() { const t = this.#t, d = t.duration === 'auto' ? 0 : t.duration, a = d ? d * t.iterations : 0; return { ...t, fill: t.fill === 'auto' ? 'none' : t.fill, duration: d, activeDuration: a, endTime: Math.max(0, t.delay + a + t.endDelay) }; }
  getKeyframes() { return this.#f.map(f => ({ ...f })); } setKeyframes(k) { this.#f = framesOf(k); }
}
class Animation extends G.EventTarget {
  #start = null; #hold = null; #rate = 1; #timer = 0; #done; #ready; #over = false;
  constructor(effect = null) { super(); this.effect = effect; this.id = ''; this.onfinish = this.oncancel = this.onremove = null; this.timeline = G.document?.timeline ?? null; this.#fresh(); this.#ready = Promise.resolve(this); }
  #fresh() { let ok, no; const p = new Promise((a, b) => { ok = a; no = b; }); p.catch(() => {}); this.#done = { p, ok, no }; this.#over = false; }
  #end() { return this.effect ? this.effect.getComputedTiming().endTime : 0; }
  #list(on) { const el = this.effect?.target; if (!el) return; let s = animating.get(el); if (on) { if (!s) animating.set(el, s = new Set()); s.add(this); } else if (s) { s.delete(this); if (!s.size) animating.delete(el); } }
  #arm() { clearTimeout(this.#timer); if (this.playState !== 'running') return; const left = this.#rate > 0 ? this.#end() - this.currentTime : this.currentTime; if (Number.isFinite(left)) this.#timer = setTimeout(() => this.#finish(), Math.max(0, left / Math.abs(this.#rate))); }
  #finish() { if (this.#over) return; const at = this.#rate > 0 ? this.#end() : 0; this.#over = true; this.#start = null; this.#hold = at; this.#list(false); this.#done.ok(this); queueMicrotask(() => this.#fire('finish', at)); }
  #fire(type, t) { const e = new Event(type); e.currentTime = t; e.timelineTime = performance.now(); this.dispatchEvent(e); this['on' + type]?.call(this, e); }
  get currentTime() { return this.#start === null ? this.#hold : Math.min((performance.now() - this.#start) * this.#rate, this.#rate > 0 ? this.#end() : Infinity); }
  set currentTime(v) { if (v === null) return; if (this.#over) { this.#fresh(); this.#hold = +v; this.play(); return; } if (this.#start === null) this.#hold = +v; else { this.#start = performance.now() - v / this.#rate; this.#arm(); } }
  get startTime() { return this.#start; } set startTime(v) { this.#start = v; this.#arm(); } get playbackRate() { return this.#rate; } set playbackRate(v) { const c = this.currentTime; this.#rate = +v || 1; if (this.#start !== null) this.#start = performance.now() - c / this.#rate; this.#arm(); } updatePlaybackRate(v) { this.playbackRate = v; }
  get playState() { return this.#over ? 'finished' : this.#start !== null ? 'running' : this.#hold !== null ? 'paused' : 'idle'; } get pending() { return false; } get replaceState() { return 'active'; }
  get finished() { return this.#done.p; } get ready() { return this.#ready; }
  play() { if (this.playState === 'running') return; if (this.#over) { this.#fresh(); if (this.#hold >= this.#end()) this.#hold = 0; } this.#start = performance.now() - (this.#hold ?? (this.#rate > 0 ? 0 : this.#end())) / this.#rate; this.#hold = null; this.#list(true); this.#arm(); }
  pause() { if (this.playState === 'paused') return; this.#hold = this.currentTime ?? 0; this.#start = null; clearTimeout(this.#timer); this.#list(true); }
  finish() { if (this.#rate > 0 && !Number.isFinite(this.#end())) throw err('Cannot finish an animation with an infinite end time.', 'InvalidStateError'); clearTimeout(this.#timer); this.#finish(); }
  reverse() { this.playbackRate = -this.#rate; this.play(); }
  cancel() { clearTimeout(this.#timer); const was = this.playState; if (was === 'idle') return; this.#start = this.#hold = null; this.#list(false); if (was !== 'finished') this.#done.no(new DOMException('The user aborted a request.', 'AbortError')); this.#fresh(); queueMicrotask(() => this.#fire('cancel', null)); }
  persist() {} commitStyles() { throw notSupported('Writing animated styles'); }
}
pub('AnimationEffect', AnimationEffect); pub('KeyframeEffect', KeyframeEffect); pub('Animation', Animation);
return { AnimationEffect, KeyframeEffect, Animation };
});
def(Element.prototype, { animate(frames, o) { const { Animation, KeyframeEffect } = animations(), a = new Animation(new KeyframeEffect(this, frames, o)); if (o && typeof o === 'object' && o.id !== undefined) a.id = String(o.id); a.play(); return a; }, getAnimations(o) { const l = [...(animating.get(this) ?? [])]; if (o?.subtree) for (const [e, s] of animating) if (e !== this && this.contains(e)) l.push(...s); return l; } });
def(G.Document.prototype, { getAnimations() { return [...animating.values()].flatMap(s => [...s]); } });

// ---------- details, dialog, labels, meters ----------
on('HTMLDetailsElement', () => { A('HTMLDetailsElement', { str: 'name' }); refl(H.HTMLDetailsElement, 'open', { get() { return has(this, 'open'); }, set(v) { toggleDetails(this, !!v); } }); });
const toggleDetails = (d, v) => { if (has(d, 'open') === v) return; if (v) { sa(d, 'open', ''); const n = ga(d, 'name'); if (n) for (const o of descend(d.getRootNode(), 'details[open]')) if (o !== d && ga(o, 'name') === n) toggleDetails(o, false); } else ra(d, 'open'); task(() => fire(d, 'toggle', { ctor: ToggleEvent, oldState: v ? 'closed' : 'open', newState: v ? 'open' : 'closed' })); };
on('HTMLDialogElement', () => { A('HTMLDialogElement', { bool: 'open' });
def(H.HTMLDialogElement.prototype, {
  get returnValue() { return st(this).ret ?? ''; }, set returnValue(v) { st(this).ret = String(v); },
  show() { if (this.open) { if (st(this).modal) throw err("The dialog is already open as modal.", 'InvalidStateError'); return; } this.open = true; onTop(this); }, showModal() { if (this.open) { if (st(this).modal) return; throw err("Failed to execute 'showModal' on 'HTMLDialogElement': The element already has an 'open' attribute, and therefore cannot be opened modally.", 'InvalidStateError'); } if (!this.isConnected) throw err("Failed to execute 'showModal' on 'HTMLDialogElement': The element is not in a Document.", 'InvalidStateError'); st(this).modal = true; op.setState(idOf(this), 1024, 1024); this.open = true; onTop(this); st(this).back = curActive(); const f = descend(this, '[autofocus],button,input,select,textarea,a[href],[tabindex]').find(focusable); if (f) I.focusElement(f); },
  close(r) { if (!this.open) return; const back = st(this).back, a = curActive(); this.open = false; st(this).modal = false; st(this).back = null; layers.delete(this); op.setState(idOf(this), 1024, 0); if (back && (!a || this.contains(a)) && back.isConnected) I.focusElement(back); if (r !== undefined) this.returnValue = r; task(() => fire(this, 'close')); }, requestClose(r) { if (this.open && fire(this, 'cancel', { cancelable: true })) this.close(r); },
}); });
const labelsOf = el => descend(el.getRootNode(), 'label').filter(l => l.control === el);
const LABELABLE = 'button,input:not([type="hidden" i]),meter,output,progress,select,textarea';
on('HTMLLabelElement', () => { def(H.HTMLLabelElement.prototype, {
  get control() { const f = ga(this, 'for'); if (f !== null) { const e = f && N(op.byId(idOf(this.getRootNode()), f)); return e && (e.matches(LABELABLE) || st(e).def?.formAssociated) ? e : null; } return descend(this, '*').find(e => e.matches(LABELABLE) || st(e).def?.formAssociated) || null; },
  get form() { return this.control?.form ?? null; },
}); });
on('HTMLLegendElement', () => { def(H.HTMLLegendElement.prototype, { get form() { const p = this.parentElement; return isHTML(p, 'fieldset') ? p.form : null; } }); });
on('HTMLProgressElement', () => { refl(H.HTMLProgressElement, 'max', { get() { const n = parseFloat(ga(this, 'max')); return n > 0 ? n : 1; }, set(v) { sa(this, 'max', String(+v)); } });
def(H.HTMLProgressElement.prototype, { get value() { const n = parseFloat(ga(this, 'value')); return Number.isFinite(n) ? Math.min(Math.max(n, 0), this.max) : 0; }, set value(v) { sa(this, 'value', String(+v)); }, get position() { return has(this, 'value') ? this.value / this.max : -1; } }); });
const mNum = (e, a, d) => { const n = parseFloat(ga(e, a)); return Number.isFinite(n) ? n : d; }, clampN = (v, a, b) => Math.min(Math.max(v, a), b);
const METER = { min: e => mNum(e, 'min', 0), max: e => Math.max(mNum(e, 'max', 1), e.min), value: e => clampN(mNum(e, 'value', 0), e.min, e.max), low: e => clampN(mNum(e, 'low', e.min), e.min, e.max), high: e => clampN(mNum(e, 'high', e.max), e.low, e.max), optimum: e => clampN(mNum(e, 'optimum', (e.min + e.max) / 2), e.min, e.max) };
on('HTMLMeterElement', () => { for (const k in METER) refl(H.HTMLMeterElement, k, { get() { return METER[k](this); }, set(v) { sa(this, k, String(+v)); } }); });
for (const c of ['HTMLProgressElement', 'HTMLMeterElement', 'HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLButtonElement', 'HTMLOutputElement']) on(c, () => { refl(H[c], 'labels', { get() { if (tag(this) === 'input' && this.type === 'hidden') return null; const s = st(this); return s.labels ||= collProxy(G.NodeList, () => labelsOf(this), { name: false }); } }); });

// ---------- forms ----------
const LISTED = /^(button|fieldset|input|object|output|select|textarea)$/;
const isListed = e => isHTML(e) && LISTED.test(tag(e)) || !!st(e).def?.formAssociated;
const formOwner = el => { const f = ga(el, 'form'); if (f !== null && op.isConnected(idOf(el))) { const e = f && N(op.byId(idOf(el.getRootNode()), f)); return isHTML(e, 'form') ? e : null; } return N(op.closest(idOf(el), 'form')) || st(el).parserForm || null; };
I.formOwner = formOwner;
const ceSel = () => { let s = ''; for (const d of CE.byName.values()) if (d.formAssociated) s += ',' + G.CSS.escape(d.name); return s; };
const controls = (f, all) => descend(f.isConnected ? f.getRootNode() : f, 'button,fieldset,input,object,output,select,textarea' + ceSel()).filter(e => isListed(e) && formOwner(e) === f && (all || !(tag(e) === 'input' && e.type === 'image')));
on('HTMLFormElement', () => { A('HTMLFormElement', { str: 'acceptCharset=accept-charset name target rel', bool: 'noValidate' }); refl(H.HTMLFormElement, 'autocomplete', R.enm('autocomplete', ['on', 'off'], 'on')); });
const ENC = ['application/x-www-form-urlencoded', 'multipart/form-data', 'text/plain'], METH = ['get', 'post', 'dialog'];
on('HTMLFormElement', () => { for (const p of ['enctype', 'encoding']) refl(H.HTMLFormElement, p, R.enm('enctype', ENC, ENC[0])); refl(H.HTMLFormElement, 'method', R.enm('method', METH, 'get')); });
const actionURL = a => ({ get() { const v = ga(this, a); return v ? absURL(v) : G.document.URL; }, set(v) { sa(this, a, v); } }); on('HTMLFormElement', () => { refl(H.HTMLFormElement, 'action', actionURL('action')); });
const validateAll = f => { let ok = true; for (const e of controls(f, true)) if (e.checkValidity && !e.checkValidity()) ok = false; return ok; };
on('HTMLFormElement', () => { def(H.HTMLFormElement.prototype, {
  get elements() { const s = st(this); if (!s.elements) { const l = () => controls(this); s.elements = collProxy(HTMLFormControlsCollection, l, { named: formNamed(l) }); } return s.elements; }, get length() { return controls(this).length; },
  submit() { submitForm(this, null); },
  requestSubmit(b) { if (b != null) { if (!isSubmitter(b)) throw new TypeError("Failed to execute 'requestSubmit' on 'HTMLFormElement': The specified element is not a submit button."); if (b.form !== this) throw err("Failed to execute 'requestSubmit' on 'HTMLFormElement': The specified element is not owned by this form element.", 'NotFoundError'); } trySubmit(this, b ?? null); },
  reset() { if (I.far !== undefined) { I.far('reset', idOf(this)); return; } if (st(this).resetting) return; st(this).resetting = true; try { if (fire(this, 'reset', { bubbles: true, cancelable: true })) for (const e of controls(this, true)) resetControl(e); } finally { st(this).resetting = false; } },
  checkValidity() { return validateAll(this); }, reportValidity() { return validateAll(this); }, [Symbol.iterator]() { return controls(this)[Symbol.iterator](); },
}); });
// form.fieldName and form[0]. Built-in names win over fields.
const formField = (f, k) => /^\d+$/.test(k) ? controls(f)[+k] : formNamed(() => controls(f))(k) || descend(f, 'img').find(e => ga(e, 'id') === k || ga(e, 'name') === k) || undefined;
on('HTMLFormElement', () => { Real.setPrototypeOf(H.HTMLFormElement.prototype, new Proxy(Real.create(HTMLElement.prototype), {
  has(t, k) { return k in t; },
  get(t, k, r) { return typeof k !== 'string' || k in t || !I.isNode(r) ? Reflect.get(t, k, r) : formField(r, k); },
})); });
const isSubmitter = b => isHTML(b) && (tag(b) === 'button' && b.type === 'submit' || tag(b) === 'input' && (b.type === 'submit' || b.type === 'image'));
const trySubmit = (f, b) => { if (I.far !== undefined) { I.far('submit', idOf(f), b ? idOf(b) : -1, true); return; } if (st(f).submitting || !f.isConnected) return; st(f).submitting = true; try { if (!f.noValidate && !(b && b.formNoValidate) && !validateAll(f)) return; if (!fire(f, 'submit', { ctor: SubmitEvent, bubbles: true, cancelable: true, submitter: b })) return; } finally { st(f).submitting = false; } submitForm(f, b); };
I.requestSubmit = trySubmit;
const crlf = s => String(s).replace(/\r\n?|\n/g, '\r\n');
// Entry list for FormData(form, submitter): [[name, string|File], ...]
I.formEntries = (f, submitter, charset = 'UTF-8') => {
  const out = [];
  for (const e of controls(f, true)) {
    const t = tag(e); if (t === 'fieldset' || t === 'output' || t === 'object' || isDisabled(e) || op.closest(op.parent(idOf(e)), 'datalist') !== -1) continue;
    const s = st(e); if (s.def?.formAssociated) { const v = s.internals && s.formValue, n = ga(e, 'name'); if (v && typeof v === 'object' && v.entries && !(G.Blob && v instanceof G.Blob)) out.push(...v.entries()); else if (v != null && n) out.push([n, v]); continue; }
    const ty = e.type, n = ga(e, 'name') ?? '';
    if (t === 'button' || t === 'input' && /^(submit|reset|button|image)$/.test(ty)) { if (e !== submitter) continue; if (ty === 'image') { out.push([n ? n + '.x' : 'x', String(s.clickX || 0)], [n ? n + '.y' : 'y', String(s.clickY || 0)]); continue; } if (n) out.push([n, e.value]); continue; }
    if (!n) continue;
    if (t === 'select') { for (const o of optionsOf(e)) if (isSelected(e, o) && !isDisabled(o)) out.push([n, o.value]); continue; }
    if (ty === 'checkbox' || ty === 'radio') { if (e.checked) out.push([n, ga(e, 'value') ?? 'on']); continue; }
    if (ty === 'file') { const fs = s.files || []; if (!fs.length) out.push([n, G.File ? new G.File([], '', { type: 'application/octet-stream' }) : '']); else for (const x of fs) out.push([n, x]); continue; }
    if (ty === 'hidden' && n === '_charset_' && !has(e, 'value')) { out.push([n, charset]); continue; }
    out.push([n, t === 'textarea' ? crlf(e.value) : e.value]); const dn = ga(e, 'dirname'); if (dn) out.push([dn, getDir(e)]);
  }
  return out;
};
const getDir = e => { for (; e; e = e.parentElement) { const d = lc(ga(e, 'dir') || ''); if (d === 'ltr' || d === 'rtl') return d; } return 'ltr'; };
const formEnc = (s, bytes) => { let o = ''; for (const b of bytes(s)) o += b === 32 ? '+' : b >= 48 && b <= 57 || b >= 65 && b <= 90 || b >= 97 && b <= 122 || b === 42 || b === 45 || b === 46 || b === 95 ? String.fromCharCode(b) : '%' + (b < 16 ? '0' : '') + b.toString(16).toUpperCase(); return o; };
const nameOfVal = v => typeof v === 'string' ? v : v.name;
const submitForm = I.submitForm = (f, b) => {
  if (I.far !== undefined) { I.far('submit', idOf(f), b ? idOf(b) : -1, false); return; }
  if (!f.isConnected) return;
  // The encoding of the page, or the first known one in accept-charset. A letter that it does not have goes as &#number;
  let charset = 'UTF-8'; for (const c of (ga(f, 'accept-charset') ?? '').split(/[\s,]+/).concat(G.document.characterSet)) { const known = c && (/^utf-?8$/i.test(c) ? 'UTF-8' : op.charsetFor(c)); if (known) { charset = known; break; } }
  const bytes = charset === 'UTF-8' ? s => op.utf8Encode(s) : s => op.encodeAs(charset, s);
  let list = I.formEntries(f, b, charset);
  if (G.FormData) { try { const fd = new G.FormData(); for (const [k, v] of list) fd.append(k, v); fire(f, 'formdata', { ctor: FormDataEvent, bubbles: true, formData: fd }); list = [...fd.entries()]; } catch (e) { G.reportError?.(e); } }
  const at = (a, own) => b && has(b, a) ? ga(b, a) : own;
  const method = lc(at('formmethod', f.method)), enc = lc(at('formenctype', f.enctype)), target = at('formtarget', targetOf(f)); let url = b && ga(b, 'formaction') ? absURL(ga(b, 'formaction')) : f.action;
  if (method === 'dialog') { const d = f.closest('dialog'); if (d) d.close(b ? b.value : undefined); return; }
  if (!op.cspAllows(3, -1, url)) return;
  if (/^javascript:/i.test(url)) { runJS(url); return; }
  if (method !== 'post') { const q = list.map(([k, v]) => formEnc(crlf(k), bytes) + '=' + formEnc(crlf(nameOfVal(v)), bytes)).join('&'), i = url.indexOf('#'), base = (i < 0 ? url : url.slice(0, i)).replace(/\?.*$/, ''); url = base + '?' + q + (i < 0 ? '' : url.slice(i)); go(url, 'GET', null, '', target); return; }
  if (enc === ENC[1]) {
    const bd = '----RlightFormBoundary' + [...op.random(new Uint8Array(12)) || []].map(x => (x % 36).toString(36)).join(''), q = s => String(s).replace(/\r\n?|\n/g, '%0D%0A').replace(/"/g, '%22'), parts = []; let wait = false;
    for (const [k, v] of list) { if (typeof v === 'string') parts.push(`--${bd}\r\nContent-Disposition: form-data; name="${q(k)}"\r\n\r\n${crlf(v)}\r\n`); else { parts.push(`--${bd}\r\nContent-Disposition: form-data; name="${q(k)}"; filename="${q(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}\r\n\r\n`); const by = I.blobBytes ? I.blobBytes(v) : null; if (by) parts.push(by); else { wait = true; parts.push(v.arrayBuffer().then(x => new Uint8Array(x))); } parts.push('\r\n'); } }
    parts.push(`--${bd}--\r\n`);
    const send = ps => { const bs = ps.map(p => typeof p === 'string' ? bytes(p) : p), o = new Uint8Array(bs.reduce((n, x) => n + x.length, 0)); let i = 0; for (const x of bs) { o.set(x, i); i += x.length; } go(url, 'POST', o, 'multipart/form-data; boundary=' + bd, target); };
    wait ? Promise.all(parts).then(send) : send(parts); return;
  }
  const body = enc === ENC[2] ? list.map(([k, v]) => k + '=' + nameOfVal(v) + '\r\n').join('') : list.map(([k, v]) => formEnc(crlf(k), bytes) + '=' + formEnc(crlf(nameOfVal(v)), bytes)).join('&');
  go(url, 'POST', bytes(body), enc, target);
};
const runJS = u => { let c = u.replace(/^javascript:/i, ''); try { c = decodeURIComponent(c); } catch {} task(() => { if (!op.cspAllows(1, -1, c)) return; try { (0, eval)(c); } catch (e) { G.reportError?.(e); } }); };
// A link or form without a target attribute goes where the first <base target> says.
const targetOf = e => { const t = ga(e, 'target'); if (t !== null) return t; const b = op.query(0, 'base[target]'); return b < 0 ? '' : op.getAttr(b, 'target'); };
const go = (url, method, body, type, target) => {
  const to = target ? I.openIn(target, null) : I.SELF;
  if (to >= 0) I.openIn(target, url, { method, body, contentType: type }); else if (to === I.NEW && method === 'GET') op.popup(url); else op.navigate(url, method, body, type, false);
};

// validity
const VKEYS = ['valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'];
const VS = new WeakMap(), ValidityState = class ValidityState { constructor(k, el) { illegal(k); VS.set(this, el); } get valid() { const v = computeValidity(VS.get(this)); return !VKEYS.some(k => v[k]); } };
for (const k of VKEYS) refl(ValidityState, k, { get() { return !!computeValidity(VS.get(this))[k]; } }); expose('ValidityState', ValidityState);
const EMAIL = /^[a-zA-Z0-9.!#$%&'*+\/=?^_`{|}~-]+@[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$/;
const TEXTY = /^(text|search|url|tel|email|password)$/;
const toNum = (ty, v) => { // value of number and date like inputs as a number, NaN when it does not parse
  let m; switch (ty) {
    case 'number': case 'range': return /^-?(\d+(\.\d+)?|\.\d+)([eE][+-]?\d+)?$/.test(v) ? parseFloat(v) : NaN;
    case 'date': m = /^(\d{4,})-(\d\d)-(\d\d)$/.exec(v); if (!m) return NaN; { const t = Date.UTC(+m[1], m[2] - 1, +m[3]), d = new Date(t); return d.getUTCMonth() === m[2] - 1 && d.getUTCDate() === +m[3] ? t : NaN; }
    case 'month': m = /^(\d{4,})-(0[1-9]|1[0-2])$/.exec(v); return m ? (m[1] - 1970) * 12 + (m[2] - 1) : NaN;
    case 'time': m = /^([01]\d|2[0-3]):([0-5]\d)(?::([0-5]\d)(?:\.(\d{1,3}))?)?$/.exec(v); return m ? ((m[1] * 60 + +m[2]) * 60 + +(m[3] || 0)) * 1000 + +((m[4] || '0').padEnd(3, '0')) : NaN;
    case 'datetime-local': m = /^(\d{4,}-\d\d-\d\d)[T ](\d\d:\d\d(?::\d\d(?:\.\d{1,3})?)?)$/.exec(v); return m ? toNum('date', m[1]) + toNum('time', m[2]) : NaN;
    case 'week': m = /^(\d{4,})-W(0[1-9]|[1-4]\d|5[0-3])$/.exec(v); if (!m) return NaN; { const j = Date.UTC(+m[1], 0, 4), day = (new Date(j).getUTCDay() + 6) % 7; return j - day * 864e5 + (m[2] - 1) * 6048e5; }
  } return NaN;
};
const isoTime = (n) => { const p = (x, l = 2) => String(x).padStart(l, '0'), s = Math.floor(n / 1000) % 60, ms = n % 1000; return p(Math.floor(n / 36e5) % 24) + ':' + p(Math.floor(n / 6e4) % 60) + (s || ms ? ':' + p(s) + (ms ? '.' + p(ms, 3) : '') : ''); };
const fromNum = (ty, n) => { switch (ty) { case 'number': case 'range': return String(n); case 'date': return new Date(n).toISOString().slice(0, 10); case 'month': return String(1970 + Math.floor(n / 12)).padStart(4, '0') + '-' + String((n % 12 + 12) % 12 + 1).padStart(2, '0'); case 'time': return isoTime((n % 864e5 + 864e5) % 864e5); case 'datetime-local': return new Date(n).toISOString().slice(0, 10) + 'T' + isoTime((n % 864e5 + 864e5) % 864e5); case 'week': { const t = new Date(n + 3 * 864e5), y = t.getUTCFullYear(), j = Date.UTC(y, 0, 4), s = j - ((new Date(j).getUTCDay() + 6) % 7) * 864e5; return String(y).padStart(4, '0') + '-W' + String(Math.floor((n - s) / 6048e5) + 1).padStart(2, '0'); } } return ''; };
const STEP = { number: [1, 1], range: [1, 1], date: [1, 864e5], month: [1, 1], week: [1, 6048e5], time: [60, 1000], 'datetime-local': [60, 1000] };
const stepOf = e => { const d = STEP[e.type]; if (!d) return null; const s = ga(e, 'step'); if (s !== null && lc(s) === 'any') return null; const n = parseFloat(s); return (n > 0 ? n : d[0]) * d[1]; };
const willValidate = e => { const t = tag(e); if (st(e).def) return !isDisabled(e) && !has(e, 'readonly'); if (t === 'object' || t === 'output' || t === 'fieldset') return false; if (isDisabled(e) || e.closest('datalist')) return false; if (t === 'button') return e.type === 'submit'; if (t === 'input') return !/^(hidden|reset|button)$/.test(e.type) && !(has(e, 'readonly') && !/^(checkbox|radio|file|range|color|submit|image)$/.test(e.type)); return !(t === 'textarea' && has(e, 'readonly')); };
const radioGroup = e => { const n = ga(e, 'name'); if (!n) return [e]; const f = formOwner(e); return descend(e.getRootNode(), 'input[type="radio" i]').filter(x => ga(x, 'name') === n && formOwner(x) === f); };
const computeValidity = e => {
  const s = st(e), v = {}; if (s.internals) return s.internals && s.flags || {}; if (s.custom) v.customError = true; const t = tag(e); if (!/^(input|select|textarea)$/.test(t)) return v;
  const val = e.value, ty = e.type, req = has(e, 'required');
  if (t === 'select') { if (req) { const o = optionsOf(e).filter(x => isSelected(e, x)); v.valueMissing = !o.length || !e.multiple && o[0] === optionsOf(e)[0] && o[0].value === '' && e.size <= 1 || o.every(x => x.value === ''); } return v; }
  if (t === 'input' && /^(hidden|reset|button|submit|image)$/.test(ty)) return v;
  if (ty === 'checkbox') v.valueMissing = req && !e.checked; else if (ty === 'radio') { const g = radioGroup(e); v.valueMissing = g.some(x => has(x, 'required')) && !g.some(x => x.checked); } else if (ty === 'file') v.valueMissing = req && !(s.files || []).length; else if (ty !== 'range' && ty !== 'color') v.valueMissing = req && val === '';
  if (s.userText && val.length) { const mx = e.maxLength, mn = e.minLength; if (mx >= 0 && val.length > mx) v.tooLong = true; if (mn >= 0 && val.length < mn) v.tooShort = true; }
  if (t === 'textarea' || val === '') return v;
  if (ty === 'email') v.typeMismatch = has(e, 'multiple') ? !val.split(',').every(x => EMAIL.test(x.trim())) : !EMAIL.test(val); if (ty === 'url') v.typeMismatch = !op.urlParse(val, undefined);
  const pt = ga(e, 'pattern'); if (pt !== null && TEXTY.test(ty)) try { v.patternMismatch = !new RegExp('^(?:' + pt + ')$', 'v').test(val); } catch {}
  if (STEP[ty]) { const n = toNum(ty, val), lo = toNum(ty, ga(e, 'min') ?? (ty === 'range' ? '0' : '')), hi = toNum(ty, ga(e, 'max') ?? (ty === 'range' ? '100' : '')); if (n < lo) v.rangeUnderflow = true; if (n > hi) v.rangeOverflow = true; const sp = stepOf(e); if (sp) { let b = lo; if (Number.isNaN(b)) b = toNum(ty, ga(e, 'value') ?? ''); if (Number.isNaN(b)) b = ty === 'week' ? -2592e5 : 0; const q = (n - b) / sp; if (Math.abs(q - Math.round(q)) > 1e-7) v.stepMismatch = true; } }
  return v;
};
const MSG = { valueMissing: e => e.type === 'checkbox' ? 'Please check this box if you want to proceed.' : e.type === 'radio' ? 'Please select one of these options.' : e.type === 'file' ? 'Please select a file.' : tag(e) === 'select' ? 'Please select an item in the list.' : 'Please fill out this field.', typeMismatch: e => e.type === 'email' ? 'Please enter an email address.' : 'Please enter a URL.', patternMismatch: () => 'Please match the requested format.', tooLong: e => `Please shorten this text to ${e.maxLength} characters or less.`, tooShort: e => `Please lengthen this text to ${e.minLength} characters or more.`, rangeUnderflow: e => `Value must be greater than or equal to ${ga(e, 'min') ?? 0}.`, rangeOverflow: e => `Value must be less than or equal to ${ga(e, 'max') ?? 100}.`, stepMismatch: () => 'Please enter a valid value.' };
const validityAPI = {
  get willValidate() { return willValidate(this); }, get validity() { const s = st(this); return s.validity ||= new ValidityState(INTERNAL, this); },
  get validationMessage() { if (!willValidate(this)) return ''; if (st(this).custom) return st(this).custom; const v = computeValidity(this); for (const k in MSG) if (v[k]) return MSG[k](this); return ''; },
  setCustomValidity(m) { st(this).custom = String(m); }, checkValidity() { if (!willValidate(this) || this.validity.valid) return true; fire(this, 'invalid', { cancelable: true }); return false; }, reportValidity() { const ok = this.checkValidity(); if (!ok) I.focusElement(this); return ok; }, get form() { return formOwner(this); },
};
for (const c of ['HTMLInputElement', 'HTMLSelectElement', 'HTMLTextAreaElement', 'HTMLButtonElement', 'HTMLOutputElement', 'HTMLFieldSetElement', 'HTMLObjectElement']) on(c, () => { def(H[c].prototype, validityAPI); if (c !== 'HTMLObjectElement') reflect(H[c], { str: 'name' }); });
for (const c of ['HTMLInputElement', 'HTMLButtonElement']) on(c, () => { reflect(H[c], { bool: 'formNoValidate', str: 'formTarget' }); refl(H[c], 'formAction', actionURL('formaction')); refl(H[c], 'formMethod', R.enm('formmethod', METH, '', 'get')); refl(H[c], 'formEnctype', R.enm('formenctype', ENC, '', ENC[0])); def(H[c].prototype, { get popoverTargetElement() { const s = st(this), i = ga(this, 'popovertarget'); return s.popTarget ?? (i ? N(op.byId(idOf(this.getRootNode()), i)) : null); }, set popoverTargetElement(v) { st(this).popTarget = v; } }); refl(H[c], 'popoverTargetAction', R.enm('popovertargetaction', ['toggle', 'show', 'hide'], 'toggle')); });
on('HTMLFieldSetElement', () => { A('HTMLFieldSetElement', { bool: 'disabled' }); def(H.HTMLFieldSetElement.prototype, { get type() { return 'fieldset'; }, get elements() { return cachedColl(this, 'elements', () => descend(this, 'button,fieldset,input,object,output,select,textarea')); } }); });
on('HTMLButtonElement', () => { A('HTMLButtonElement', { bool: 'disabled', str: 'value' }); refl(H.HTMLButtonElement, 'type', R.enm('type', ['submit', 'reset', 'button'], 'submit')); });
on('HTMLOutputElement', () => { def(H.HTMLOutputElement.prototype, { get type() { return 'output'; }, get value() { return this.textContent; }, set value(v) { st(this).defv ??= this.textContent; this.textContent = v; }, get defaultValue() { return st(this).defv ?? this.textContent; }, set defaultValue(v) { if (st(this).defv === undefined) this.textContent = v; else st(this).defv = String(v); } }); });

// input
const ITYPES = 'hidden text search tel url email password date month week time datetime-local number range color checkbox radio file submit image reset button'.split(' ');
on('HTMLInputElement', () => { A('HTMLInputElement', { str: 'accept alt autocomplete dirName max min pattern placeholder step align useMap defaultValue=value', bool: 'disabled multiple readOnly required defaultChecked=checked webkitdirectory', limit: 'maxLength minLength', url: 'src', ulong: 'width height' }); refl(H.HTMLInputElement, 'type', R.enm('type', ITYPES, 'text')); refl(H.HTMLInputElement, 'size', R.ulong('size', 20, 1)); refl(H.HTMLInputElement, 'capture', R.str('capture')); });
const sanitize = (e, v) => { const ty = e.type; if (TEXTY.test(ty)) { v = v.replace(/[\r\n]/g, ''); if (ty === 'url' || ty === 'email') v = ty === 'email' && has(e, 'multiple') ? v.split(',').map(x => x.trim()).join(',') : v.trim(); return v; } if (ty === 'color') { const k = /^#[0-9a-f]{6}$/i.test(v) ? null : parseColor(v); return k ? '#' + k.slice(0, 3).map(x => Math.round(x).toString(16).padStart(2, '0')).join('') : /^#[0-9a-f]{6}$/i.test(v) ? lc(v) : '#000000'; }
  if (ty === 'range') { let lo = mNum(e, 'min', 0), hi = mNum(e, 'max', 100), n = toNum(ty, v); if (hi < lo) hi = lo; if (Number.isNaN(n)) n = lo + (hi - lo) / 2; n = clampN(n, lo, hi); const s = stepOf(e); if (s) { n = lo + Math.round((n - lo) / s) * s; if (n > hi) n -= s; n = +n.toFixed(10); } return String(n); }
  if (STEP[ty]) return Number.isNaN(toNum(ty, v)) ? '' : ty === 'datetime-local' ? v.replace(' ', 'T') : v; return v; };
const valueMode = ty => /^(hidden|submit|image|reset|button)$/.test(ty) ? 'default' : ty === 'checkbox' || ty === 'radio' ? 'on' : ty === 'file' ? 'file' : 'value';
on('HTMLInputElement', () => { def(H.HTMLInputElement.prototype, {
  get value() { const s = st(this); switch (valueMode(this.type)) { case 'default': return ga(this, 'value') ?? ''; case 'on': return ga(this, 'value') ?? 'on'; case 'file': return s.files?.length ? 'C:\\fakepath\\' + s.files[0].name : ''; } return sanitize(this, s.value ?? ga(this, 'value') ?? ''); },
  set value(v) { v = v === null ? '' : String(v); const s = st(this), m = valueMode(this.type); if (m === 'default' || m === 'on') { sa(this, 'value', v); return; } if (m === 'file') { if (v !== '') throw err("Failed to set the 'value' property on 'HTMLInputElement': This input element accepts a filename, which may only be programmatically set to the empty string.", 'InvalidStateError'); s.files = null; return; } const o = this.value; s.value = sanitize(this, v); s.userText = false; if (o !== s.value) { op.changed(0); s.sel = [s.value.length, s.value.length, 'none']; } },
  get checked() { const s = st(this); return s.checked ?? has(this, 'checked'); }, set checked(v) { setChecked(this, !!v); }, get indeterminate() { return !!st(this).indet; }, set indeterminate(v) { st(this).indet = !!v; pushChecked(this); },
  get files() { if (this.type !== 'file') return null; const s = st(this); const f = s.files || []; if (s.listOf !== f || !s.list) { s.listOf = s.files = f; s.list = I.makeFileList(f); } return s.list; }, set files(v) { if (v != null && this.type === 'file') st(this).files = [...v]; },
  get valueAsNumber() { return toNum(this.type, this.value); }, set valueAsNumber(v) { if (!STEP[this.type]) throw err("This input element does not support Number values.", 'InvalidStateError'); this.value = Number.isNaN(+v) ? '' : fromNum(this.type, +v); },
  get valueAsDate() { const ty = this.type; if (!/^(date|month|week|time)$/.test(ty)) return null; const n = toNum(ty, this.value); return Number.isNaN(n) ? null : new Date(ty === 'month' ? Date.UTC(1970, n) : n); }, set valueAsDate(d) { const ty = this.type; if (!/^(date|month|week|time)$/.test(ty)) throw err('This input element does not support Date values.', 'InvalidStateError'); this.value = d === null ? '' : fromNum(ty, ty === 'month' ? (d.getUTCFullYear() - 1970) * 12 + d.getUTCMonth() : ty === 'week' ? +d - (d.getUTCDay() + 6) % 7 * 864e5 : +d); },
  stepUp(n = 1) { stepBy(this, n); }, stepDown(n = 1) { stepBy(this, -n); }, get list() { const l = ga(this, 'list'), e = l && N(op.byId(idOf(this.getRootNode()), l)); return isHTML(e, 'datalist') ? e : null; }, showPicker() { throw notSupported('The picker'); }, get webkitEntries() { return []; },
}); });
const setChecked = (e, v) => { st(e).checked = v; pushChecked(e); if (v && e.type === 'radio') for (const r of radioGroup(e)) if (r !== e) { st(r).checked = false; pushChecked(r); } };
const stepBy = (e, n) => { const s = stepOf(e); if (!s) throw err('This form element does not have an allowed value step.', 'InvalidStateError'); const ty = e.type; let v = toNum(ty, e.value); if (Number.isNaN(v)) v = 0; const lo = toNum(ty, ga(e, 'min') ?? ''), hi = toNum(ty, ga(e, 'max') ?? ''), b = Number.isNaN(lo) ? 0 : lo, q = (v - b) / s, on = Math.abs(q - Math.round(q)) < 1e-7; v = on ? v + n * s : b + (n > 0 ? Math.ceil(q) : Math.floor(q)) * s; if (v < lo) v = lo; if (v > hi) v = hi; e.value = fromNum(ty, +v.toFixed(10)); };
// text selection in input and textarea
const selOf = e => { const s = st(e), n = e.value.length; const x = s.sel || [0, 0, 'none']; return [Math.min(x[0], n), Math.min(x[1], n), x[2]]; };
const selOK = e => tag(e) === 'textarea' || /^(text|search|url|tel|password)$/.test(e.type);
const needSel = e => { if (!selOK(e)) throw err(`Failed to set the selection: The input element's type ('${e.type}') does not support selection.`, 'InvalidStateError'); };
const selAPI = {
  get selectionStart() { return selOK(this) ? selOf(this)[0] : null; }, set selectionStart(v) { needSel(this); this.setSelectionRange(v, Math.max(v, selOf(this)[1])); }, get selectionEnd() { return selOK(this) ? selOf(this)[1] : null; }, set selectionEnd(v) { needSel(this); this.setSelectionRange(Math.min(selOf(this)[0], v), v); },
  get selectionDirection() { return selOK(this) ? selOf(this)[2] : null; }, set selectionDirection(v) { needSel(this); const s = selOf(this); this.setSelectionRange(s[0], s[1], v); }, setSelectionRange(a, b, d = 'none') { needSel(this); const n = this.value.length; b = Math.min(b >>> 0, n); a = Math.min(a >>> 0, b); st(this).sel = [a, b, d === 'forward' || d === 'backward' ? d : 'none']; task(() => fire(this, 'select', { bubbles: true })); },
  select() { st(this).sel = [0, this.value.length, 'none']; task(() => fire(this, 'select', { bubbles: true })); },
  setRangeText(r, a, b, mode = 'preserve') { needSel(this); let [s, e] = selOf(this); if (a === undefined) { a = s; b = e; } if (a > b) throw err('The provided start value is larger than the provided end value.', 'IndexSizeError'); const v = this.value; a = Math.min(a, v.length); b = Math.min(b, v.length); r = String(r); st(this).value = v.slice(0, a) + r + v.slice(b); const ne = a + r.length, dl = r.length - (b - a); if (mode === 'select') { s = a; e = ne; } else if (mode === 'start') s = e = a; else if (mode === 'end') s = e = ne; else { s = s > b ? s + dl : s > a ? a : s; e = e > b ? e + dl : e > a ? ne : e; } st(this).sel = [s, e, 'none']; },
};
on('HTMLInputElement', () => { def(H.HTMLInputElement.prototype, selAPI); }); on('HTMLTextAreaElement', () => { def(H.HTMLTextAreaElement.prototype, selAPI); });
// Used by typing in 30-automation.js: replaces the selection like a user edit.
I.insertText = (e, text) => { const v = e.value, [a, b] = selOK(e) ? selOf(e) : [v.length, v.length], mx = e.maxLength; text = String(text); if (mx >= 0) text = text.slice(0, Math.max(0, mx - (v.length - (b - a)))); const s = st(e); s.value = v.slice(0, a) + text + v.slice(b); s.userText = true; s.sel = [a + text.length, a + text.length, 'none']; };
I.setUserValue = (e, v) => { e.value = v; st(e).userText = true; }; I.setFiles = (e, fs) => { st(e).files = [...fs]; };
on('HTMLTextAreaElement', () => { A('HTMLTextAreaElement', { str: 'autocomplete dirName placeholder', bool: 'disabled readOnly required', limit: 'maxLength minLength' }); refl(H.HTMLTextAreaElement, 'wrap', R.str('wrap')); refl(H.HTMLTextAreaElement, 'rows', R.ulong('rows', 2, 1)); refl(H.HTMLTextAreaElement, 'cols', R.ulong('cols', 20, 1));
def(H.HTMLTextAreaElement.prototype, { get type() { return 'textarea'; }, get value() { return (st(this).value ?? this.textContent).replace(/\r\n?/g, '\n'); }, set value(v) { const s = st(this), o = this.value; s.value = v === null ? '' : String(v).replace(/\r\n?/g, '\n'); s.userText = false; if (o !== s.value) op.changed(0); s.sel = [s.value.length, s.value.length, 'none']; }, get defaultValue() { return this.textContent; }, set defaultValue(v) { this.textContent = v; }, get textLength() { return this.value.length; } }); });

// select and option
const optionsOf = s => op.queryAll(idOf(s), 'option').map(N);
const ownerSelect = o => N(op.closest(idOf(o), 'select'));
const rawSel = o => st(o).selected ?? has(o, 'selected');
// One-line selects always show one option: the last selected one, else the first enabled one.
const picked = s => { const o = optionsOf(s); let r = null; for (const x of o) if (rawSel(x)) r = x; return r || (st(s).none || s.size > 1 ? null : o.find(x => !isDisabled(x)) || null); };
const isSelected = (s, o) => s.multiple ? rawSel(o) : picked(s) === o;
const choose = (s, o) => { for (const x of optionsOf(s)) st(x).selected = x === o; st(s).none = !o; pushSelected(s); };
on('HTMLOptionElement', () => { def(H.HTMLOptionElement.prototype, {
  get value() { return ga(this, 'value') ?? this.text; }, set value(v) { sa(this, 'value', v); }, get text() { let t = ''; for (const n of this.childNodes) if (tagOr(n) !== 'script') t += n.textContent; return t.trim().replace(/[ \t\n\r\f]+/g, ' '); }, set text(v) { this.textContent = v; }, get label() { return ga(this, 'label') || this.text; }, set label(v) { sa(this, 'label', v); },
  get selected() { const s = ownerSelect(this); return s ? isSelected(s, this) : rawSel(this); }, set selected(v) { const s = ownerSelect(this); if (s && !s.multiple) { if (v) choose(s, this); else if (isSelected(s, this)) { st(this).selected = false; st(s).none = false; } } else st(this).selected = !!v; if (s) pushSelected(s); },
  get index() { const s = ownerSelect(this); return s ? Math.max(0, optionsOf(s).indexOf(this)) : 0; }, get form() { return ownerSelect(this)?.form ?? null; },
}); A('HTMLOptionElement', { bool: 'disabled defaultSelected=selected' }); });
const tagOr = n => n.nodeType === 1 ? tag(n) : '';
on('HTMLSelectElement', () => { A('HTMLSelectElement', { str: 'autocomplete', bool: 'disabled multiple required' }); refl(H.HTMLSelectElement, 'size', R.ulong('size', 0));
def(H.HTMLSelectElement.prototype, {
  get type() { return this.multiple ? 'select-multiple' : 'select-one'; }, get options() { const s = st(this); return s.options ||= optionsColl(this); }, get length() { return optionsOf(this).length; }, set length(n) { this.options.s.setLength(n >>> 0); },
  get selectedOptions() { return collProxy(HC, () => optionsOf(this).filter(o => isSelected(this, o)), { named: byName(() => [...this.selectedOptions]) }); }, get selectedIndex() { return optionsOf(this).findIndex(o => isSelected(this, o)); }, set selectedIndex(i) { choose(this, optionsOf(this)[i] || null); },
  get value() { return optionsOf(this).find(o => isSelected(this, o))?.value ?? ''; }, set value(v) { v = String(v); choose(this, optionsOf(this).find(o => o.value === v) || null); },
  item(i) { return optionsOf(this)[i >>> 0] ?? null; }, namedItem(k) { return this.options.namedItem(k); }, add(o, b = null) { if (typeof b === 'number') b = optionsOf(this)[b] ?? null; (b ? b.parentNode : this).insertBefore(o, b); }, remove(i) { if (!arguments.length) Element.prototype.remove.call(this); else optionsOf(this)[i]?.remove(); }, showPicker() { throw notSupported('The picker'); }, [Symbol.iterator]() { return optionsOf(this)[Symbol.iterator](); },
}); });
I.selectOptions = (s, os) => { if (s.multiple) for (const o of optionsOf(s)) st(o).selected = os.includes(o); if (s.multiple) pushSelected(s); else choose(s, os[os.length - 1] || null); };
on('HTMLDataListElement', () => { def(H.HTMLDataListElement.prototype, { get options() { return cachedColl(this, 'options', () => descend(this, 'option')); } }); });
on('HTMLObjectElement', () => { def(H.HTMLObjectElement.prototype, { get contentDocument() { return null; }, get contentWindow() { return null; } }); });
// ---------- live state for selectors (bits: rl_dom::state) ----------
const pushChecked = e => { const s = st(e); op.setState(idOf(e), 7, (s.checked === undefined ? 0 : s.checked ? 1 : 2) | (s.indet ? 4 : 0)); };
const pushSelected = s => { for (const o of optionsOf(s)) op.setState(idOf(o), 3, isSelected(s, o) ? 1 : 2); };
const RANGED = /^(number|range|date|month|week|time|datetime-local)$/;
I.syncState = root => {
  if (I.far !== undefined) { I.far('syncState', root); return; }
  const bad = new Set();
  for (const id of op.queryAll(root, 'input,select,textarea,button,output,object')) {
    const e = N(id), t = tag(e); let b = 0;
    if ((t === 'input' || t === 'textarea')) b |= e.value === '' ? 512 : 256;
    if (willValidate(e)) { const v = e.validity; b |= v.valid ? 16 : 32; if (!v.valid) for (let p = op.parent(id); p >= 0; p = op.parent(p)) bad.add(p); if (!v.valid && e.form) bad.add(idOf(e.form)); if (t === 'input' && RANGED.test(e.type) && (has(e, 'min') || has(e, 'max') || e.type === 'range')) b |= v.rangeUnderflow || v.rangeOverflow ? 128 : 64; }
    op.setState(id, 1008, b);
  }
  for (const id of op.queryAll(root, 'form,fieldset')) op.setState(id, 48, bad.has(id) ? 32 : 16);
  I.syncTarget();
};
let targetId = -1;
I.syncTarget = () => {
  let h = I.page.url; const c = h.indexOf('#'); let id = -1;
  if (c >= 0 && c < h.length - 1) { h = h.slice(c + 1); id = op.byId(0, h); if (id < 0) { try { h = decodeURIComponent(h); } catch {} id = op.byId(0, h); } if (id < 0) id = op.queryAll(0, 'a[name]').find(x => op.getAttr(x, 'name') === h) ?? -1; }
  if (id === targetId) return; if (targetId >= 0) op.setState(targetId, 4096, 0); targetId = id; if (id >= 0) op.setState(id, 4096, 4096);
};
{ const old = hooks.init; hooks.init = env => { targetId = -1; return old?.(env); }; }
const resetControl = e => { const s = st(e), t = tag(e); if (s.def?.formAssociated) { react(e, 'formResetCallback', []); return; } if (s.value !== undefined) op.changed(0); delete s.value; delete s.checked; delete s.files; delete s.sel; s.userText = false; if (t === 'select') { s.none = false; for (const o of optionsOf(e)) { delete st(o).selected; op.setState(idOf(o), 3, 0); } } if (t === 'input') pushChecked(e); if (t === 'output' && s.defv !== undefined) { e.textContent = s.defv; delete s.defv; } };
// Copies form state when an element is cloned.
const cloneState = I.cloneState = (a, b) => { const s = states.get(a); if (s) putState(b, s); };
// For nodes that go to another window. A custom element becomes a plain one there: its class belongs to the old window.
I.stateOf = el => states.get(el); I.putState = (el, s, copy) => { if (copy) putState(el, s); else { delete s.def; states.set(el, s); } };
const putState = (b, s) => { const d = st(b); for (const k of ['value', 'checked', 'files', 'indet', 'selected']) if (s[k] !== undefined) d[k] = s[k]; if (s.checked !== undefined || s.indet) pushChecked(b); if (s.selected !== undefined) op.setState(idOf(b), 3, s.selected ? 1 : 2); };

// ---------- tables ----------
const kids = (el, re) => I.itemsOf(el.children).map(N).filter(c => isHTML(c) && re.test(tag(c)));
const rowsOf = t => [...kids(t, /^thead$/).flatMap(s => kids(s, /^tr$/)), ...[...t.children].flatMap(c => isHTML(c, 'tr') ? [c] : isHTML(c, 'tbody') ? kids(c, /^tr$/) : []), ...kids(t, /^tfoot$/).flatMap(s => kids(s, /^tr$/))];
// The last of `rowsOf`, without a look at all the others
const lastOf = (el, re) => { for (let c = el.lastElementChild; c; c = c.previousElementSibling) if (isHTML(c) && re.test(tag(c))) return c; return null; };
const lastRow = t => {
  for (const part of [/^tfoot$/, /^(tbody|tr)$/, /^thead$/]) for (let c = t.lastElementChild; c; c = c.previousElementSibling) if (isHTML(c) && part.test(tag(c))) { const r = tag(c) === 'tr' ? c : lastOf(c, /^tr$/); if (r) return r; }
  return null;
};
const idx = (i, n, what) => { i = toLong(i); if (i < -1 || i > n) throw err(`The index provided (${i}) is outside the range [-1, ${n}].`, 'IndexSizeError'); return i; };
const newEl = t => G.document.createElement(t);
on('HTMLTableElement', () => { A('HTMLTableElement', { str: 'align border frame rules summary width bgColor cellPadding cellSpacing' }); }); on('HTMLTableSectionElement', () => { A('HTMLTableSectionElement', { str: 'align ch=char chOff=charoff vAlign' }); }); on('HTMLTableRowElement', () => { A('HTMLTableRowElement', { str: 'align ch=char chOff=charoff vAlign bgColor' }); }); on('HTMLTableColElement', () => { A('HTMLTableColElement', { str: 'align ch=char chOff=charoff vAlign width' }); refl(H.HTMLTableColElement, 'span', R.ulong('span', 1, 1)); }); on('HTMLTableCaptionElement', () => { A('HTMLTableCaptionElement', { str: 'align' }); });
on('HTMLTableCellElement', () => { A('HTMLTableCellElement', { str: 'align axis height width ch=char chOff=charoff vAlign bgColor headers abbr', bool: 'noWrap' }); refl(H.HTMLTableCellElement, 'colSpan', R.ulong('colspan', 1, 1)); refl(H.HTMLTableCellElement, 'rowSpan', R.ulong('rowspan', 1)); refl(H.HTMLTableCellElement, 'scope', R.enm('scope', ['row', 'col', 'rowgroup', 'colgroup'])); });
const sect = (t, place) => ({ get() { return kids(this, new RegExp('^' + t + '$'))[0] || null; }, set(v) { const o = this[place]; if (o) o.remove(); if (v) putSect(this, t, v); } });
const putSect = (tb, t, v) => { if (t === 'caption') tb.insertBefore(v, tb.firstChild); else if (t === 'thead') tb.insertBefore(v, [...tb.children].find(c => !/^(caption|colgroup)$/.test(tag(c))) || null); else tb.appendChild(v); };
on('HTMLTableElement', () => { for (const [p, t, n] of [['caption', 'caption', 'Caption'], ['tHead', 'thead', 'THead'], ['tFoot', 'tfoot', 'TFoot']]) { refl(H.HTMLTableElement, p, sect(t, p)); def(H.HTMLTableElement.prototype, { ['create' + n]() { let e = this[p]; if (!e) { e = newEl(t); putSect(this, t, e); } return e; }, ['delete' + n]() { this[p]?.remove(); } }); }
def(H.HTMLTableElement.prototype, {
  get rows() { return cachedColl(this, 'rows', () => rowsOf(this)); }, get tBodies() { return cachedColl(this, 'tb', () => kids(this, /^tbody$/)); }, createTBody() { const b = newEl('tbody'), l = kids(this, /^tbody$/).at(-1); this.insertBefore(b, l ? l.nextSibling : null); return b; },
  insertRow(i = -1) { const last = toLong(i) === -1 ? lastRow(this) : null; if (last) return last.parentNode.appendChild(newEl('tr')); const r = rowsOf(this); i = idx(i, r.length); const tr = newEl('tr'); if (!r.length) { (kids(this, /^tbody$/).at(-1) || this.createTBody()).appendChild(tr); } else if (i === -1 || i === r.length) r.at(-1).parentNode.appendChild(tr); else r[i].parentNode.insertBefore(tr, r[i]); return tr; },
  deleteRow(i) { const r = rowsOf(this); i = idx(i, r.length - 1); (i === -1 ? r.at(-1) : r[i])?.remove(); },
}); });
on('HTMLTableSectionElement', () => { def(H.HTMLTableSectionElement.prototype, { get rows() { return cachedColl(this, 'rows', () => kids(this, /^tr$/)); }, insertRow(i = -1) { if (toLong(i) === -1) return this.appendChild(newEl('tr')); const r = kids(this, /^tr$/); i = idx(i, r.length); const tr = newEl('tr'); this.insertBefore(tr, i === -1 ? null : r[i] || null); return tr; }, deleteRow(i) { const r = kids(this, /^tr$/); i = idx(i, r.length - 1); (i === -1 ? r.at(-1) : r[i])?.remove(); } }); });
on('HTMLTableRowElement', () => { def(H.HTMLTableRowElement.prototype, { get cells() { return cachedColl(this, 'cells', () => kids(this, /^t[dh]$/)); }, get rowIndex() { const t = this.closest('table'); return t ? rowsOf(t).indexOf(this) : -1; }, get sectionRowIndex() { const p = this.parentElement; return p ? kids(p, /^tr$/).indexOf(this) : -1; }, insertCell(i = -1) { const c = kids(this, /^t[dh]$/); i = idx(i, c.length); const td = newEl('td'); this.insertBefore(td, i === -1 ? null : c[i] || null); return td; }, deleteCell(i) { const c = kids(this, /^t[dh]$/); i = idx(i, c.length - 1); (i === -1 ? c.at(-1) : c[i])?.remove(); } }); });
on('HTMLTableCellElement', () => { def(H.HTMLTableCellElement.prototype, { get cellIndex() { const p = this.parentElement; return isHTML(p, 'tr') ? kids(p, /^t[dh]$/).indexOf(this) : -1; } }); });

// ---------- canvas 2D: commands are collected here and drawn by rl-layout (canvas.rs) when somebody reads the pixels ----------
const canvas = I.lib('TextMetrics ImageData CanvasGradient CanvasPattern Path2D CanvasRenderingContext2D', () => {
const CTX = new WeakMap();
class TextMetrics { constructor(k, m) { illegal(k); Object.assign(this, m); } } pub('TextMetrics', TextMetrics);
class ImageData { constructor(a, b, c) { let w, h, data; if (typeof a === 'object') { data = a; w = b >>> 0; h = c === undefined ? a.length / 4 / w : c >>> 0; if (!w || a.length !== w * h * 4) throw err('The input data length is not equal to (4 * width * height).', 'IndexSizeError'); } else { w = a >>> 0; h = b >>> 0; if (!w || !h) throw err('The source width or height is zero.', 'IndexSizeError'); data = new Uint8ClampedArray(w * h * 4); } for (const [k, v] of [['width', w], ['height', h], ['data', data], ['colorSpace', 'srgb']]) Real.defineProperty(this, k, { value: v, enumerable: true }); } } pub('ImageData', ImageData);
const GRAD = new WeakMap(), PAT = new WeakMap(), P2 = new WeakMap();
class CanvasGradient { constructor(k, c) { illegal(k); GRAD.set(this, [c, []]); } addColorStop(o, c) { o = +o; if (!(o >= 0 && o <= 1)) throw err('The provided value is outside the range (0.0, 1.0).', 'IndexSizeError'); const v = parseColor(String(c)); if (!v) throw err(`The value provided ('${c}') could not be parsed as a color.`, 'SyntaxError'); GRAD.get(this)[1].push([o, ...v]); } } pub('CanvasGradient', CanvasGradient);
class CanvasPattern { constructor(k, i) { illegal(k); PAT.set(this, { i, m: null }); } setTransform(m) { PAT.get(this).m = m ? [m.a ?? 1, m.b ?? 0, m.c ?? 0, m.d ?? 1, m.e ?? 0, m.f ?? 0] : null; } } pub('CanvasPattern', CanvasPattern);
const mul = (m, n) => [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];
const IDM = [1, 0, 0, 1, 0, 0], SIZES = [2, 2, 4, 6, 0];
const movePath = (p, m) => { const o = []; for (let i = 0; i < p.length;) { const k = p[i++], n = SIZES[k]; o.push(k); for (let e = i + n; i < e; i += 2) o.push(m[0] * p[i] + m[2] * p[i + 1] + m[4], m[1] * p[i] + m[3] * p[i + 1] + m[5]); } return o; };
// Points are moved by the matrix in force when they are added, as the canvas standard says. `last` and `start` stay in user space.
const pathOf = o => P2.get(o) || CTX.get(o), seg = (o, k, ...v) => { const x = pathOf(o), m = x.m || IDM; if (!v.every(Number.isFinite)) return false; x.path.push(k); for (let i = 0; i < v.length; i += 2) x.path.push(m[0] * v[i] + m[2] * v[i + 1] + m[4], m[1] * v[i] + m[3] * v[i + 1] + m[5]); if (v.length) x.last = v.slice(-2); if (k === 0) x.start = x.last; return true; };
const PATHS = {
  moveTo(x, y) { seg(this, 0, +x, +y); }, lineTo(x, y) { seg(this, pathOf(this).path.length ? 1 : 0, +x, +y); }, closePath() { const x = pathOf(this); if (x.path.length) { x.path.push(4); x.last = x.start; } },
  quadraticCurveTo(a, b, x, y) { if (!pathOf(this).path.length) seg(this, 0, +a, +b); seg(this, 2, +a, +b, +x, +y); }, bezierCurveTo(a, b, c, d, x, y) { if (!pathOf(this).path.length) seg(this, 0, +a, +b); seg(this, 3, +a, +b, +c, +d, +x, +y); },
  rect(x, y, w, h) { x = +x; y = +y; w = +w; h = +h; if (![x, y, w, h].every(Number.isFinite)) return; seg(this, 0, x, y); seg(this, 1, x + w, y); seg(this, 1, x + w, y + h); seg(this, 1, x, y + h); this.closePath(); seg(this, 0, x, y); },
  ellipse(x, y, rx, ry, rot, a, b, ccw) {
    if (rx < 0 || ry < 0) throw err('The radius provided is negative.', 'IndexSizeError'); if (![x, y, rx, ry, rot, a, b].every(v => Number.isFinite(+v))) return;
    const T = Math.PI * 2; let d = b - a; if (ccw) d = -d; if (d >= T) d = T; else { d %= T; if (d < 0) d += T; } if (ccw) d = -d;
    const n = Math.max(1, Math.ceil(Math.abs(d) / (Math.PI / 2) - 1e-9)), h = d / n, k = 4 / 3 * Math.tan(h / 4), cr = Math.cos(rot), sr = Math.sin(rot), at = (u, v) => [x + u * rx * cr - v * ry * sr, y + u * rx * sr + v * ry * cr];
    this.lineTo(...at(Math.cos(a), Math.sin(a))); for (let i = 0, t = a; i < n; i++, t += h) { const c = Math.cos(t), s = Math.sin(t), c2 = Math.cos(t + h), s2 = Math.sin(t + h); seg(this, 3, ...at(c - k * s, s + k * c), ...at(c2 + k * s2, s2 - k * c2), ...at(c2, s2)); }
  },
  arc(x, y, r, a, b, ccw = false) { PATHS.ellipse.call(this, +x, +y, +r, +r, 0, +a, +b, ccw); },
  arcTo(x1, y1, x2, y2, r) {
    if (r < 0) throw err('The radius provided is negative.', 'IndexSizeError'); const p = pathOf(this); if (!p.path.length) seg(this, 0, +x1, +y1); const [x0, y0] = p.last, ax = x0 - x1, ay = y0 - y1, bx = x2 - x1, by = y2 - y1, la = Math.hypot(ax, ay), lb = Math.hypot(bx, by), cr = ax * by - ay * bx;
    if (!la || !lb || !r || Math.abs(cr) < 1e-9) return this.lineTo(x1, y1); const ang = Math.acos(Math.max(-1, Math.min(1, (ax * bx + ay * by) / la / lb))), t = r / Math.tan(ang / 2), sx = x1 + ax / la * t, sy = y1 + ay / la * t, ex = x1 + bx / lb * t, ey = y1 + by / lb * t, dir = cr > 0 ? 1 : -1, cx = sx - dir * ay / la * r * -1, cy = sy - dir * ax / la * r;
    const c = Math.hypot(cx - ex, cy - ey) - r < 1e-3 * r + 1e-3 ? [cx, cy] : [sx + dir * -ay / la * r, sy + dir * ax / la * r]; PATHS.arc.call(this, c[0], c[1], r, Math.atan2(sy - c[1], sx - c[0]), Math.atan2(ey - c[1], ex - c[0]), cr > 0);
  },
  roundRect(x, y, w, h, r = 0) {
    x = +x; y = +y; w = +w; h = +h; const l = (typeof r === 'object' && r && Symbol.iterator in r ? [...r] : [r]).map(v => typeof v === 'object' && v ? +v.x || 0 : +v || 0); if (l.some(v => v < 0)) throw new RangeError('Radius value is negative.'); let q = l.length === 1 ? [l[0], l[0], l[0], l[0]] : l.length === 2 ? [l[0], l[1], l[0], l[1]] : l.length === 3 ? [l[0], l[1], l[2], l[1]] : l;
    if (w < 0) { x += w; w = -w; } if (h < 0) { y += h; h = -h; } const f = Math.min(1, w / (q[0] + q[1]), h / (q[1] + q[2]), w / (q[2] + q[3]), h / (q[3] + q[0])); q = q.map(v => v * (f || 0) || 0); const k = 0.44771525, [a, b, c, d] = q;
    seg(this, 0, x + a, y); seg(this, 1, x + w - b, y); seg(this, 3, x + w - b * k, y, x + w, y + b * k, x + w, y + b); seg(this, 1, x + w, y + h - c); seg(this, 3, x + w, y + h - c * k, x + w - c * k, y + h, x + w - c, y + h); seg(this, 1, x + d, y + h); seg(this, 3, x + d * k, y + h, x, y + h - d * k, x, y + h - d); seg(this, 1, x, y + a); seg(this, 3, x, y + a * k, x + a * k, y, x + a, y); this.closePath();
  },
};
const svgPath = d => { // SVG path data
  const p = new Path2D(), re = /([a-z])|([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)/gi, t = String(d).match(re) || []; let i = 0, k = '', x = 0, y = 0, sx = 0, sy = 0, cx = 0, cy = 0, prev = '';
  // the two flags of an arc may be written without a space
  if (/a/i.test(d)) throw notSupported('An arc in Path2D path data'); const n = () => +t[i++];
  while (i < t.length) { if (/[a-z]/i.test(t[i])) k = t[i++]; else if (k === 'M') k = 'L'; else if (k === 'm') k = 'l'; else if (!k || /z/i.test(k)) break; const r = k === lc(k), u = lc(k), ox = r ? x : 0, oy = r ? y : 0;
    if (u === 'z') { p.closePath(); x = sx; y = sy; } else if (u === 'm') { x = ox + n(); y = oy + n(); sx = x; sy = y; p.moveTo(x, y); } else if (u === 'l') { x = ox + n(); y = oy + n(); p.lineTo(x, y); } else if (u === 'h') { x = ox + n(); p.lineTo(x, y); } else if (u === 'v') { y = oy + n(); p.lineTo(x, y); }
    else if (u === 'c' || u === 's') { let a = x, b = y; if (u === 'c') { a = ox + n(); b = oy + n(); } else if (/[cs]/.test(prev)) { a = 2 * x - cx; b = 2 * y - cy; } cx = ox + n(); cy = oy + n(); x = ox + n(); y = oy + n(); p.bezierCurveTo(a, b, cx, cy, x, y); }
    else if (u === 'q' || u === 't') { if (u === 'q') { cx = ox + n(); cy = oy + n(); } else if (/[qt]/.test(prev)) { cx = 2 * x - cx; cy = 2 * y - cy; } else { cx = x; cy = y; } x = ox + n(); y = oy + n(); p.quadraticCurveTo(cx, cy, x, y); } else break; prev = u; }
  return p;
};
class Path2D { constructor(p) { P2.set(this, { path: [], last: [0, 0], start: [0, 0] }); if (P2.has(p)) Object.assign(P2.get(this), { ...P2.get(p), path: P2.get(p).path.slice() }); else if (p !== undefined) P2.set(this, P2.get(svgPath(p))); } addPath(p, m) { const s = P2.get(p); if (!s) throw new TypeError("Failed to execute 'addPath' on 'Path2D': parameter 1 is not of type 'Path2D'."); P2.get(this).path.push(...(m ? movePath(s.path, [m.a ?? 1, m.b ?? 0, m.c ?? 0, m.d ?? 1, m.e ?? 0, m.f ?? 0]) : s.path)); } } pub('Path2D', Path2D);
const CDEF = { fillStyle: '#000000', strokeStyle: '#000000', globalAlpha: 1, globalCompositeOperation: 'source-over', lineWidth: 1, lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, lineDashOffset: 0, font: '10px sans-serif', textAlign: 'start', textBaseline: 'alphabetic', direction: 'ltr', shadowBlur: 0, shadowColor: 'rgba(0, 0, 0, 0)', shadowOffsetX: 0, shadowOffsetY: 0, filter: 'none', imageSmoothingEnabled: true, imageSmoothingQuality: 'low', letterSpacing: '0px', wordSpacing: '0px', fontKerning: 'auto', fontStretch: 'normal', fontVariantCaps: 'normal', textRendering: 'auto' };
const flush = c => { const s = st(c), q = s.q; if (!q || !q.length) return; const im = s.qi; s.q = []; s.qi = []; const W = c.width, HH = c.height; if (W && HH) op.draw(W, HH, rawPixels(c), JSON.stringify(q), im); };
const pixels = c => { flush(c); return rawPixels(c); };
const rawPixels = c => { const s = st(c), n = c.width * c.height * 4; if (!s.px || s.px.length !== n) { if (n > 268435456) throw err('The canvas is too large.', 'InvalidStateError'); s.px = new Uint8ClampedArray(n); } return s.px; };
class CanvasRenderingContext2D {
  constructor(k, c) { illegal(k); CTX.set(this, { c, s: { ...CDEF }, stack: [], m: [1, 0, 0, 1, 0, 0], dash: [], path: [], last: [0, 0], start: [0, 0], clips: null }); }
  get canvas() { return CTX.get(this).c; } getContextAttributes() { return { alpha: true, colorSpace: 'srgb', desynchronized: false, willReadFrequently: false }; } isContextLost() { return false; }
  save() { const x = CTX.get(this); x.stack.push([{ ...x.s }, x.m.slice(), x.dash, x.clips]); } restore() { const x = CTX.get(this), p = x.stack.pop(); if (p) [x.s, x.m, x.dash, x.clips] = p; } reset() { const x = CTX.get(this); resetCtx(x); st(x.c).q = []; st(x.c).qi = []; rawPixels(x.c).fill(0); }
  transform(a, b, c, d, e, f) { const x = CTX.get(this), m = x.m; x.m = [m[0] * a + m[2] * b, m[1] * a + m[3] * b, m[0] * c + m[2] * d, m[1] * c + m[3] * d, m[0] * e + m[2] * f + m[4], m[1] * e + m[3] * f + m[5]]; }
  setTransform(a, b, c, d, e, f) { CTX.get(this).m = typeof a === 'object' && a ? [a.a ?? 1, a.b ?? 0, a.c ?? 0, a.d ?? 1, a.e ?? 0, a.f ?? 0] : a === undefined ? [1, 0, 0, 1, 0, 0] : [a, b, c, d, e, f].map(Number); } resetTransform() { this.setTransform(); }
  getTransform() { const [a, b, c, d, e, f] = CTX.get(this).m; return G.DOMMatrix ? new G.DOMMatrix([a, b, c, d, e, f]) : { a, b, c, d, e, f, is2D: true }; } scale(x, y) { this.transform(x, 0, 0, y, 0, 0); } translate(x, y) { this.transform(1, 0, 0, 1, x, y); } rotate(r) { this.transform(Math.cos(r), Math.sin(r), -Math.sin(r), Math.cos(r), 0, 0); }
  fillRect(x, y, w, h) { put(this, { p: rectPath(this, x, y, w, h), ...styleOf(this, 'fillStyle') }); } clearRect(x, y, w, h) { put(this, { o: 'clear', p: rectPath(this, x, y, w, h) }, true); }
  strokeRect(x, y, w, h) { put(this, { p: rectPath(this, x, y, w, h), ...styleOf(this, 'strokeStyle'), ...lineOf(this) }); }
  beginPath() { CTX.get(this).path = []; } fill(p, r) { const [q, e] = pickPath(this, p, r); put(this, { p: q, e, ...styleOf(this, 'fillStyle') }); } stroke(p) { put(this, { p: pickPath(this, p)[0], ...styleOf(this, 'strokeStyle'), ...lineOf(this) }); }
  clip(p, r) { const x = CTX.get(this), [q, e] = pickPath(this, p, r); x.clips = [...x.clips || [], { p: q.slice(), e }]; }
  fillText(t, x, y, max) { textCmd(this, t, x, y, max, styleOf(this, 'fillStyle')); } strokeText(t, x, y, max) { textCmd(this, t, x, y, max, { ...styleOf(this, 'strokeStyle'), ...lineOf(this) }); }
  drawImage(im, ...a) { const i = imageOf(im); if (![2, 4, 8].includes(a.length)) throw new TypeError(`Failed to execute 'drawImage' on 'CanvasRenderingContext2D': ${a.length + 1} is not a valid argument count.`); if (!i || !a.every(v => Number.isFinite(+v))) return; a = a.map(Number); let [sx, sy, sw, sh, x, y, w, h] = a.length === 8 ? a : [0, 0, i[0], i[1], a[0], a[1], a[2] ?? i[0], a[3] ?? i[1]]; if (!sw || !sh || !w || !h) return; put(this, { p: rectPath(this, x, y, w, h), i, s: [sx, sy, sw, sh], d: [x, y, w, h], q: CTX.get(this).s.imageSmoothingEnabled }); }
  isPointInPath(p, x, y, r) { let q, e; if (P2.has(p)) [q, e] = pickPath(this, p, r); else { e = y === 'evenodd'; y = x; x = p; q = CTX.get(this).path; } return inPath(q, e, +x, +y); }
  isPointInStroke(p, x, y) { let q; if (P2.has(p)) q = pickPath(this, p)[0]; else { y = x; x = p; q = CTX.get(this).path; } return inPath(q, false, +x, +y, { ...lineOf(this), m: CTX.get(this).m }); }
  drawFocusIfNeeded() {}
  measureText(t) { const s = CTX.get(this).s, z = lenPx((/([\d.]+)(px|pt|em|rem)/.exec(s.font) || ['10px'])[0]) || 10, bold = /\b(bold|[6-9]00)\b/.test(s.font) ? 1.06 : 1, mono = /mono|courier/i.test(s.font); let w = 0; const nat = op.measureText(s.font, String(t)); if (nat) w = nat[0]; else { for (const ch of String(t)) w += mono ? 0.6 : charW(ch); w *= z * bold; } const left = s.textAlign === 'center' ? w / 2 : /right|end/.test(s.textAlign) ? w : 0; return new TextMetrics(INTERNAL, { width: w, actualBoundingBoxLeft: left, actualBoundingBoxRight: w - left, actualBoundingBoxAscent: z * 0.73, actualBoundingBoxDescent: z * 0.21, fontBoundingBoxAscent: z * 0.905, fontBoundingBoxDescent: z * 0.212, emHeightAscent: z * 0.8, emHeightDescent: z * 0.2, alphabeticBaseline: 0, hangingBaseline: z * 0.72, ideographicBaseline: -z * 0.21 }); }
  createImageData(w, h) { return typeof w === 'object' ? new G.ImageData(w.width, w.height) : new G.ImageData(Math.abs(w), Math.abs(h)); }
  getImageData(x, y, w, h) { x |= 0; y |= 0; w |= 0; h |= 0; if (!w || !h) throw err('The source width or height is 0.', 'IndexSizeError'); if (w < 0) { x += w; w = -w; } if (h < 0) { y += h; h = -h; } const c = CTX.get(this).c, p = noisy(pixels(c)), W = c.width, o = new G.ImageData(w, h), x0 = Math.max(0, x), x1 = Math.min(W, x + w); if (x1 > x0) for (let j = 0; j < h; j++) { const yy = y + j; if (yy >= 0 && yy < c.height) o.data.set(p.subarray((yy * W + x0) * 4, (yy * W + x1) * 4), (j * w + x0 - x) * 4); } return o; }
  putImageData(d, x, y) { const c = CTX.get(this).c, p = pixels(c), W = c.width; x |= 0; y |= 0; const x0 = Math.max(0, x), x1 = Math.min(W, x + d.width); if (x1 > x0) for (let j = 0; j < d.height; j++) { const yy = y + j; if (yy >= 0 && yy < c.height) p.set(d.data.subarray((j * d.width + x0 - x) * 4, (j * d.width + x1 - x) * 4), (yy * W + x0) * 4); } }
  createLinearGradient(a, b, c, d) { return new CanvasGradient(INTERNAL, finite([a, b, c, d])); } createRadialGradient(a, b, r, c, d, q) { if (r < 0 || q < 0) throw err('The radius provided is negative.', 'IndexSizeError'); return new CanvasGradient(INTERNAL, finite([a, b, r, c, d, q])); } createConicGradient() { throw notSupported('createConicGradient'); }
  createPattern(im, r) { if (r !== 'repeat' && r !== '' && r !== null) throw notSupported(`Canvas pattern repetition '${r}'`); const i = imageOf(im); return i ? new CanvasPattern(INTERNAL, i) : null; } setLineDash(a) { a = [...a].map(Number); if (a.every(v => v >= 0 && Number.isFinite(v))) CTX.get(this).dash = a.length % 2 ? [...a, ...a] : a; } getLineDash() { return CTX.get(this).dash.slice(); }
}
for (const C of [CanvasRenderingContext2D, Path2D]) for (const m in PATHS) Real.defineProperty(C.prototype, m, { value: PATHS[m], writable: true, configurable: true, enumerable: true });
const finite = a => { a = a.map(Number); if (!a.every(Number.isFinite)) throw new TypeError('The provided double value is non-finite.'); return a; };
const resetCtx = x => { x.s = { ...CDEF }; x.m = [1, 0, 0, 1, 0, 0]; x.stack = []; x.dash = []; x.path = []; x.clips = null; };
const rectPath = (c, x, y, w, h) => { x = +x; y = +y; w = +w; h = +h; return [x, y, w, h].every(Number.isFinite) ? movePath([0, x, y, 1, x + w, y, 1, x + w, y + h, 1, x, y + h, 4], CTX.get(c).m) : []; };
const pickPath = (c, p, r) => P2.has(p) ? [movePath(P2.get(p).path, CTX.get(c).m), r === 'evenodd'] : [CTX.get(c).path, p === 'evenodd'];
const styleOf = (c, k) => { const v = CTX.get(c).s[k], g = GRAD.get(v), p = PAT.get(v); return g ? { g: [g[0], g[1].slice()] } : p ? { i: p.i, pm: p.m } : { c: parseColor(v) || [0, 0, 0, 1] }; };
const lineOf = c => { const { s, dash } = CTX.get(c), o = { w: s.lineWidth, lc: s.lineCap, lj: s.lineJoin, ml: s.miterLimit }; if (dash.some(v => v > 0)) { o.ld = dash; o.do = s.lineDashOffset; } return o; };
// `clear` ignores alpha, composite mode and shadow
const put = (c, o, clear) => {
  const x = CTX.get(c), s = x.s, e = st(x.c); if (o.p && !o.p.length) return; op.changed(2); if (!e.q) { e.q = []; e.qi = []; } o.m = x.m; if (o.pm) o.m = mul(x.m, o.pm); if (x.clips) o.k = x.clips;
  if (!clear) { if (s.globalAlpha !== 1) o.a = s.globalAlpha; if (s.globalCompositeOperation !== 'source-over') o.b = s.globalCompositeOperation; if (s.shadowBlur || s.shadowOffsetX || s.shadowOffsetY) { const k = parseColor(s.shadowColor); if (k && k[3] > 0) o.sh = [k, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY]; } }
  if (o.i) { let n = e.qi.indexOf(o.i[2]); if (n < 0) n = e.qi.push(o.i[2]) - 1; o.iw = o.i[0]; o.ih = o.i[1]; o.i = n; }
  e.q.push(o.p === x.path ? { ...o, p: o.p.slice() } : o); if (e.q.length >= 2000 || e.qi.length > 50) flush(x.c);
};
const textCmd = (c, t, x, y, max, o) => { const s = CTX.get(c).s; x = +x; y = +y; if (!Number.isFinite(x) || !Number.isFinite(y)) return; put(c, { t: String(t).replace(/[\t\n\f\r]/g, ' '), f: s.font, at: [x, y], x: max === undefined ? null : +max, l: s.direction === 'rtl' && /start|end/.test(s.textAlign) ? s.textAlign === 'start' ? 'right' : 'left' : s.textAlign, v: s.textBaseline, ...o }); };
const inPath = (p, e, x, y, line) => { if (!p.length || !Number.isFinite(x) || !Number.isFinite(y)) return false; const b = new Uint8ClampedArray(4), t = [1, 0, 0, 1, 0.5 - x, 0.5 - y]; op.draw(1, 1, b, JSON.stringify([{ p: movePath(p, t), e, c: [0, 0, 0, 1], ...line, m: line ? mul(t, line.m) : IDM }]), []); return b[3] > 127; };
// [width, height, RGBA] of something that can be drawn; null when it is not loaded
const imageOf = im => {
  if (im instanceof H.HTMLCanvasElement) { if (!im.width || !im.height) throw err('The image argument is a canvas element with a width or height of 0.', 'InvalidStateError'); return [im.width, im.height, pixels(im).slice()]; }
  if (im instanceof H.HTMLImageElement) { const s = st(im), u = im.src; if (s.decUrl === u) return s.dec; let b = s.imgUrl === u ? s.bytes : null; const m = /^data:[^,]*;base64,(.*)$/is.exec(u); if (!b && m) try { b = Uint8Array.from(op.atob(decodeURIComponent(m[1])), c => c.charCodeAt(0)); } catch { } if (!b) return null; s.decUrl = u; return s.dec = op.decodeImage(b); }
  if (im instanceof H.HTMLVideoElement) return null; throw new TypeError("Failed to execute 'drawImage' on 'CanvasRenderingContext2D': this image source is not supported.");
};
for (const k in CDEF) refl(CanvasRenderingContext2D, k, { get() { return CTX.get(this).s[k]; }, set(v) { const s = CTX.get(this).s; if (/Style$|Color$/.test(k)) { if (v instanceof CanvasGradient || v instanceof CanvasPattern) { s[k] = v; return; } const c = parseColor(String(v)); if (c) s[k] = c[3] === 1 ? '#' + c.slice(0, 3).map(x => x.toString(16).padStart(2, '0')).join('') : colorText(c); } else if (typeof CDEF[k] === 'number') { v = Number(v); if (Number.isFinite(v)) s[k] = v; } else s[k] = typeof CDEF[k] === 'boolean' ? !!v : String(v); } });
pub('CanvasRenderingContext2D', CanvasRenderingContext2D);
const charW = c => c === ' ' || /[.,:;'!|ijl]/.test(c) ? 0.28 : /[ftr()\[\]-]/.test(c) ? 0.33 : /[mwMW@%]/.test(c) ? 0.86 : /[A-Z&]/.test(c) ? 0.69 : c.codePointAt(0) > 0x2e80 ? 1 : 0.54;
return { TextMetrics, ImageData, CanvasGradient, CanvasPattern, Path2D, CanvasRenderingContext2D, CTX, pixels, resetCtx };
});
// A few pixels change by one step, the same ones each time: the picture is different for each identity seed.
const noisy = p => { const n = I.fingerprint?.().canvasNoise; if (!n) return p; const q = p.slice(); for (let i = n % 7, k = 0; i * 4 < q.length && k < 64; k++, i += 7 + (n >>> k % 24 & 63)) if (q[i * 4 + 3]) { const j = i * 4 + (n >>> k % 24) % 3; q[j] ^= 1; } return q; };
const pngOf = c => { // uncompressed PNG
  const W = c.width, HH = c.height, p = noisy(canvas().pixels(c)), raw = new Uint8Array(HH * (W * 4 + 1)); for (let y = 0; y < HH; y++) raw.set(p.subarray(y * W * 4, (y + 1) * W * 4), y * (W * 4 + 1) + 1);
  const T = pngOf.t ||= Uint32Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ n >>> 1 : n >>> 1; return n >>> 0; }), out = [137, 80, 78, 71, 13, 10, 26, 10], parts = [Uint8Array.from(out)]; const u32 = n => [n >>> 24, n >>> 16 & 255, n >>> 8 & 255, n & 255];
  const chunk = (t, d) => { const b = new Uint8Array(d.length + 12); b.set(u32(d.length)); b.set([...t].map(x => x.charCodeAt(0)), 4); b.set(d, 8); let r = -1; for (let i = 4; i < d.length + 8; i++) r = T[(r ^ b[i]) & 255] ^ r >>> 8; b.set(u32(~r >>> 0), d.length + 8); parts.push(b); };
  chunk('IHDR', Uint8Array.from([...u32(W), ...u32(HH), 8, 6, 0, 0, 0])); const nb = Math.max(1, Math.ceil(raw.length / 65535)), z = new Uint8Array(raw.length + nb * 5 + 6); z.set([0x78, 1]); let o = 2, a = 1, b = 0; for (let i = 0; i < nb; i++) { const s = raw.subarray(i * 65535, (i + 1) * 65535), n = s.length; z.set([i === nb - 1 ? 1 : 0, n & 255, n >> 8, ~n & 255, ~n >> 8 & 255], o); z.set(s, o + 5); o += 5 + n; } for (let i = 0; i < raw.length; i++) { a += raw[i]; if (a >= 65521) a -= 65521; b += a; if (b >= 65521) b -= 65521; } z.set(u32((b << 16 | a) >>> 0), o); chunk('IDAT', z); chunk('IEND', new Uint8Array(0));
  const all = new Uint8Array(parts.reduce((n, x) => n + x.length, 0)); let i = 0; for (const x of parts) { all.set(x, i); i += x.length; } return all;
};
const canvasSize = (a, d) => ({ get() { return parseIntAttr(ga(this, a)) ?? d; }, set(v) { sa(this, a, String(v >>> 0)); const s = st(this); s.px = null; s.q = []; s.qi = []; if (s.ctx) canvas().resetCtx(canvas().CTX.get(s.ctx)); } }); on('HTMLCanvasElement', () => { refl(H.HTMLCanvasElement, 'width', canvasSize('width', 300)); refl(H.HTMLCanvasElement, 'height', canvasSize('height', 150));
def(H.HTMLCanvasElement.prototype, {
  getContext(t) { if (!arguments.length) throw new TypeError("Failed to execute 'getContext' on 'HTMLCanvasElement': 1 argument required, but only 0 present."); if (String(t) !== '2d') return null; const s = st(this); return s.ctx ||= new (canvas().CanvasRenderingContext2D)(INTERNAL, this); },
  toDataURL() { if (I.far !== undefined && !st(this).ctx) return I.far('toDataURL', idOf(this)); if (!this.width || !this.height) return 'data:,'; const b = pngOf(this); let s = ''; for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode.apply(null, b.subarray(i, i + 8192)); return 'data:image/png;base64,' + op.btoa(s); },
  toBlob(f) { task(() => f(this.width && this.height ? new G.Blob([pngOf(this)], { type: 'image/png' }) : null)); }, captureStream() { throw notSupported('Canvas capture'); }, transferControlToOffscreen() { throw notSupported('OffscreenCanvas'); },
}); });

// ---------- SVG and MathML ----------
class SVGElement extends Element { get ownerSVGElement() { return N(op.closest(op.parent(idOf(this)), 'svg')); } get viewportElement() { return this.ownerSVGElement; } }
def(SVGElement.prototype, focusMixin); reflect(SVGElement, { str: 'nonce', bool: 'autofocus' }); expose('SVGElement', SVGElement); I.SVGElement = SVGElement;
class SVGAnimatedString { #e; #a; constructor(k, e, a) { illegal(k); this.#e = e; this.#a = a; } get baseVal() { return ga(this.#e, this.#a) ?? ''; } set baseVal(v) { sa(this.#e, this.#a, v); } get animVal() { return this.baseVal; } } expose('SVGAnimatedString', SVGAnimatedString);
refl(SVGElement, 'className', { get() { const s = st(this); return s.cls ||= new SVGAnimatedString(INTERNAL, this, 'class'); } });
class SVGLength { #g; #s; constructor(k, g, s) { illegal(k); this.#g = g; this.#s = s; } get value() { return lenPx(this.#g()) || parseFloat(this.#g()) || 0; } set value(v) { this.#s(String(+v)); } get valueInSpecifiedUnits() { return parseFloat(this.#g()) || 0; } get valueAsString() { return this.#g(); } set valueAsString(v) { this.#s(v); } get unitType() { return /%$/.test(this.#g()) ? 2 : /px$/.test(this.#g()) ? 5 : 1; } } expose('SVGLength', SVGLength);
class SVGAnimatedLength { #v; constructor(k, e, a, d) { illegal(k); this.#v = new SVGLength(INTERNAL, () => ga(e, a) ?? d, v => sa(e, a, v)); } get baseVal() { return this.#v; } get animVal() { return this.#v; } } expose('SVGAnimatedLength', SVGAnimatedLength);
const slen = (C, ps, d = '0') => { for (const p of ps.split(' ')) refl(C, p, { get() { const s = st(this); return s['L' + p] ||= new SVGAnimatedLength(INTERNAL, this, p, d); } }); };
// Made on first use: a page without SVG would pay for some sixty classes. The spec has the name without SVG...Element, then the tag
const SVG_SPEC = ' Graphics/ Geometry/ TextContent/ TextPositioning/ Gradient/ Animation/ SVG/svg/ Path/path/ Rect/rect/ Circle/circle/ Ellipse/ellipse/ Line/line/ Polyline/polyline/ Polygon/polygon/ G/g/ Defs/defs/ Use/use/ Image/image/ A/a/ Switch/switch/ ForeignObject/foreignObject/ Text/text/ TSpan/tspan/ TextPath/textPath/ LinearGradient/linearGradient/ RadialGradient/radialGradient/ Animate/animate/ AnimateMotion/animateMotion/ AnimateTransform/animateTransform/ Set/set/ Symbol/symbol/ Title/title/ Desc/desc/ Stop/stop/ Mask/mask/ Marker/marker/ Pattern/pattern/ Filter/filter/ Metadata/metadata/ View/view/ Script/script/ Style/style/ ClipPath/clipPath/ MPath/mpath/ FEBlend/feBlend/ FEColorMatrix/feColorMatrix/ FEComponentTransfer/feComponentTransfer/ FEComposite/feComposite/ FEConvolveMatrix/feConvolveMatrix/ FEDiffuseLighting/feDiffuseLighting/ FEDisplacementMap/feDisplacementMap/ FEDistantLight/feDistantLight/ FEDropShadow/feDropShadow/ FEFlood/feFlood/ FEFuncA/feFuncA/ FEFuncB/feFuncB/ FEFuncG/feFuncG/ FEFuncR/feFuncR/ FEGaussianBlur/feGaussianBlur/ FEImage/feImage/ FEMerge/feMerge/ FEMergeNode/feMergeNode/ FEMorphology/feMorphology/ FEOffset/feOffset/ FEPointLight/fePointLight/ FESpecularLighting/feSpecularLighting/ FESpotLight/feSpotLight/ FETile/feTile/ FETurbulence/feTurbulence/ ';
const SVG_BASE = { Geometry: 'Graphics', TextContent: 'Graphics', TextPositioning: 'TextContent', SVG: 'Graphics', Path: 'Geometry', Rect: 'Geometry', Circle: 'Geometry', Ellipse: 'Geometry', Line: 'Geometry', Polyline: 'Geometry', Polygon: 'Geometry', G: 'Graphics', Defs: 'Graphics', Use: 'Graphics', Image: 'Graphics', A: 'Graphics', Switch: 'Graphics', ForeignObject: 'Graphics', Text: 'TextPositioning', TSpan: 'TextPositioning', TextPath: 'TextContent', LinearGradient: 'Gradient', RadialGradient: 'Gradient', Animate: 'Animation', AnimateMotion: 'Animation', AnimateTransform: 'Animation', Set: 'Animation' };
const SVG_LEN = { Rect: 'x y width height rx ry', Circle: 'cx cy r', Ellipse: 'cx cy rx ry', Line: 'x1 y1 x2 y2', Use: 'x y width height', Image: 'x y width height', ForeignObject: 'x y width height' };
const SVG_MORE = {
  Graphics: C => def(C.prototype, { getBBox() { const r = pageRect(this); let o = [0, 0]; const s = this.ownerSVGElement; if (s) o = pageRect(s); return mkRect(r[0] - o[0], r[1] - o[1], r[2], r[3]); }, getCTM() { return G.DOMMatrix ? new G.DOMMatrix() : null; }, getScreenCTM() { return G.DOMMatrix ? new G.DOMMatrix() : null; } }),
  Geometry: C => def(C.prototype, { getTotalLength() { throw notSupported('SVG path measurement'); }, getPointAtLength() { throw notSupported('SVG path measurement'); } }),
  TextContent: C => def(C.prototype, { getComputedTextLength() { return pageRect(this)[2]; }, getNumberOfChars() { return this.textContent.length; } }),
  SVG: C => { slen(C, 'x y'); slen(C, 'width height', '100%'); def(C.prototype, { createSVGRect() { return mkRect(0, 0, 0, 0); }, createSVGPoint() { return G.DOMPoint ? new G.DOMPoint() : { x: 0, y: 0 }; }, createSVGMatrix() { if (!G.DOMMatrix) throw notSupported('SVGMatrix'); return new G.DOMMatrix(); }, getElementById(i) { return descend(this, '#' + G.CSS.escape(i))[0] || null; }, pauseAnimations() {}, unpauseAnimations() {}, animationsPaused() { return false; }, get currentScale() { return 1; } }); },
  Style: C => def(C.prototype, { get sheet() { return ownedSheet(this); } }),
};
const svgMade = new Map();
const svgClass = n => {
  let C = svgMade.get(n); if (C) return C; const base = SVG_BASE[n];
  svgMade.set(n, C = newClass(`SVG${n}Element`, base ? svgClass(base) : SVGElement)); SVG_MORE[n]?.(C); if (SVG_LEN[n]) slen(C, SVG_LEN[n]);
  if (/^(Use|Image|A|TextPath|Script|LinearGradient|RadialGradient|Pattern|FEImage)$/.test(n)) refl(C, 'href', { get() { const s = st(this); return s.href ||= new SVGAnimatedString(INTERNAL, this, has(this, 'href') || !has(this, 'xlink:href') ? 'href' : 'xlink:href'); } });
  return C;
};
const svgByTag = t => { const n = nameOf(SVG_SPEC, t); return n === null ? SVGElement : svgClass(n); };
// Names on window whose value is made when a script reads it (runtime.rs: `build_snapshot`, `lazy_class`)
const namesIn = (spec, ns) => spec.trim().split(' ').map(e => ns + e.slice(0, e.indexOf('/')) + 'Element');
{ const other = hooks.lazyClass; I.lazyNames.push(...namesIn(SVG_SPEC, 'SVG'), ...namesIn(HTML_SPEC, 'HTML'), ...Object.keys(SHORT_CTORS));
  hooks.lazyClass = name => name.startsWith('SVG') ? svgClass(name.slice(3, -7)) : name.startsWith('HTML') ? H[name] : name in SHORT_CTORS ? named(name) : other(name); }
I.onClass = on;
class MathMLElement extends Element {} I.MathMLElement = MathMLElement; def(MathMLElement.prototype, focusMixin); expose('MathMLElement', MathMLElement);
for (const t of 'abbr acronym address article aside b basefont bdi bdo big center cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav nobr noembed noframes noscript plaintext rb rp rt rtc ruby s samp search section small strike strong sub summary sup tt u var wbr'.split(' ')) I.defineTag(t, HTMLElement);
I.defaultClass = { [HTML_NS]: local => { if (local.includes('-')) return HTMLElement; const n = nameOf(HTML_SPEC, local); return n === null ? H.HTMLUnknownElement : H[`HTML${n}Element`]; }, [SVG_NS]: svgByTag, [MATH_NS]: () => MathMLElement };
I.clearTagCache();

// ---------- custom elements ----------
const report = e => { if (I.reportException) I.reportException(e); else if (G.reportError) G.reportError(e); else op.reportError(String(e), e?.stack || ''); };
const react = (el, cb, args) => { const f = st(el).def?.cbs[cb]; if (f) try { f.apply(el, args); } catch (e) { report(e); } };
const defOf = el => { const l = tag(el), d = CE.byName.get(l); if (d) return d.local === l ? d : null; if (!CE.is) return null; const is = st(el).is ?? ga(el, 'is'); const e = is && CE.byName.get(is); return e && e.local === l && e.local !== e.name ? e : null; };
const upgrade = (el, d = defOf(el)) => {
  const s = st(el); if (!d || s.ce) return; s.ce = 'failed'; s.def = d;
  d.stack.push(el); try { const r = new d.ctor(); if (r !== el) throw new TypeError('The custom element constructor returned a different element.'); s.ce = 'custom'; op.setState(idOf(el), 8, 8); } catch (e) { s.def = null; op.setState(idOf(el), 8, 0); report(e); return; } finally { d.stack.pop(); }
  if (d.observed.size) { const a = op.attrs(idOf(el)); for (let i = 0; i < a.length; i += 3) if (d.observed.has(a[i])) react(el, 'attributeChangedCallback', [a[i], null, a[i + 2], a[i + 1] || null]); }
  if (d.formAssociated) { const f = formOwner(el); if (f) react(el, 'formAssociatedCallback', [f]); if (isDisabled(el)) react(el, 'formDisabledCallback', [true]); }
  if (op.isConnected(idOf(el)) && !s.conn) { s.conn = true; react(el, 'connectedCallback', []); }
};
const ceIn = (node, sel) => { const id = idOf(node), out = []; if (node.nodeType === 1 && op.matches(id, sel)) out.push(node); const add = r => { for (const i of op.queryAll(r, sel)) out.push(N(i)); }; add(id); for (const h of CE.hosts || []) { const r = op.shadow(idOf(h)); if (r !== -1 && (h === node || shadowContains(node, h))) add(r); } return out; };
const shadowContains = (a, n) => { for (let i = idOf(n), t = idOf(a); i !== -1;) { if (i === t) return true; const p = op.parent(i); i = p !== -1 ? p : op.nodeType(i) === 11 ? op.shadowHost(i) : -1; } return false; };
CE.hosts = new Set();
// 10-dom.js calls these after tree and attribute changes made by script.
I.ce = {
  get active() { return CE.byName.size > 0; },
  connected(node) { if (!CE.byName.size || !op.isConnected(idOf(node)) || node.nodeType !== 1 && node.nodeType !== 11 && node.nodeType !== 9) return; for (const el of ceIn(node, CE.sel)) { const s = st(el); if (!s.ce) upgrade(el); else if (s.ce === 'custom' && !s.conn && op.isConnected(idOf(el))) { s.conn = true; react(el, 'connectedCallback', []); } } },
  disconnected(node) { if (!CE.byName.size || node.nodeType !== 1) return; for (const el of ceIn(node, CE.sel)) { const s = st(el); if (s.conn && !op.isConnected(idOf(el))) { s.conn = false; react(el, 'disconnectedCallback', []); } } },
  attribute(el, name, old, val, ns) { const s = states.get(el), d = s && s.def; if (d && s.ce === 'custom') { if (d.observed.has(name)) react(el, 'attributeChangedCallback', [name, old, val, ns || null]); if (d.formAssociated && name === 'disabled') react(el, 'formDisabledCallback', [val !== null]); } },
  adopted(el, from, to) { react(el, 'adoptedCallback', [from, to]); },
  // For document.createElement: the finished element, or null when no definition applies.
  create(local, is) { const d = CE.byName.get(is || local); if (!d || d.local !== local) return null; if (d.name === local) try { const el = new d.ctor(); if (!(el instanceof HTMLElement)) throw new TypeError('The result must implement HTMLElement interface'); return el; } catch (e) { report(e); const el = N(op.createElement(local)); Object.setPrototypeOf(el, H.HTMLUnknownElement.prototype); st(el).ce = 'failed'; return el; } const el = N(op.createElement(local)); st(el).is = is; upgrade(el, d); return el; },
  // A clone keeps the is value of its original.
  cloned(from, to) { const is = states.get(from)?.is; if (is && !st(to).ce) { st(to).is = is; upgrade(to); } },
  scan() { if (CE.byName.size) I.ce.connected(G.document); },
};
{ const old = hooks.readyState; hooks.readyState = s => { I.ce.scan(); if (I.page.url.includes('#')) I.syncTarget(); return old?.(s); }; }
const PCEN = /^[a-z][^\0\t\n\f\r \/>A-Z]*-[^\0\t\n\f\r \/>A-Z]*$/, RESERVED = new Set('annotation-xml color-profile font-face font-face-src font-face-uri font-face-format font-face-name missing-glyph'.split(' '));
class CustomElementRegistry {
  constructor(k) { illegal(k); }
  define(name, ctor, o = {}) {
    name = String(name); if (typeof ctor !== 'function' || !ctor.prototype && !/^class/.test(ctor)) throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': parameter 2 is not of type 'Function'.");
    if (!PCEN.test(name) || RESERVED.has(name)) throw err(`Failed to execute 'define' on 'CustomElementRegistry': "${name}" is not a valid custom element name`, 'SyntaxError');
    if (CE.byName.has(name)) throw err(`Failed to execute 'define' on 'CustomElementRegistry': the name "${name}" has already been used with this registry`, 'NotSupportedError'); if (CE.byCtor.has(ctor)) throw err("Failed to execute 'define' on 'CustomElementRegistry': this constructor has already been used with this registry", 'NotSupportedError');
    const local = o?.extends ? String(o.extends) : name; if (o?.extends && local.includes('-')) throw err(`"${local}" is a valid custom element name`, 'NotSupportedError');
    const p = ctor.prototype; if (p === null || typeof p !== 'object') throw new TypeError("Failed to execute 'define' on 'CustomElementRegistry': constructor prototype is not an object");
    const cbs = {}; for (const c of ['connectedCallback', 'disconnectedCallback', 'adoptedCallback', 'attributeChangedCallback', 'connectedMoveCallback', 'formAssociatedCallback', 'formDisabledCallback', 'formResetCallback', 'formStateRestoreCallback']) { const f = p[c]; if (f !== undefined) { if (typeof f !== 'function') throw new TypeError(`The provided value for '${c}' is not a function.`); cbs[c] = f; } }
    const d = { name, local, ctor, cbs, stack: [], observed: new Set(cbs.attributeChangedCallback ? [...ctor.observedAttributes || []].map(String) : []), formAssociated: !!ctor.formAssociated, disableInternals: [...ctor.disabledFeatures || []].includes('internals'), disableShadow: [...ctor.disabledFeatures || []].includes('shadow') };
    CE.byName.set(name, d); CE.byCtor.set(ctor, d); if (local !== name) CE.is = true; CE.sel = [...CE.byName.values()].map(x => x.local === x.name ? G.CSS.escape(x.name) : x.local).join(','); I.needsParserHook = true;

    const sel = local === name ? G.CSS.escape(name) : `${local}[is="${name}"]`; for (const el of ceIn(G.document, sel)) upgrade(el, d);
    const w = CE.when.get(name); if (w) { CE.when.delete(name); w.resolve(ctor); }
  }
  get(n) { return CE.byName.get(String(n))?.ctor; } getName(c) { return CE.byCtor.get(c)?.name ?? null; }
  whenDefined(n) { n = String(n); if (!PCEN.test(n) || RESERVED.has(n)) return Promise.reject(err(`"${n}" is not a valid custom element name`, 'SyntaxError')); const d = CE.byName.get(n); if (d) return Promise.resolve(d.ctor); let w = CE.when.get(n); if (!w) CE.when.set(n, w = Promise.withResolvers()); return w.promise; }
  upgrade(r) { if (CE.byName.size) for (const el of ceIn(r, CE.sel)) upgrade(el); }
}
expose('CustomElementRegistry', CustomElementRegistry); const registry = new CustomElementRegistry(INTERNAL); Object.defineProperty(G, 'customElements', { get: () => I.far === undefined ? registry : null, configurable: true, enumerable: true });
const internals = I.lib('CustomStateSet ElementInternals', () => {
class CustomStateSet extends Set {} pub('CustomStateSet', CustomStateSet);
class ElementInternals {
  #e; #s = new CustomStateSet(); constructor(k, e) { illegal(k); this.#e = e; }
  #f() { if (!st(this.#e).def?.formAssociated) throw err('The target element is not a form-associated custom element.', 'NotSupportedError'); return this.#e; }
  get shadowRoot() { return N(op.shadow(idOf(this.#e))); } get states() { return this.#s; } get form() { return formOwner(this.#f()); } get labels() { return collProxy(G.NodeList, () => labelsOf(this.#f()), { name: false }); } get willValidate() { return willValidate(this.#f()); } get validity() { const s = st(this.#f()); return s.validity ||= new ValidityState(INTERNAL, this.#e); } get validationMessage() { return st(this.#f()).vmsg || ''; }
  setFormValue(v, state) { const s = st(this.#f()); s.formValue = v; s.formState = state === undefined ? v : state; }
  setValidity(f = {}, m = '') { const s = st(this.#f()), any = VKEYS.some(k => f[k]); if (any && !m) throw new TypeError("Failed to execute 'setValidity' on 'ElementInternals': The second argument should not be empty if one or more flags in the first argument are true."); s.flags = any ? { ...f } : {}; s.vmsg = any ? String(m) : ''; }
  checkValidity() { const e = this.#f(); if (!willValidate(e) || !VKEYS.some(k => st(e).flags?.[k])) return true; fire(e, 'invalid', { cancelable: true }); return false; } reportValidity() { return this.checkValidity(); }
}
for (const n of ARIA.split(' ')) { const V = new WeakMap(); refl(ElementInternals, 'aria' + n, { get() { return V.get(this) ?? null; }, set(v) { V.set(this, v); } }); } { const V = new WeakMap(); refl(ElementInternals, 'role', { get() { return V.get(this) ?? null; }, set(v) { V.set(this, v); } }); } pub('ElementInternals', ElementInternals);
return { CustomStateSet, ElementInternals };
});

// ---------- shadow DOM and slots ----------
const slotOpts = new WeakMap(), HOSTS = /^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/;
const attachShadow0 = Element.prototype.attachShadow;
def(Element.prototype, { attachShadow(o) { if (defOf(this)?.disableShadow) throw err("Failed to execute 'attachShadow' on 'Element': attachShadow() is disabled by disabledFeatures static field.", 'NotSupportedError'); return attachShadow0.call(this, o); } });
I.shadowAttached = (host, root, o = {}) => { CE.hosts.add(host); slotOpts.set(root, o); };
const manual = r => slotOpts.get(r)?.slotAssignment === 'manual';
const slotFor = (host, node) => { const r = N(op.shadow(idOf(host))); if (!r) return null; const sl = descend(r, 'slot'); if (manual(r)) return sl.find(s => st(s).assigned?.includes(node)) || null; const n = node.nodeType === 1 ? ga(node, 'slot') ?? '' : ''; return sl.find(s => (ga(s, 'name') ?? '') === n) || null; };
const assigned = s => { const r = s.getRootNode(), h = r.host; if (!h) return []; if (manual(r)) return (st(s).assigned || []).filter(n => n.parentNode === h); return [...h.childNodes].filter(n => (n.nodeType === 1 || n.nodeType === 3) && slotFor(h, n) === s); };
const flat = s => { let a = assigned(s); if (!a.length && s.getRootNode().host) a = [...s.childNodes].filter(n => n.nodeType === 1 || n.nodeType === 3); return a.flatMap(n => isHTML(n, 'slot') && n.getRootNode().host ? flat(n) : [n]); };
on('HTMLSlotElement', () => { def(H.HTMLSlotElement.prototype, { assignedNodes(o) { return o?.flatten ? flat(this) : assigned(this); }, assignedElements(o) { return this.assignedNodes(o).filter(n => n.nodeType === 1); }, assign(...n) { st(this).assigned = n; I.slotChange(this); } }); });
const assignedSlot = { get assignedSlot() { const p = this.parentNode; if (!p || p.nodeType !== 1) return null; const s = slotFor(p, this); return s && slotOpts.get(s.getRootNode())?.mode !== 'closed' ? s : null; } }; def(Element.prototype, assignedSlot); if (G.Text) def(G.Text.prototype, assignedSlot); if (!('slot' in Element.prototype)) refl(Element, 'slot', R.str('slot'));
const slotQ = new Set(); I.slotChange = s => { if (!slotQ.size) microtask(() => { const q = [...slotQ]; slotQ.clear(); for (const x of q) fire(x, 'slotchange', { bubbles: true }); }); slotQ.add(s); };
// To be called with a host whose children changed.
I.hostChildrenChanged = h => { const r = N(op.shadow(idOf(h))); if (r) for (const s of descend(r, 'slot')) { const a = assigned(s), o = st(s).last || []; if (a.length !== o.length || a.some((x, i) => x !== o[i])) { st(s).last = a; I.slotChange(s); } } };

// ---------- Range, StaticRange, Selection ----------
const isChar = n => n.nodeType === 3 || n.nodeType === 4 || n.nodeType === 8 || n.nodeType === 7;
const nlen = n => n.nodeType === 10 ? 0 : isChar(n) ? n.data.length : n.childNodes.length;
const ranges = I.lib('AbstractRange StaticRange Range Selection', () => {
const nindex = n => { let i = 0, id = idOf(n); while ((id = op.prev(id)) !== -1) i++; return i; };
const rootOf = n => { while (n.parentNode) n = n.parentNode; return n; };
const RG = new WeakMap();
// -1, 0, 1: position of (a, ao) relative to (b, bo)
const cmpPt = (a, ao, b, bo) => {
  if (a === b) return Math.sign(ao - bo);
  if (a.contains(b)) { let c = b; while (c.parentNode !== a) c = c.parentNode; return nindex(c) < ao ? 1 : -1; }
  if (b.contains(a)) { let c = a; while (c.parentNode !== b) c = c.parentNode; return nindex(c) < bo ? -1 : 1; }
  return a.compareDocumentPosition(b) & 4 ? -1 : 1;
};
class AbstractRange { get startContainer() { return pts(this)[0]; } get startOffset() { return pts(this)[1]; } get endContainer() { return pts(this)[2]; } get endOffset() { return pts(this)[3]; } get collapsed() { const p = pts(this); return p[0] === p[2] && p[1] === p[3]; } }
pub('AbstractRange', AbstractRange);
// Offsets are clamped on read; removed containers are handled by rangeRemove.
const pts = r => { const p = RG.get(r); if (!p) throw new TypeError('Illegal invocation'); if (!p.fixed) { p[1] = Math.min(p[1], nlen(p[0])); p[3] = Math.min(p[3], nlen(p[2])); } return p; };
class StaticRange extends AbstractRange { constructor(o) { super(); if (!o || !o.startContainer || !o.endContainer) throw new TypeError("Failed to construct 'StaticRange': required members are undefined."); const p = [o.startContainer, o.startOffset >>> 0, o.endContainer, o.endOffset >>> 0]; p.fixed = true; RG.set(this, p); } } pub('StaticRange', StaticRange);
let live = []; live.max = 256;
const chk = (n, o) => { if (!(n instanceof Node)) throw new TypeError("parameter 1 is not of type 'Node'."); if (n.nodeType === 10) throw err('The node provided is of type "DocumentType".', 'InvalidNodeTypeError'); if (o > nlen(n)) throw err(`The offset ${o} is larger than the node's length (${nlen(n)}).`, 'IndexSizeError'); };
const parentOf = n => { const p = n.parentNode; if (!p) throw err('the given Node has no parent.', 'InvalidNodeTypeError'); return p; };
class Range extends AbstractRange {
  constructor() { super(); const d = G.document; RG.set(this, [d, 0, d, 0]); if (!live.length) { I.removeHooks.push(rangeRemove); I.ranges = I.addRanges === undefined ? rangeEdits : I.addRanges(rangeEdits, rangeRemove); I.hooksChanged(); } live.push(new WeakRef(this)); if (live.length > live.max) { live = live.filter(w => w.deref()); live.max = live.length * 2 + 256; } }
  get commonAncestorContainer() { const p = pts(this); let c = p[0]; while (!c.contains(p[2])) c = c.parentNode; return c; }
  setStart(n, o) { o >>>= 0; chk(n, o); const p = pts(this); if (rootOf(n) !== rootOf(p[0]) || cmpPt(n, o, p[2], p[3]) > 0) { p[2] = n; p[3] = o; } p[0] = n; p[1] = o; }
  setEnd(n, o) { o >>>= 0; chk(n, o); const p = pts(this); if (rootOf(n) !== rootOf(p[0]) || cmpPt(n, o, p[0], p[1]) < 0) { p[0] = n; p[1] = o; } p[2] = n; p[3] = o; }
  setStartBefore(n) { this.setStart(parentOf(n), nindex(n)); } setStartAfter(n) { this.setStart(parentOf(n), nindex(n) + 1); } setEndBefore(n) { this.setEnd(parentOf(n), nindex(n)); } setEndAfter(n) { this.setEnd(parentOf(n), nindex(n) + 1); }
  collapse(s = false) { const p = pts(this); if (s) { p[2] = p[0]; p[3] = p[1]; } else { p[0] = p[2]; p[1] = p[3]; } } selectNode(n) { const q = parentOf(n), i = nindex(n), p = pts(this); p[0] = p[2] = q; p[1] = i; p[3] = i + 1; } selectNodeContents(n) { chk(n, 0); const p = pts(this); p[0] = p[2] = n; p[1] = 0; p[3] = nlen(n); }
  compareBoundaryPoints(how, r) { how = how >>> 0 & 0xffff; if (how > 3) throw err('The comparison method provided must be one of START_TO_START, START_TO_END, END_TO_END, or END_TO_START.', 'NotSupportedError'); const a = pts(this), b = pts(r); if (rootOf(a[0]) !== rootOf(b[0])) throw err('The two Ranges are not in the same tree.', 'WrongDocumentError'); const [i, j] = [[0, 0], [2, 0], [2, 2], [0, 2]][how]; return cmpPt(a[i], a[i + 1], b[j], b[j + 1]); }
  comparePoint(n, o) { o >>>= 0; const p = pts(this); if (rootOf(n) !== rootOf(p[0])) throw err('The node provided is not in the same tree as the Range.', 'WrongDocumentError'); chk(n, o); return cmpPt(n, o, p[0], p[1]) < 0 ? -1 : cmpPt(n, o, p[2], p[3]) > 0 ? 1 : 0; } isPointInRange(n, o) { return rootOf(n) === rootOf(pts(this)[0]) && this.comparePoint(n, o) === 0; }
  intersectsNode(n) { const p = pts(this); if (rootOf(n) !== rootOf(p[0])) return false; const q = n.parentNode; if (!q) return true; const i = nindex(n); return cmpPt(q, i, p[2], p[3]) < 0 && cmpPt(q, i + 1, p[0], p[1]) > 0; }
  cloneRange() { const r = new Range(); RG.set(r, [...pts(this)]); return r; } detach() {}
  cloneContents() { return take(this, false); } extractContents() { return take(this, true); } deleteContents() { take(this, true); }
  insertNode(n) { const p = pts(this); let ref = p[0].nodeType === 3 ? p[0] : p[0].childNodes[p[1]] || null; if (n === p[0] || isChar(p[0]) && p[0].nodeType !== 3) throw err('The node cannot be inserted here.', 'HierarchyRequestError'); const col = this.collapsed; let par = ref ? ref.parentNode : p[0]; if (p[0].nodeType === 3) { ref = p[0].splitText(p[1]); par = ref.parentNode; } if (n === ref) ref = ref.nextSibling; if (n.parentNode) n.remove(); const cnt = n.nodeType === 11 ? n.childNodes.length : 1, at = ref ? nindex(ref) : par.childNodes.length; const e = [p[2], p[3]]; par.insertBefore(n, ref); if (col) { p[2] = par; p[3] = at + cnt; } else if (e[0] === par) p[3] = Math.min(e[1] + cnt, nlen(par)); }
  surroundContents(n) { const p = pts(this); if (/^(9|10|11)$/.test(n.nodeType)) throw err('The node provided is of an invalid type.', 'InvalidNodeTypeError'); const el = x => x.nodeType === 3 ? x.parentNode : x; if (el(p[0]) !== el(p[2])) throw err('The Range has partially selected a non-Text node.', 'InvalidStateError'); const f = this.extractContents(); n.replaceChildren(); this.insertNode(n); n.appendChild(f); this.selectNode(n); }
  createContextualFragment(h) { let c = pts(this)[0]; if (c.nodeType !== 1) c = c.parentElement || G.document.body || G.document.documentElement; const f = N(op.parseFragment(idOf(c), String(h))); I.trackScripts(idOf(f)); return f; }
  toString() { const p = pts(this); if (p[0] === p[2] && p[0].nodeType === 3) return p[0].data.slice(p[1], p[3]); let s = ''; for (const n of textIn(this)) s += n.data.slice(n === p[0] ? p[1] : 0, n === p[2] ? p[3] : undefined); return s; }
  getClientRects() { const p = pts(this); if (this.collapsed) return listOf(DOMRectList, []); const els = rangeEls(this); return listOf(DOMRectList, els.map(viewRect).filter(r => r[2] || r[3]).map(r => mkRect(...r))); }
  getBoundingClientRect() { const r = [...this.getClientRects()]; if (!r.length) { const c = pts(this)[0], e = c.nodeType === 1 ? c : c.parentElement; if (!e) return mkRect(0, 0, 0, 0); const v = viewRect(e); return mkRect(v[0], v[1], 0, v[3]); } const x = Math.min(...r.map(a => a.left)), y = Math.min(...r.map(a => a.top)); return mkRect(x, y, Math.max(...r.map(a => a.right)) - x, Math.max(...r.map(a => a.bottom)) - y); }
}
['START_TO_START', 'START_TO_END', 'END_TO_END', 'END_TO_START'].forEach((k, i) => { for (const o of [Range, Range.prototype]) Real.defineProperty(o, k, { value: i, enumerable: true }); }); pub('Range', Range);
const after = n => { while (n && !n.nextSibling) n = n.parentNode; return n ? n.nextSibling : null; };
const step = (n, deep = true) => deep && n.firstChild || after(n);
const textIn = r => { const p = pts(r), out = [], end = p[2].nodeType === 3 ? after(p[2]) : p[2].childNodes[p[3]] || after(p[2]); let n = p[0].nodeType === 3 ? p[0] : p[0].childNodes[p[1]] || after(p[0]); for (; n && n !== end; n = step(n)) if (n.nodeType === 3) out.push(n); return out; };
// Rects of ranges come from the elements around the selected text: text runs have no rects of their own.
const rangeEls = r => { const p = pts(r); if (p[0] === p[2] && p[0].nodeType === 1) { const k = [...p[0].childNodes].slice(p[1], p[3]).map(n => n.nodeType === 1 ? n : n.parentElement); return [...new Set(k)]; } return [...new Set(textIn(r).map(n => n.parentElement).filter(Boolean))]; };
const take = (r, cut) => {
  const [sn, so, en, eo] = pts(r), f = (sn.ownerDocument || G.document).createDocumentFragment(); if (sn === en && so === eo) return f;
  if (sn === en && isChar(sn)) { const c = sn.cloneNode(false); c.data = sn.data.slice(so, eo); f.appendChild(c); if (cut) { sn.data = sn.data.slice(0, so) + sn.data.slice(eo); const p = RG.get(r); p[2] = sn; p[1] = p[3] = so; } return f; }
  let ca = sn; while (!ca.contains(en)) ca = ca.parentNode;
  const first = sn === ca ? null : (() => { let c = sn; while (c.parentNode !== ca) c = c.parentNode; return c; })(), last = en === ca ? null : (() => { let c = en; while (c.parentNode !== ca) c = c.parentNode; return c; })();
  const ks = [...ca.childNodes], a = first ? ks.indexOf(first) + 1 : so, b = last ? ks.indexOf(last) : eo, mid = ks.slice(a, b); if (mid.some(x => x.nodeType === 10)) throw err('The Range contains a DocumentType node.', 'HierarchyRequestError');
  const np = first ? [ca, ks.indexOf(first) + 1] : [sn, so];
  const part = (n, s0, o0, e0, o1) => { const c = n.cloneNode(false); if (isChar(n)) { const x = s0 ? o0 : 0, y = e0 ? o1 : n.data.length; c.data = n.data.slice(x, y); if (cut) n.data = n.data.slice(0, x) + n.data.slice(y); return c; } const q = new Range(); q.setStart(n, 0); q.setEnd(n, nlen(n)); if (s0) q.setStart(s0, o0); if (e0) q.setEnd(e0, o1); c.appendChild(take(q, cut)); return c; };
  if (first) f.appendChild(part(first, sn, so, null, 0)); for (const m of mid) f.appendChild(cut ? m : m.cloneNode(true)); if (last) f.appendChild(part(last, null, 0, en, eo));
  if (cut) { const p = RG.get(r); p[0] = p[2] = np[0]; p[1] = p[3] = Math.min(np[1], nlen(np[0])); } return f;
};
// Before a node leaves its parent, live ranges move out of it.
const rangeRemove = (pid, id) => { const node = N(id), parent = N(pid); let i = -1; for (const w of live) { const r = w.deref(); if (!r) continue; const p = RG.get(r); for (const k of [0, 2]) { if (p[k] === node || node.contains(p[k])) { i = i < 0 ? nindex(node) : i; p[k] = parent; p[k + 1] = i; } else if (p[k] === parent) { i = i < 0 ? nindex(node) : i; if (p[k + 1] > i) p[k + 1]--; } } } };
// How live ranges follow text edits and inserted nodes (called by 10-dom.js).
const eachEnd = f => { for (const w of live) { const r = w.deref(), p = r && RG.get(r); if (p) { f(p, 0); f(p, 2); } } };
const rangeEdits = {
  data: (n, o, cut, added) => eachEnd((p, k) => { if (p[k] === n && p[k + 1] > o) p[k + 1] = p[k + 1] <= o + cut ? o : p[k + 1] + added - cut; }),
  insert: (pid, before, count) => { const q = N(pid); let i = -1; eachEnd((p, k) => { if (p[k] !== q) return; if (i < 0) i = nindex(N(before)); if (p[k + 1] > i) p[k + 1] += count; }); },
  split: (n, m, o) => { const q = n.parentNode; let i = -1; eachEnd((p, k) => { if (p[k] === n && p[k + 1] > o) { p[k] = m; p[k + 1] -= o; } else if (p[k] === q) { if (i < 0) i = nindex(n); if (p[k + 1] === i + 1) p[k + 1]++; } }); },
  join: (n, m, len) => { const q = m.parentNode; let i = -1; eachEnd((p, k) => { if (p[k] === m) { p[k] = n; p[k + 1] += len; } else if (p[k] === q) { if (i < 0) i = nindex(m); if (p[k + 1] === i) { p[k] = n; p[k + 1] = len; } } }); },
};
const SEL = new WeakMap();
// The selection of the page lives in the main world. An isolated world keeps a Range of its own in step with it.
const selPoints = s => { const p = s.r && pts(s.r); return p ? [idOf(p[0]), p[1], idOf(p[2]), p[3], s.back] : null; };
const samePoints = (a, b) => a === b || !!a && !!b && a.every((v, i) => v === b[i]);
const pushSel = s => { s.last = selPoints(s); I.far('setSelection', s.last); };
const pullSel = s => {
  if (s.r && !samePoints(selPoints(s), s.last)) pushSel(s); // script moved the range that it had given to the selection
  const p = I.far('selection'); if (samePoints(p, s.last)) return s.r;
  s.last = p; if (!p) return null;
  const r = new Range(); RG.set(r, [N(p[0]), p[1], N(p[2]), p[3]]); s.back = p[4]; return r;
};
const selEvt = () => { if (selEvt.q) return; selEvt.q = true; task(() => { selEvt.q = false; fire(G.document, 'selectionchange'); }); };
class Selection {
  constructor(k) { illegal(k); SEL.set(this, { r: null, back: false }); }
  #r() { const s = SEL.get(this); if (I.far !== undefined) return s.r = pullSel(s); return s.r && rootOf(pts(s.r)[0]) === G.document ? s.r : null; } #set(r, b = false) { const s = SEL.get(this); s.r = r; s.back = b; if (I.far !== undefined) pushSel(s); else selEvt(); }
  get rangeCount() { return this.#r() ? 1 : 0; } get isCollapsed() { const r = this.#r(); return !r || r.collapsed; } get type() { const r = this.#r(); return !r ? 'None' : r.collapsed ? 'Caret' : 'Range'; } get direction() { return this.isCollapsed ? 'none' : SEL.get(this).back ? 'backward' : 'forward'; }
  get anchorNode() { const r = this.#r(); return r && (SEL.get(this).back ? r.endContainer : r.startContainer); } get anchorOffset() { const r = this.#r(); return r ? SEL.get(this).back ? r.endOffset : r.startOffset : 0; } get focusNode() { const r = this.#r(); return r && (SEL.get(this).back ? r.startContainer : r.endContainer); } get focusOffset() { const r = this.#r(); return r ? SEL.get(this).back ? r.startOffset : r.endOffset : 0; }
  get baseNode() { return this.anchorNode; } get baseOffset() { return this.anchorOffset; } get extentNode() { return this.focusNode; } get extentOffset() { return this.focusOffset; }
  getRangeAt(i) { const r = this.#r(); if (!r || i >>> 0 !== 0) throw err(`Failed to execute 'getRangeAt' on 'Selection': ${i} is not a valid index.`, 'IndexSizeError'); return r; } addRange(r) { if (!(r instanceof Range)) throw new TypeError("parameter 1 is not of type 'Range'."); if (!this.#r() && rootOf(r.startContainer) === G.document) this.#set(r); } removeRange(r) { if (SEL.get(this).r !== r) throw err('The given range is not in the selection.', 'NotFoundError'); this.#set(null); } removeAllRanges() { if (SEL.get(this).r) this.#set(null); } empty() { this.removeAllRanges(); }
  collapse(n, o = 0) { if (n === null) return this.removeAllRanges(); const r = new Range(); r.setStart(n, o); r.collapse(true); this.#set(r); } setPosition(n, o) { this.collapse(n, o); } collapseToStart() { const r = this.#r(); if (!r) throw err('There is no selection.', 'InvalidStateError'); this.collapse(r.startContainer, r.startOffset); } collapseToEnd() { const r = this.#r(); if (!r) throw err('There is no selection.', 'InvalidStateError'); this.collapse(r.endContainer, r.endOffset); }
  extend(n, o = 0) { if (!this.#r()) throw err("This Selection object doesn't have any Ranges.", 'InvalidStateError'); this.setBaseAndExtent(this.anchorNode, this.anchorOffset, n, o); } setBaseAndExtent(a, ao, b, bo) { chk(a, ao); chk(b, bo); const r = new Range(), back = cmpPt(a, ao, b, bo) > 0; if (back) { r.setStart(b, bo); r.setEnd(a, ao); } else { r.setStart(a, ao); r.setEnd(b, bo); } this.#set(r, back); }
  selectAllChildren(n) { const r = new Range(); r.selectNodeContents(n); this.#set(r); } deleteFromDocument() { this.#r()?.deleteContents(); selEvt(); } containsNode(n, partial = false) { const r = this.#r(); if (!r) return false; if (partial) return r.intersectsNode(n); const p = n.parentNode; if (!p) return false; const i = nindex(n); return r.comparePoint(p, i) === 0 && r.comparePoint(p, i + 1) === 0; }
  modify() { throw notSupported('Selection.modify'); } getComposedRanges() { const r = this.#r(); return r ? [new StaticRange(r)] : []; } toString() { return this.#r()?.toString() ?? ''; }
}
pub('Selection', Selection);
return { AbstractRange, StaticRange, Range, Selection, RG, SEL, pts, rootOf, selPoints, selEvt };
});
I.selection = () => { if (theSelection === null) return null; const { SEL, rootOf, pts, selPoints } = ranges(), s = SEL.get(theSelection); return s.r && rootOf(pts(s.r)[0]) === G.document ? selPoints(s) : null; };
I.setSelection = p => { if (p === null && theSelection === null) return; const { SEL, RG, Range, selEvt } = ranges(), s = SEL.get(getSelection()); if (p) { const r = new Range(); RG.set(r, [N(p[0]), p[1], N(p[2]), p[3]]); s.r = r; s.back = p[4]; } else s.r = null; selEvt(); };
I.html = { escape, setScroll, keepScroll, elScroll, viewRect, intoView, showPopover: HTMLElement.prototype.showPopover, hidePopover: HTMLElement.prototype.hidePopover };
on('HTMLFormElement', () => { I.html.reset = H.HTMLFormElement.prototype.reset; }); on('HTMLCanvasElement', () => { I.html.toDataURL = H.HTMLCanvasElement.prototype.toDataURL; });
let theSelection = null; const getSelection = () => theSelection ||= new (ranges().Selection)(INTERNAL);
def(G, { getSelection() { return getSelection(); } }); def(Document.prototype, { getSelection() { return this === G.document ? getSelection() : null; }, createRange() { const { Range, RG } = ranges(), r = new Range(); RG.set(r, [this, 0, this, 0]); return r; } }); 
// ---------- default actions ----------
const chainUp = n => { const out = []; for (; n; n = n.parentNode || (n.nodeType === 11 ? n.host : null)) if (n.nodeType === 1) out.push(n); return out; };
const ACT = {
  a: e => has(e, 'href') || has(e, 'xlink:href'), area: e => has(e, 'href'), button: () => true, input: () => true, label: () => true,
  summary: e => { const p = e.parentElement; return isHTML(p, 'details') && [...p.children].find(c => tag(c) === 'summary') === e; },
};
// Checkbox and radio change before the click is dispatched. The returned function puts them back.
const preClick = e => {
  if (!isHTML(e, 'input') || isDisabled(e)) return; const s = st(e), was = e.checked;
  if (e.type === 'checkbox') { const ind = !!s.indet; s.checked = !was; s.indet = false; pushChecked(e); return () => { s.checked = was; s.indet = ind; pushChecked(e); }; }
  if (e.type === 'radio') { const g = radioGroup(e).filter(r => r !== e && r.checked); setChecked(e, true); s.wasOn = was; return () => { s.checked = was; pushChecked(e); for (const r of g) { st(r).checked = true; pushChecked(r); } }; }
};
const runClick = (e, ev) => {
  const t = tag(e);
  if (t === 'label') { const c = e.control; if (!c || st(e).busy) return; for (const x of chainUp(I.eventTarget(ev))) { if (x === e || !e.contains(I.eventTarget(ev))) break; if (x === c || ACT[tag(x)]?.(x) || /^(select|textarea)$/.test(tag(x))) return; } st(e).busy = true; try { if (focusable(c)) I.focusElement(c); c.click(); } finally { st(e).busy = false; } return; }
  if (isDisabled(e)) return;
  if (t === 'summary') { toggleDetails(e.parentElement, !has(e.parentElement, 'open')); return; }
  if (t === 'a' || t === 'area') { followLink(e, ev); return; }
  const ty = e.type;
  if (ty === 'checkbox' || ty === 'radio') { if (!e.isConnected || ty === 'radio' && st(e).wasOn) return; fire(e, 'input', { bubbles: true, composed: true }); fire(e, 'change', { bubbles: true }); return; }
  const pt = e.popoverTargetElement; if (pt && /^(button|submit|reset)$/.test(ty)) { const a = e.popoverTargetAction; if (a === 'hide') pt.hidePopover(); else if (a === 'show') pt.showPopover(); else pt.togglePopover(); return; }
  const cf = t === 'button' && ga(e, 'commandfor'), ct = cf && N(op.byId(idOf(e.getRootNode()), cf)); if (ct) { const c = lc(ga(e, 'command') || ''); if (isHTML(ct, 'dialog')) { if (c === 'show-modal' && !ct.open) ct.showModal(); else if (c === 'close') ct.close(e.value || undefined); else if (c === 'request-close') ct.requestClose(e.value || undefined); } else if (/-popover$/.test(c) && ct.popover !== null) ct[c.split('-')[0] + 'Popover'](); return; }
  const f = formOwner(e); if (!f) return;
  if (isSubmitter(e)) { if (ty === 'image') { const r = viewRect(e); st(e).clickX = Math.max(0, Math.round((ev.clientX || 0) - r[0])); st(e).clickY = Math.max(0, Math.round((ev.clientY || 0) - r[1])); } trySubmit(f, e); } else if (ty === 'reset') f.reset();
};
const followLink = (e, ev) => {
  const raw = ga(e, 'href') ?? ga(e, 'xlink:href'); let u = op.urlParse(raw, G.document.baseURI); if (!u) return; u = u[0]; const t = targetOf(e), to = ev.ctrlKey || ev.metaKey || ev.button === 1 ? I.NEW : t ? I.openIn(t, null) : I.SELF;
  if (/^javascript:/i.test(u) && to < 0) { runJS(u); return; } if (has(e, 'download') && I.download?.(u, ga(e, 'download'))) return; if (/^(mailto|tel|sms|blob):/i.test(u)) return;
  const ping = ga(e, 'ping'); if (ping && G.navigator?.sendBeacon) for (const x of ping.split(/\s+/).filter(Boolean)) G.navigator.sendBeacon(absURL(x), 'PING');
  if (to === I.NEW) { op.popup(u); return; } if (to >= 0) { I.openIn(t, u); return; }
  if (I.navigate) I.navigate(u); else op.navigate(u, 'GET', null, '', false);
};
const pre = new WeakMap(); // event -> {e, undo}
const findActive = ev => { for (const e of chainUp(I.eventTarget(ev))) { const t = tag(e); if (Object.hasOwn(ACT, t) && ACT[t](e)) return e; if (!ev.bubbles) return null; } return null; };
// 10-dom.js calls these around the dispatch of every click.
I.preActivate = ev => { const e = findActive(ev); if (e) pre.set(ev, { e, undo: preClick(e) }); };
I.runDefault = ev => { const p = pre.get(ev); if (!p) return; pre.delete(ev); if (ev.defaultPrevented) p.undo?.(); else runClick(p.e, ev); };

// ---------- window.someId ----------
if (G.Window) {
  const find = k => {
    if (typeof k !== 'string' || k === '' || !I.document) return null;
    const id = op.byId(0, k); if (id >= 0) return N(id);
    return /^[-\w$]+$/.test(k) ? N(op.query(0, `form[name="${k}"],img[name="${k}"],embed[name="${k}"],object[name="${k}"]`)) : null;
  };
  Object.setPrototypeOf(G.Window.prototype, new Proxy(Object.create(EventTarget.prototype), {
    has(t, k) { return k in t || find(k) !== null; },
    get(t, k, r) { return k in t ? Reflect.get(t, k, r) : find(k) ?? undefined; },
    getOwnPropertyDescriptor(t, k) { const e = k in t ? null : find(k); return e ? { value: e, writable: true, enumerable: false, configurable: true } : undefined; },
    set(t, k, v, r) { return Reflect.defineProperty(r, k, { value: v, writable: true, enumerable: true, configurable: true }); },
  }));
}
