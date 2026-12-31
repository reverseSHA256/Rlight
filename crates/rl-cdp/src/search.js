function(query) {
  const q = query.trim(), low = q.toLowerCase(), out = new Set();
  if (!q) return [];
  const open = low.startsWith('<'), close = low.endsWith('>'), tag = low.slice(open ? 1 : 0, close ? -1 : undefined);
  const quoted = low.length > 1 && low.startsWith('"') && low.endsWith('"'), value = low.replace(/^"|"$/g, '');
  const named = n => open && close ? n === tag : open ? n.startsWith(tag) : close ? n.endsWith(tag) : n.includes(tag);
  const walk = document.createTreeWalker(this, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT | NodeFilter.SHOW_COMMENT | NodeFilter.SHOW_CDATA_SECTION);
  for (let n; (n = walk.nextNode());) {
    if (n.nodeType !== 1) { if (n.nodeValue.toLowerCase().includes(low)) out.add(n); continue; }
    if (named(n.nodeName.toLowerCase()) || Array.from(n.attributes).some(a => a.name.includes(low) || (quoted ? a.value.toLowerCase() === value : a.value.toLowerCase().includes(value)))) out.add(n);
  }
  try {
    const r = document.evaluate(q, this, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
    for (let i = 0; i < r.snapshotLength; i++) { const n = r.snapshotItem(i); out.add(n.nodeType === 2 ? n.ownerElement : n); }
  } catch {}
  try { for (const n of this.querySelectorAll(q)) out.add(n); } catch {}
  return Array.from(out);
}
