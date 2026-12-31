#!/usr/bin/env node
// Finds the built-in functions that common pages use, for crates/rl-engine/src/common_functions.txt: they go into the V8 snapshot
// as ready code, so a page does not compile them. The six pages here do what most sites do.
//   node tools/common-functions.mjs [program]      run it after larger changes in src/js, then tools/build.sh
import http from 'node:http'; import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path';
import { execFile } from 'node:child_process'; import { fileURLToPath } from 'node:url';
const root = fileURLToPath(new URL('..', import.meta.url)), bin = path.resolve(process.argv[2] ?? root + 'target/release/rlight'), js = root + 'crates/rl-engine/src/js/';
const html = (body, script) => `<!doctype html><html lang=en><head><title>Page</title><meta name=viewport content="width=device-width"><style>.open{display:block}.hidden{display:none}</style></head><body>${body}<script>${script}</script></body></html>`;
const pages = {
  menu: html('<nav id=nav class=closed><button class=toggle aria-expanded=false>Menu</button><ul><li><a href="/a">A</a><li><a href="/b">B</a></ul></nav><main><h1>Title</h1><p class=lead>Text</p></main>',
    `document.addEventListener('DOMContentLoaded', () => { const nav = document.getElementById('nav'), b = document.querySelector('.toggle');
      b.addEventListener('click', e => { e.preventDefault(); nav.classList.toggle('open'); nav.classList.remove('closed'); b.setAttribute('aria-expanded', nav.classList.contains('open')); });
      document.querySelectorAll('nav a').forEach(a => { if (a.getAttribute('href') === location.pathname) a.classList.add('active'); a.dataset.seen = '1'; }); b.click();
      window.addEventListener('load', () => { document.body.classList.add('ready'); }); window.addEventListener('scroll', () => {}, { passive: true }); });`),
  list: html('<div id=app><p class=loading>Loading</p></div>',
    `const app = document.getElementById('app'); fetch('/items.json').then(r => { if (!r.ok) throw new Error(r.status); return r.json(); }).then(d => { app.innerHTML = ''; const f = document.createDocumentFragment();
      for (const x of d.items) { const e = document.createElement('article'); e.className = 'card'; e.id = 'c' + x.id; const h = document.createElement('h2'); h.textContent = x.name; const a = document.createElement('a'); a.href = '/item/' + x.id; a.textContent = 'More'; e.appendChild(h); e.append(a, ' ', x.text); f.appendChild(e); }
      app.appendChild(f); app.querySelector('.card').style.color = 'red'; document.title = d.items.length + ' items'; });`),
  template: html('<div id=root></div><template id=t><li class=row><b></b></li></template><ul id=l></ul>',
    `const root = document.querySelector('#root'); root.innerHTML = '<section class="box"><h2>Hello</h2><ul>' + [1, 2, 3].map(i => '<li data-id="' + i + '"><button>x</button> Row ' + i + '</li>').join('') + '</ul></section>';
      root.addEventListener('click', e => { const li = e.target.closest('li'); if (li) li.remove(); }); root.querySelector('button').click(); const t = document.getElementById('t'), l = document.getElementById('l');
      for (let i = 0; i < 3; i++) { const c = t.content.cloneNode(true); c.querySelector('b').textContent = 'n' + i; l.append(c); } l.insertBefore(l.lastElementChild, l.firstElementChild); l.insertAdjacentHTML('beforeend', '<li>end</li>');
      l.children[0].replaceWith(document.createTextNode('gone')); l.parentNode.removeChild(l); setTimeout(() => { root.firstChild.className += ' late'; }, 0);`),
  form: html('<form id=f action="/send" method=post><label>Name <input name=name required></label><input type=email name=mail><select name=s><option value=1>One<option value=2>Two</select><input type=checkbox name=ok><textarea name=t></textarea><button>Send</button></form><p id=o></p>',
    `const f = document.querySelector('#f'), o = document.querySelector('#o'); f.elements.name.addEventListener('input', e => { o.textContent = e.target.value; }); f.elements.name.value = 'Ann'; f.elements.name.dispatchEvent(new Event('input', { bubbles: true }));
      f.elements.s.value = '2'; f.elements.ok.checked = true; f.addEventListener('submit', async e => { e.preventDefault(); const d = new FormData(f); const r = await fetch('/items.json', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(Object.fromEntries(d)) });
      const j = await r.json(); o.innerHTML = '<b>' + j.items.length + '</b>'; f.reset(); }); f.querySelector('button').click();`),
  count: html('<main><h1>Shop</h1><p>Text</p></main>',
    `const w = window, d = document, n = navigator; d.cookie = 'seen=1; path=/'; const had = d.cookie.split('; ').length; localStorage.setItem('id', 'x' + had); sessionStorage.setItem('s', '1'); const id = localStorage.getItem('id');
      w.dataLayer = w.dataLayer || []; w.dataLayer.push({ id, lang: n.language, ua: n.userAgent, w: w.innerWidth, h: w.innerHeight, r: d.referrer, u: location.href, t: performance.now() });
      const s = d.createElement('script'); s.src = '/lib.js'; s.async = true; const first = d.getElementsByTagName('script')[0]; first.parentNode.insertBefore(s, first); s.onload = () => { d.documentElement.setAttribute('data-lib', w.lib); };
      const u = new URL(location.href); u.searchParams.set('a', '1'); history.replaceState({ a: 1 }, '', u); if (w.matchMedia('(max-width: 600px)').matches) d.body.classList.add('small'); const x = new XMLHttpRequest(); x.open('GET', '/items.json'); x.onload = () => { JSON.parse(x.responseText); }; x.send();`),
  lazy: html('<div id=a><div class=item>1</div><div class=item>2</div></div><div id=end></div>',
    `const a = document.getElementById('a'); new MutationObserver(l => { a.dataset.n = l.length; }).observe(a, { childList: true, subtree: true }); let k = 0;
      const io = new IntersectionObserver(es => { for (const e of es) if (e.isIntersecting && k++ < 2) { const p = document.createElement('div'); p.className = 'item'; p.textContent = 'more ' + k; a.appendChild(p); } else io.unobserve(e.target); }); io.observe(document.getElementById('end'));
      requestAnimationFrame(() => { const r = a.getBoundingClientRect(); a.style.setProperty('--h', r.height + 'px'); getComputedStyle(a).display; }); a.dispatchEvent(new CustomEvent('ready', { detail: 1 })); Promise.resolve().then(() => a.offsetHeight);`),
};
const s = http.createServer((q, r) => { q.resume(); const p = q.url.slice(1).split('?')[0], b = p === 'items.json' ? JSON.stringify({ items: Array.from({ length: 5 }, (_, id) => ({ id, name: 'Item ' + id, text: 'Text' })) }) : p === 'lib.js' ? 'window.lib=1' : pages[p];
  r.writeHead(b ? 200 : 404, { 'content-type': p.endsWith('.json') ? 'application/json' : p.endsWith('.js') ? 'text/javascript' : 'text/html' }); r.end(b); }).listen(0, '127.0.0.1');
