// WebMCP: document.modelContext, tools a page offers to agents. Body of function(rl, globalThis).
// Rust keeps the list of tools (tools.rs); here are the functions behind them. Everything is set up on the first use.
'use strict';
const { op, hooks, i: I } = rl, G = globalThis;
const { Object, Array, Promise, Map, WeakMap, String, TypeError, DOMException, AbortController, AbortSignal, EventTarget, Event } = G;
const { stringify, parse } = G.JSON, queue = G.queueMicrotask;
let my = null;
const start = () => {
  const execute = new Map(), running = new Map(), asked = new Map(), ids = new WeakMap(); let inside = false;
  const bad = (what, m) => new TypeError(`Failed to execute '${what}' on 'ModelContext': ${m}`);
  // Rust answers with a value, or with "ErrorName: text"
  const ask = (...a) => { const r = op.tool(...a); if (typeof r !== 'string' || r[0] === '[') return r; const n = r.indexOf(': '); throw n > 0 ? new DOMException(r.slice(n + 2), r.slice(0, n)) : new DOMException(r, 'OperationError'); };
  const dict = (what, v, name) => { if (v === undefined || v === null) return {}; if (typeof v !== 'object' && typeof v !== 'function') throw bad(what, `The provided value is not of type '${name}'.`); return v; };
  const signalOf = (what, o) => { const s = o.signal; if (s !== undefined && !(s instanceof AbortSignal)) throw bad(what, "member signal is not of type 'AbortSignal'."); return s; };
  const origins = l => l === undefined ? [] : Array.from(l, String);
  const schema = (v, name) => {
    if (v === undefined) return '';
    if (v === null || typeof v !== 'object' && typeof v !== 'function') throw bad('registerTool', `member ${name} is not of type 'object'.`);
    const t = stringify(v); if (t === undefined || t[0] !== '{' && t[0] !== '[') throw bad('registerTool', `member ${name} is not a JSON object.`); return t;
  };
  class ModelContext extends EventTarget {
    #on = null; #run = null;
    constructor() { if (!inside) throw new TypeError('Illegal constructor'); super(); }
    get ontoolchange() { return this.#on; }
    set ontoolchange(f) {
      this.#on = typeof f === 'function' || typeof f === 'object' ? f : null;
      if (this.#on && !this.#run) this.addEventListener('toolchange', this.#run = e => { if (typeof this.#on === 'function') this.#on.call(this, e); });
      if (!this.#on && this.#run) { this.removeEventListener('toolchange', this.#run); this.#run = null; }
    }
    async registerTool(tool, options) {
      const what = 'registerTool'; if (!arguments.length) throw bad(what, '1 argument required, but only 0 present.');
      tool = dict(what, tool, 'ModelContextTool'); options = dict(what, options, 'ModelContextRegisterToolOptions');
      const { annotations: a, description, execute: run, inputSchema, name, outputSchema, title } = tool;
      for (const [k, v] of [['name', name], ['description', description], ['execute', run]]) if (v === undefined) throw bad(what, `required member ${k} is undefined.`);
      if (typeof run !== 'function') throw bad(what, 'member execute is not a function.');
      const h = a === undefined || a === null ? null : dict(what, a, 'ToolAnnotations'), exposed = origins(options.exposedTo), signal = signalOf(what, options);
      const def = { name: String(name), title: title === undefined ? null : String(title).toWellFormed(), description: String(description), annotations: h && { readOnlyHint: !!h.readOnlyHint, untrustedContentHint: !!h.untrustedContentHint, consequentialHint: !!h.consequentialHint, debugging: !!h.debugging } };
      const input = schema(inputSchema, 'inputSchema'), output = schema(outputSchema, 'outputSchema');
      if (signal?.aborted) throw signal.reason;
      const id = ask('add', stringify(def), input, output, exposed);
      execute.set(id, run);
      return new Promise((ok, no) => { if (signal) I.onAbort(signal, () => { if (execute.delete(id)) op.tool('remove', id); no(signal.reason); }); queue(() => ok()); });
    }
    async getTools(options) {
      const from = origins(dict('getTools', options, 'ModelContextGetToolOptions').fromOrigins);
      return parse(ask('list', from)).map(t => {
        const o = { name: t.name, description: t.description, window: t.frame === (I.env.frame || 0) ? G : I.callerWindow(t.frame), origin: t.origin };
        for (const k of ['title', 'inputSchema', 'outputSchema', 'annotations']) if (t[k] !== undefined) o[k] = t[k];
        ids.set(o, +t.id); return o;
      });
    }
    async executeTool(tool, input, options) {
      const what = 'executeTool'; if (!arguments.length) throw bad(what, '1 argument required, but only 0 present.');
      tool = dict(what, tool, 'RegisteredTool'); const signal = signalOf(what, dict(what, options, 'ModelContextExecuteToolOptions'));
      if (input === undefined) input = {}; else if (input === null || typeof input !== 'object' && typeof input !== 'function') throw bad(what, "parameter 2 is not of type 'object'.");
      const text = stringify(input); if (text === undefined || text[0] !== '{' && text[0] !== '[') throw bad(what, 'The input is not a JSON object.');
      if (signal?.aborted) throw signal.reason;
      let id = ids.get(tool);
      // a copy of what getTools gave
      if (id === undefined) id = +(parse(ask('list', tool.origin === undefined ? [] : [String(tool.origin)])).find(t => t.name === tool.name && t.origin === tool.origin)?.id ?? 0);
      return new Promise((ok, no) => {
        const call = ask('call', id, text); asked.set(call, [ok, no]);
        if (signal) I.onAbort(signal, () => { if (asked.delete(call)) { op.tool('cancel', call); no(signal.reason); } });
      });
    }
  }
  Object.defineProperty(ModelContext.prototype, Symbol.toStringTag, { value: 'ModelContext', configurable: true });
  for (const k of ['registerTool', 'getTools', 'executeTool', 'ontoolchange']) Object.defineProperty(ModelContext.prototype, k, { enumerable: true });
  inside = true; const context = new ModelContext(); inside = false;
  op.tool('listen');
  return my = {
    context,
    run(id, call, input) {
      const done = (error, text) => { if (running.delete(call)) op.tool('done', call, error, text); }, c = new AbortController(), f = execute.get(id);
      running.set(call, c);
      if (!f) return done('NotFoundError', 'The tool is no longer registered.');
      const fail = e => { let t; try { t = String(e); } catch { t = 'The tool failed.'; } done('OperationError', t); };
      new Promise(ok => ok(f(parse(input), { signal: c.signal }))).then(v => done(null, stringify(v) ?? 'null')).catch(fail);
    },
    abort(call) { const c = running.get(call); if (running.delete(call)) c.abort(); },
    back(call, error, text) { const p = asked.get(call); if (!asked.delete(call)) return; if (error) p[1](new DOMException(text, error)); else p[0](text); },
    change() { I.dispatchTrusted(context, new Event('toolchange')); },
  };
};
const holders = [G.Document.prototype, G.Navigator.prototype];
const { get } = Object.getOwnPropertyDescriptor({ get modelContext() { return (my ?? start()).context; } }, 'modelContext');
for (const o of holders) Object.defineProperty(o, 'modelContext', { get, enumerable: true, configurable: true });
hooks.toolRun = (id, call, input) => { my?.run(id, call, input); return true; };
hooks.toolAbort = call => { my?.abort(call); };
hooks.toolBack = (call, error, text) => { my?.back(call, error, text); };
hooks.toolChange = () => { my?.change(); };
const initBefore = hooks.init;
hooks.init = env => {
  const r = initBefore?.(env);
  // Only secure pages have it. Frames without an address of their own take the origin of their parent.
  if (env.worker || env.world || !G.isSecureContext && !/^(https:|http:\/\/(localhost|127\.\d+\.\d+\.\d+|\[::1\]|[^/]*\.localhost)(:|$))/.test(env.frameOrigin || '')) for (const o of holders) delete o.modelContext;
  return r;
};
