// Runs once in every script isolate. Returns [settle, run] to Rust.
(function (send, log, done, argsJson) {
  const pending = new Map();
  let nextCall = 0, nextPage = 0;
  const call = (page, op, args) => new Promise((resolve, reject) => {
    const id = ++nextCall;
    pending.set(id, [resolve, reject, op, new Error().stack]);
    send(id, page, op, JSON.stringify(args ?? {}));
  });
  const target = (t) => {
    if (typeof t === "string") return { selector: t };
    if (typeof t === "number") return { node: t };
    if (t && typeof t === "object" && ("selector" in t || "node" in t || ("x" in t && "y" in t))) return t;
    throw new TypeError("expected a CSS selector, a node id or {x, y}");
  };
  const opt = (selector) => {
    if (selector === undefined || selector === null) return {};
    if (typeof selector === "string") return { selector };
    if (typeof selector === "object") return selector;
    throw new TypeError(`expected a CSS selector, got ${show(selector)}`);
  };
  // What is missing is an error: "undefined" would be typed or opened as a word
  const given = (v, what) => { if (v === undefined || v === null) throw new TypeError(`${what} is missing`); return String(v); };
  const number = (v, what) => { const n = Number(v); if (!Number.isFinite(n)) throw new TypeError(`${what} must be a number, not ${show(v)}`); return n; };
  const source = (fn, args) => {
    if (typeof fn !== "function") return given(fn, "the function or expression");
    return `(${fn})(${args.map((a) => (a === undefined ? "undefined" : JSON.stringify(a))).join(",")})`;
  };
  class Page {
    #id = ++nextPage;
    async goto(url, o = {}) { return call(this.#id, "goto", { ...o, url: given(url, "the address") }); }
    reload(o = {}) { return call(this.#id, "reload", o); }
    back(o = {}) { return call(this.#id, "back", o); }
    forward(o = {}) { return call(this.#id, "forward", o); }
    async click(t, o = {}) { return call(this.#id, "click", { ...o, ...target(t) }); }
    async drag(from, to) { return call(this.#id, "drag", { from: target(from), to: target(to) }); }
    async hover(t) { return call(this.#id, "hover", target(t)); }
    async fill(t, value) { return call(this.#id, "fill", { ...target(t), value: given(value, "the value") }); }
    async type(...a) {
      if (a.length < 2) return call(this.#id, "type", { text: given(a[0], "the text") });
      return call(this.#id, "type", { ...target(a[0]), text: given(a[1], "the text") });
    }
    async press(...a) {
      if (a.length < 2) return call(this.#id, "press", { key: given(a[0], "the key") });
      return call(this.#id, "press", { ...target(a[0]), key: given(a[1], "the key") });
    }
    async select(t, ...values) { return call(this.#id, "select", { ...target(t), values: values.flat().map((v) => given(v, "the option")) }); }
    async check(t, checked = true) { return call(this.#id, "check", { ...target(t), checked: !!checked }); }
    selectOption(t, ...values) { return this.select(t, ...values); }
    setChecked(t, checked = true) { return this.check(t, checked); }
    uncheck(t) { return this.check(t, false); }
    async scroll(dx = 0, dy = 0, t) {
      if (dx && typeof dx === "object") { t ??= dy || undefined; dy = dx.y ?? dx.dy ?? 0; dx = dx.x ?? dx.dx ?? 0; }
      return call(this.#id, "scroll", { ...(t === undefined ? {} : target(t)), dx: number(dx, "the distance"), dy: number(dy, "the distance") });
    }
    async waitForSelector(selector, o = {}) { return call(this.#id, "waitForSelector", { ...o, selector: given(selector, "the selector") }); }
    async waitForFunction(fn, o = {}, ...args) { return call(this.#id, "waitForFunction", { ...o, expression: source(fn, args) }); }
    async waitForTimeout(ms) { return sleep(ms); }
    waitForLoadState(state = "load", o = {}) { return call(this.#id, "waitForLoadState", { ...o, state: String(state) }); }
    cookies() { return call(this.#id, "cookies"); }
    async setCookie(...list) { for (const c of list.flat()) await call(this.#id, "setCookie", c); }
    clearCookies() { return call(this.#id, "clearCookies"); }
    cookieBanner(action = "accept") { return call(this.#id, "cookieBanner", { action: String(action) }); }
    classify(questions, o = {}) { return call(this.#id, "classify", { ...o, questions }); }
    async download(url, path) { return call(this.#id, "download", { url: given(url, "the address"), path: given(path, "the path") }); }
    structuredData() { return call(this.#id, "structured"); }
    async evaluate(fn, ...args) { return call(this.#id, "evaluate", { expression: source(fn, args) }); }
    extract(schema) { return call(this.#id, "extract", { schema }); }
    // A child frame that could not be read is named on stderr; frameWarnings() gives the list.
    async #read(op, s) { const r = await call(this.#id, op, { ...opt(s), warnings: true }); for (const w of r.warnings.slice(0, 20)) warn(`frame ${w.url}: ${w.reason}`); if (r.warnings.length > 20) warn(`and ${r.warnings.length - 20} more frames`); return r.text; }
    markdown(s) { return this.#read("markdown", s); }
    text(s) { return this.#read("text", s); }
    async frameWarnings(s) { return call(this.#id, "frameWarnings", opt(s)); }
    async html(s) { return call(this.#id, "html", opt(s)); }
    async tree(s) { return call(this.#id, "tree", opt(s)); }
    async links(s) { return call(this.#id, "links", opt(s)); }
    screenshot(o) { return call(this.#id, "screenshot", typeof o === "string" ? { path: o } : o); }
    url() { return call(this.#id, "url"); }
    pageTools() { return call(this.#id, "pageTools"); }
    callPageTool(name, args = {}, o = {}) { return call(this.#id, "callPageTool", { ...o, name: String(name), arguments: args }); }
    title() { return call(this.#id, "title"); }
    close() { return call(this.#id, "close"); }
  }
  const show = (v) => {
    if (typeof v === "number") return String(v); // JSON makes null of NaN
    if (typeof v === "string") return v;
    if (v instanceof Error) return v.stack || String(v);
    if (typeof v === "function" || typeof v === "symbol" || typeof v === "bigint" || v === undefined) return String(v);
    try { return JSON.stringify(v) ?? String(v); } catch { return String(v); }
  };
  const print = (...a) => log(a.map(show).join(" "), false);
  const warn = (...a) => log(a.map(show).join(" "), true);
  const define = (name, value) => Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
  define("Page", Page);
  define("console", { log: print, info: print, debug: print, warn, error: warn });
  define("sleep", async (ms) => call(0, "sleep", { ms: number(ms, "the time in milliseconds") }));
  define("args", JSON.parse(argsJson));
  const settle = (id, ok, payload) => {
    const p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    if (ok) return p[0](JSON.parse(payload));
    // Name the action and the script line that started it
    const e = new Error(`${p[2]}: ${payload}`);
    const at = p[3].split("\n").filter((l) => l.includes("script.js:"));
    e.stack = [`Error: ${e.message}`, ...at].join("\n");
    p[1](e);
  };
  const run = (main) => {
    main().then(
      (v) => done(true, JSON.stringify(v) ?? "null"),
    ).catch((e) => done(false, e instanceof Error ? e.stack || String(e) : show(e)));
  };
  return [settle, run];
})