await new Promise(k => s.once('listening', k)); const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hot-')), used = new Map(), src = {}, BEFORE = 24, AFTER = 40;
for (const f of fs.readdirSync(js).filter(f => f.endsWith('.js'))) src[f] = fs.readFileSync(js + f, 'utf8');
await Promise.all(Object.keys(pages).map(async p => { const log = `${dir}/${p}.log`;
  await new Promise((ok, no) => execFile(bin, [`--v8-flags=--log-function-events --logfile=${log} --no-logfile-per-isolate`, 'fetch', `http://127.0.0.1:${s.address().port}/${p}`, '--allow-private-network', '--quiet'], { timeout: 20000 }, e => e ? no(e) : ok()));
  const names = {}, got = new Set(); for (const l of fs.readFileSync(log, 'utf8').split('\n')) { const x = l.split(','); if (x[0] === 'script-details' && x[2]?.startsWith('rlight:')) names[x[1]] = x[2].slice(7); if (x[0] === 'function' && names[x[2]] && (x[1] === 'interpreter' || x[1] === 'first-execution')) got.add(names[x[2]] + ' ' + x[3]); }
  if (got.size < 20) throw new Error(`page ${p}: only ${got.size} functions seen; is the program from another state of src/js?`); for (const g of got) used.set(g, (used.get(g) ?? 0) + 1); }));
const out = new Set(); let skipped = 0;
for (const [g, n] of used) { if (n < 2) continue; const [f, at] = g.split(' '), i = +at; if (i < BEFORE) { skipped++; continue; } out.add(`${f} ${JSON.stringify(src[f].slice(i - BEFORE, i + AFTER))}`); }
fs.writeFileSync(root + 'crates/rl-engine/src/common_functions.txt', [...out].sort().join('\n') + '\n'); fs.rmSync(dir, { recursive: true }); s.close();
console.log(`${used.size} functions seen, ${out.size} used by two pages or more, ${skipped} too near the start of their file`);
