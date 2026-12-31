// Time zone and locale of a page that differ from those of the process. Body of function(rl, globalThis).
// V8 has one default of each per process. Pages with others get Date and Intl functions that know the page's own; they
// must be installed before page code can save a reference to the constructors.
'use strict';
const { op, hooks, i: I } = rl, G = globalThis;
const { Object, Reflect, Map, WeakMap, Math, Set, String, TypeError, Symbol } = G;
let zone = null, locale = null; // null = V8's own default is right
hooks.place = p => {

  zone = p.zone || null; locale = p.locale || null; I.placeChanged?.(); if (p.languages) I.setLanguages(p.languages);
};
const initBefore = hooks.init;
hooks.init = env => { const r = initBefore?.(env); install(); if (env.zone || env.locale) hooks.place(env); return r; };

function install() {
  const { apply, construct, defineProperty, ownKeys, getOwnPropertyDescriptor: describe } = Reflect, { create } = Object;
  const D = G.Date, DP = D.prototype, Intl = G.Intl, uncurry = f => (self, ...a) => apply(f, self, a);
  const DAY = 864e5, MAX = 8.64e15, ERA = 146097 * DAY; // 400 years: the calendar repeats
  const time = uncurry(DP.getTime), setTime = uncurry(DP.setTime), slice = uncurry(String.prototype.slice), regTest = uncurry(RegExp.prototype.test), regExec = uncurry(RegExp.prototype.exec), lower = uncurry(String.prototype.toLowerCase);
  const mapGet = uncurry(Map.prototype.get), mapSet = uncurry(Map.prototype.set), weakGet = uncurry(WeakMap.prototype.get), weakSet = uncurry(WeakMap.prototype.set), parse = D.parse, now = D.now, utc = D.UTC;
  /** A method in place of o[k] with the same name, length and flags. */
  const method = (o, k, make) => {
    const d = o && describe(o, k); if (!d || typeof d.value !== 'function') return;
    const old = d.value, f = make(old, uncurry(old)); for (const p of ['name', 'length']) defineProperty(f, p, describe(old, p));
    d.value = f; defineProperty(o, k, d); return old;
  };
  /** A constructor in place of o[k]; it shares prototype and static members with the old one. */
  const constructor = (o, k, make) => {
    const d = describe(o, k); if (!d || typeof d.value !== 'function') return; const C = d.value, F = make(C);
    for (const p of ownKeys(C)) defineProperty(F, p, describe(C, p));
    const c = describe(C.prototype, 'constructor'); c.value = F; defineProperty(C.prototype, 'constructor', c);
    I.markNative(F); d.value = F; defineProperty(o, k, d);
  };

  // ---- Date: calculate with the UTC functions of one scratch date that is moved by the offset ----
  const S = new D(0); let far = 0; // local times just outside of the range of Date are looked at 400 years away
  const local = t => { let l = t + op.zoneOffset(t, false); far = l > MAX ? 400 : l < -MAX ? -400 : 0; if (far) l -= far / 400 * ERA; setTime(S, l); };
  const toUTC = l => l !== l ? l : l - op.zoneOffset(l, true);
  const u = {}; for (const k of ['FullYear', 'Month', 'Date', 'Day', 'Hours', 'Minutes', 'Seconds', 'Milliseconds']) { u['get' + k] = uncurry(DP['getUTC' + k]); if (k !== 'Day') u['set' + k] = DP['setUTC' + k]; }
  const year = () => u.getFullYear(S) + far;
  for (const k of ['Month', 'Date', 'Day', 'Hours', 'Minutes', 'Seconds', 'Milliseconds', 'FullYear']) {
    const get = k === 'FullYear' ? year : () => u['get' + k](S);
    method(DP, 'get' + k, (_, old) => ({ f() { if (!zone) return old(this); const t = time(this); if (t !== t) return t; local(t); return get(); } }).f);
  }
  method(DP, 'getYear', (_, old) => ({ f() { if (!zone) return old(this); const t = time(this); if (t !== t) return t; local(t); return year() - 1900; } }).f);
  const minutes = t => Math.trunc(op.zoneOffset(t, false) / 6e4);
  method(DP, 'getTimezoneOffset', (_, old) => ({ f() { if (!zone) return old(this); const t = time(this); return t !== t ? t : 0 - op.zoneOffset(t, false) / 6e4; } }).f);
  const change = (self, t, set, a) => { // `a` holds numbers only: no code of the page runs from here on
    if (t !== t) { if (set !== u.setFullYear) return t; far = 0; setTime(S, 0); } else local(t);
    if (set === u.setFullYear) a[0] -= far;
    apply(set, S, a); return setTime(self, toUTC(time(S) + far / 400 * ERA));
  };
  for (const [k, max] of [['Milliseconds', 1], ['Seconds', 2], ['Minutes', 3], ['Hours', 4], ['Date', 1], ['Month', 2], ['FullYear', 3]])
    method(DP, 'set' + k, old => ({ f(...a) { if (!zone) return apply(old, this, a); const t = time(this), n = [+a[0]]; for (let i = 1; i < a.length && i < max; i++) n[i] = +a[i]; return change(this, t, u['set' + k], n); } }).f);
  method(DP, 'setYear', old => ({ f(y) { if (!zone) return apply(old, this, [y]); const t = time(this); y = +y; if (y !== y) return setTime(this, NaN); y = Math.trunc(y); return change(this, t, u.setFullYear, [y >= 0 && y <= 99 ? y + 1900 : y]); } }).f);

  const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'], MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
  const pad = (n, w = 2) => { let s = '' + n; while (s.length < w) s = '0' + s; return s; };
  const day = () => { const y = year(); return `${DAYS[u.getDay(S)]} ${MONTHS[u.getMonth(S)]} ${pad(u.getDate(S))} ${y < 0 ? '-' : ''}${pad(Math.abs(y), 4)}`; };
  const clock = t => { const m = minutes(t), a = Math.abs(m); return `${pad(u.getHours(S))}:${pad(u.getMinutes(S))}:${pad(u.getSeconds(S))} GMT${m < 0 ? '-' : '+'}${pad(Math.trunc(a / 60))}${pad(a % 60)} (${op.zoneName(t, locale)})`; };
  const isDate = v => { try { time(v); return true; } catch { return false; } };
  const text = (t, f) => { if (t !== t) return 'Invalid Date'; local(t); return f(t); }, full = t => day() + ' ' + clock(t);
  for (const [k, f] of [['toString', full], ['toDateString', day], ['toTimeString', clock]]) method(DP, k, (_, old) => ({ f() { return zone && isDate(this) ? text(time(this), f) : old(this); } }).f);
  I.dateString = d => zone ? text(time(d), full) : null;

  // ---- text without a zone is local time ----
  const ISO_DAY = /^(\d{4}|[+-]\d{6})(-\d\d(-\d\d)?)?$/, ISO = /^(\d{4}|[+-]\d{6})(-\d\d(-\d\d)?)?T\d\d:\d\d(:\d\d([.,]\d+)?)?$/, ISO_ZONE = /^(\d{4}|[+-]\d{6})(-\d\d(-\d\d)?)?T\d\d:\d\d(:\d\d([.,]\d+)?)?(Z|[+-]\d\d:?\d\d)$/;
  const WORD = /\d[^]*?(?<![a-z])(z|ut|utc|gmt|[ecmp][sd]t)(?![a-z])/, CLOCK = /\d:\d+(:\d+)?([.:]\d+)?\s*([ap]m)?/, SIGN = /^\s*[+-]|[^\da-z\s]\s*-|\s-|[a-z]-?\+|\+/;
  /** Brackets hold remarks, for V8 too. */
  const plain = s => { let o = '', n = 0; for (let i = 0; i < s.length; i++) { const c = s[i]; if (c === '(') n++; else if (c === ')' && n) { if (!--n) o += ' '; } else if (!n) o += c; } return o; };
  const parseLocal = s => {
    const t = parse(s); if (t !== t || regTest(ISO_DAY, s) || regTest(ISO_ZONE, s)) return t;
    let l; if (regTest(ISO, s)) l = parse(s + 'Z');
    else { const p = lower(plain(s)); if (regTest(WORD, p)) return t; const m = regExec(CLOCK, p); if (m && regTest(SIGN, slice(p, m.index + m[0].length))) return t; l = parse(plain(s) + ' UTC'); if (l !== l) l = parse(plain(s) + 'Z'); }
    return l !== l ? t : time(new D(toUTC(l)));
  };
  method(D, 'parse', old => ({ f(s) { if (!zone) return old(s); return parseLocal(`${s}`); } }).f);
  const primitive = v => { // ToPrimitive without a hint
    if (v === null || (typeof v !== 'object' && typeof v !== 'function')) return v;
    const f = v[Symbol.toPrimitive]; if (f !== undefined && f !== null) { const r = apply(f, v, ['default']); if (r === null || (typeof r !== 'object' && typeof r !== 'function')) return r; throw new TypeError('Cannot convert object to primitive value'); }
    for (const k of ['valueOf', 'toString']) { const f = v[k]; if (typeof f === 'function') { const r = apply(f, v, []); if (r === null || (typeof r !== 'object' && typeof r !== 'function')) return r; } }
    throw new TypeError('Cannot convert object to primitive value');
  };
  // Saved Date references follow zone changes. With no override V8 handles calls and construction directly.
  const dateHandler = create(null);
  const makeDate = (target, a, newTarget) => {
    if (a.length === 1) { let v = a[0]; if (!isDate(v)) { v = primitive(v); a = [typeof v === 'string' ? parseLocal(v) : v]; } }
    else if (a.length) { const n = []; for (let i = 0; i < a.length && i < 7; i++) n[i] = +a[i]; a = [toUTC(apply(utc, D, n))]; }
    return construct(target, a, newTarget);
  };
  constructor(G, 'Date', D => new Proxy(D, dateHandler));

  // ---- Intl and toLocale...: fill in what the caller leaves open ----
  let usedOwn = false; // did the last call of `locales` choose the page's locale?
  const canonical = Intl.getCanonicalLocales, Numbers = Intl.NumberFormat, Collator = Intl.Collator, known = new Map(), ownOf = new WeakMap(), getOwn = k => weakGet(ownOf, k), setOwn = (k, v) => weakSet(ownOf, k, v);
  /** The caller's locales, with the page's own as the last choice when `C` has none of them. */
  const locales = (C, l) => {
    usedOwn = false; if (!locale) return l; if (l === undefined) { usedOwn = true; return locale; }
    if (typeof l === 'string') { let k = mapGet(known, l); if (k === undefined) { k = C.supportedLocalesOf(l).length > 0; if (known.size > 500) known.clear(); mapSet(known, l, k); } if (k) return l; }
    const list = canonical(l); if (!C.supportedLocalesOf(list).length) { usedOwn = true; list[list.length] = locale; } return list;
  };
  const options = o => { if (!zone || o === null) return o; if (o === undefined) return { __proto__: null, timeZone: zone }; o = Object(o); if (o.timeZone !== undefined) return o; return create(o, { timeZone: { value: zone, enumerable: true, configurable: true, writable: true } }); };
  const Format = Intl.DateTimeFormat;
  for (const k of ['DateTimeFormat', 'NumberFormat', 'Collator', 'v8BreakIterator', 'PluralRules', 'RelativeTimeFormat', 'ListFormat', 'DisplayNames', 'Segmenter', 'DurationFormat'])
    constructor(Intl, k, C => { const dates = C === Format; return function (...a) { if (locale || a.length) a[0] = locales(C, a[0]); else usedOwn = false; if (dates && zone) a[1] = options(a[1]); const own = usedOwn && C === Collator && locale, r = new.target ? construct(C, a, new.target) : apply(C, this, a); if (own) setOwn(r, own); return r; }; });
  // a collator with V8's default names it in full (de-DE), one with the same tag as a wish names what it found (de)
  method(Collator.prototype, 'resolvedOptions', (_, old) => ({ f() { const r = old(this), l = getOwn(this); if (l) r.locale = l; return r; } }).f);
  let formats = new Map(); const P = { year: 'numeric', month: 'numeric', day: 'numeric' }, T = { hour: 'numeric', minute: 'numeric', second: 'numeric' }, format = uncurry(describe(Format.prototype, 'format').get);
  I.placeChanged = () => {
    formats = new Map();
    if (zone) { dateHandler.apply = () => text(now(), full); dateHandler.construct = makeDate; }
    else { delete dateHandler.apply; delete dateHandler.construct; }
  };
  for (const [k, parts] of [['toLocaleString', { ...P, ...T }], ['toLocaleDateString', P], ['toLocaleTimeString', T]]) method(DP, k, old => ({ f(l, o) {
    const t = time(this); if (t !== t) return apply(old, this, arguments);
    if (o !== undefined || l !== undefined && typeof l !== 'string') return apply(old, this, [locales(Format, l), options(o)]);
    // without options: one formatter for all calls, making one is slow
    const key = k + (l ?? ''); let f = mapGet(formats, key); if (!f) { if (formats.size > 50) formats = new Map(); mapSet(formats, key, f = format(new Format(locales(Format, l), options(parts)))); } return f(t);
  } }).f);
  for (const o of [G.Number, G.BigInt]) method(o.prototype, 'toLocaleString', old => ({ f(l, o) { return apply(old, this, [locales(Numbers, l), o]); } }).f);
  const SP = String.prototype; method(SP, 'localeCompare', old => ({ f(s, l, o) { return apply(old, this, [s, locales(Collator, l), o]); } }).f);
  for (const k of ['toLocaleUpperCase', 'toLocaleLowerCase']) method(SP, k, old => ({ f(l) { if (locale) { if (l !== undefined && typeof l !== 'string') l = canonical(l); if (l === undefined || l.length === 0 && typeof l !== 'string') l = locale; } return apply(old, this, [l]); } }).f);

  const Te = G.Temporal; if (Te) {
    const resolved = uncurry(Format.prototype.resolvedOptions), zoneId = () => resolved(new Format('en', { timeZone: zone })).timeZone; // the name V8 uses
    for (const k of ['PlainDate', 'PlainTime', 'PlainDateTime', 'PlainYearMonth', 'PlainMonthDay', 'ZonedDateTime', 'Duration', 'Instant']) method(Te[k]?.prototype, 'toLocaleString', old => ({ f(l, o) { return apply(old, this, [locales(Format, l), k === 'Instant' ? options(o) : o]); } }).f);
    method(Te.Now, 'timeZoneId', (_, old) => ({ f() { return zone ? zoneId() : old(this); } }).f);
    for (const k of ['plainDateTimeISO', 'zonedDateTimeISO', 'plainDateISO', 'plainTimeISO']) method(Te.Now, k, old => ({ f(z) { return apply(old, this, [z === undefined && zone ? zoneId() : z]); } }).f);
  }
}
