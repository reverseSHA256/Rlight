function(spec, ...refs) {
  const B = spec.binding;
  // Nodes of frames come from another window, so instanceof does not know them
  const kind = typeof Node === "function" && Object.getOwnPropertyDescriptor(Node.prototype, "nodeType")?.get;
  const isNode = v => { if (!kind) return false; if (v instanceof Node) return true; try { return kind.call(v) > 0; } catch { return false; } };
  const num = n => n !== n ? "NaN" : Object.is(n, -0) ? "-0" : n === Infinity ? "Infinity" : n === -Infinity ? "-Infinity" : n;
  const ser = (value, depth, collect) => {
    const seen = new Map(), nodes = [];
    let ids = 0;
    const walk = (v, d) => {
      if (v === undefined) return { type: "undefined" };
      if (v === null) return { type: "null" };
      switch (typeof v) {
        case "string": case "boolean": return { type: typeof v, value: v };
        case "number": return { type: "number", value: num(v) };
        case "bigint": return { type: "bigint", value: String(v) };
        case "symbol": return { type: "symbol" };
      }
      const old = seen.get(v);
      if (old) { old.internalId ??= "i" + ++ids; return { type: old.type, internalId: old.internalId }; }
      const r = { type: "object" };
      seen.set(v, r);
      const tag = Object.prototype.toString.call(v).slice(8, -1), deep = d === null || d > 0, nd = d === null ? null : d - 1;
      const list = it => { const a = []; for (const x of it) a.push(walk(x, nd)); return a; };
      if (typeof v === "function") r.type = "function";
      else if (v === globalThis || tag === "Window") { r.type = "window"; r.value = { context: spec.context }; }
      else if (isNode(v)) { r.type = "node"; r.node = nodes.length; nodes.push(v); }
      else if (Array.isArray(v)) { r.type = "array"; if (deep) r.value = list(v); }
      else if (tag === "NodeList" || tag === "HTMLCollection") { r.type = tag.toLowerCase(); if (deep) r.value = list(Array.from(v)); }
      else if (v instanceof Date) { r.type = "date"; r.value = isNaN(v) ? "Invalid Date" : v.toISOString(); }
      else if (v instanceof RegExp) { r.type = "regexp"; r.value = { pattern: v.source, flags: v.flags }; }
      else if (v instanceof Map) { r.type = "map"; if (deep) r.value = [...v].map(([k, x]) => [typeof k === "string" ? k : walk(k, nd), walk(x, nd)]); }
      else if (v instanceof Set) { r.type = "set"; if (deep) r.value = list(v); }
      else if (v instanceof WeakMap) r.type = "weakmap";
      else if (v instanceof WeakSet) r.type = "weakset";
      else if (v instanceof Error) r.type = "error";
      else if (v instanceof Promise) r.type = "promise";
      else if (ArrayBuffer.isView(v)) r.type = "typedarray";
      else if (v instanceof ArrayBuffer) r.type = "arraybuffer";
      else if (tag === "Generator") r.type = "generator";
      else if (deep) r.value = Object.keys(v).map(k => { let x; try { x = v[k]; } catch (e) { x = undefined; } return [k, walk(x, nd)]; });
      return r;
    };
    const out = walk(value, depth);
    return collect ? nodes : { value: out, nodes: nodes.length };
  };
  const channel = c => {
    const send = globalThis[B];
    if (typeof send !== "function") throw new Error("channels are not supported in this sandbox");
    const key = Symbol.for(B);
    return message => {
      const r = ser(message, c.depth, false);
      let id = 0;
      if (r.nodes || (c.root && message !== null && /^(object|function)$/.test(typeof message))) {
        if (!globalThis[key]) Object.defineProperty(globalThis, key, { value: { n: 0, m: {} }, enumerable: false });
        id = ++globalThis[key].n; globalThis[key].m[id] = message;
      }
      send(JSON.stringify({ channel: c.channel, value: r.value, id, depth: c.depth, root: c.root }));
    };
  };
  const de = x => {
    switch (x.t) {
      case "undefined": return undefined;
      case "null": return null;
      case "number": return x.v === "-0" ? -0 : Number(x.v);
      case "bigint": return BigInt(x.v);
      case "date": return new Date(x.v);
      case "regexp": return new RegExp(x.v.pattern, x.v.flags || "");
      case "array": return x.v.map(de);
      case "set": return new Set(x.v.map(de));
      case "map": return new Map(x.v.map(([k, v]) => [de(k), de(v)]));
      case "object": { const o = {}; for (const [k, v] of x.v) o[de(k)] = de(v); return o; }
      case "ref": return refs[x.v];
      case "channel": return channel(x.v);
      default: return x.v;
    }
  };
  if (spec.op === "ser") return JSON.stringify(ser(refs[0], spec.depth, false));
  if (spec.op === "nodes") return ser(refs[0], spec.depth, true);
  return (/*FN*/).apply(de(spec.self), spec.args.map(de));
}
