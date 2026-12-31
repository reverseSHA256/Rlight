//! Hostile pages must not hang or stop the worker, and must not reach the native functions.
use rl_engine::*;
use serde_json::{Value, json};
use std::time::Duration;

/// Runs `js` in one page, then checks that another page of the same worker still answers.
async fn hostile(js: &str) -> Value {
    let b = Browser::new(BrowserConfig { workers: 1, script_budget: Duration::from_secs(5), ..Default::default() }).unwrap();
    let (bad, good) = (b.new_page(PageOptions::default()).await.unwrap(), b.new_page(PageOptions::default()).await.unwrap());
    for p in [&bad, &good] { let o = NavOptions { html: Some("<body><div id=box>hi</div></body>".into()), ..Default::default() }; p.goto("https://ex.com/", o).await.unwrap(); }
    let r = tokio::time::timeout(Duration::from_secs(20), bad.eval(js)).await.expect("bad page hangs");
    let v = tokio::time::timeout(Duration::from_secs(5), good.eval("box.textContent + 1")).await.expect("other page hangs").expect("other page failed");
    assert_eq!(v, json!("hi1"));
    r.unwrap_or_else(|e| json!(e.to_string()))
}
const NAME: &str = "const n = f => { try { f(); return 'ok' } catch (e) { return e.name } };";

#[tokio::test(flavor = "multi_thread")]
async fn shadow_cycle() {
    let v = hostile(&format!("(() => {{ {NAME} const d = document.createElement('div'); d.append('x'); const s = d.attachShadow({{mode:'open'}}); const r = n(() => s.appendChild(d)); return [r, d.isConnected] }})()")).await;
    assert_eq!(v, json!(["HierarchyRequestError", false]));
}
#[tokio::test(flavor = "multi_thread")]
async fn template_cycle() {
    let v = hostile(&format!("(() => {{ {NAME} const t = document.createElement('template'), d = document.createElement('div'); d.append(t); const r = [n(() => t.content.appendChild(t)), n(() => t.content.appendChild(d))]; return [...r, t.outerHTML, t.cloneNode(true).outerHTML] }})()")).await;
    assert_eq!(v, json!(["HierarchyRequestError", "HierarchyRequestError", "<template></template>", "<template></template>"]));
}
#[tokio::test(flavor = "multi_thread")]
async fn deep_document() {
    let v = hostile("new DOMParser().parseFromString('<div>'.repeat(20000) + 'x', 'text/html').body.textContent").await;
    assert_eq!(v, json!("x"));
}
#[tokio::test(flavor = "multi_thread")]
async fn deep_live_document() {
    let v = hostile("(() => { let d = box; for (let i = 0; i < 20000; i++) d = d.appendChild(document.createElement('div')); return document.querySelectorAll('div div').length })()").await;
    assert_eq!(v, json!(20000));
}
#[tokio::test(flavor = "multi_thread")]
async fn endless_reject_handler() {
    hostile("onunhandledrejection = () => { for (;;); }; Promise.reject(1); 1").await;
    hostile("onunhandledrejection = () => { Promise.reject(1) }; Promise.reject(1); 1").await;
}
#[tokio::test(flavor = "multi_thread")]
async fn internals_stay_hidden() {
    let v = hostile(r#"(async () => {
        const seen = new Set(), P = Object.prototype;
        const look = o => { if (o && typeof o === 'object' && !(o instanceof Node)) { if (!Object.hasOwn(o, 'constructor') && Object.getPrototypeOf(o) === P && Object.values(Object.getOwnPropertyDescriptors(o)).filter(d => typeof d.value === 'function').length > 10) seen.add('table ' + Object.keys(o).slice(0, 12)); const d = k => Object.getOwnPropertyDescriptor(o, k); if (d('setInnerHTML') || d('op') && d('hooks')) seen.add('op'); if (d('domContentLoaded')) seen.add('hooks'); if (d('needsParserHook') || d('wrap') || d('wrapNode')) seen.add('i') } };
        const names = ['needsParserHook', 'unhandled', 'parserInserted', 'timer', 'remote', 'resize', 'ws', 'worker', 'popState', 'fire', 'action', 'page', 'debug', 'op', 'hooks', 'i', 'frame', 'chunk', 'done', 'test', 'createRange', 'activeElement', 'eventParent', 'fonts', 'frameWindow', 'styleSheetsOf', 'formNamed', 'beforeBlur', 'frameDocument', 'baseURL', 'adoptedChanged', 'load', 'domContentLoaded', 'reportException', 'fail', 'response', 'crash'];
        for (const n of names) Object.defineProperty(P, n, { configurable: true, get() { look(this); return undefined }, set(v) { look(this); Object.defineProperty(this, n, { value: v, writable: true, configurable: true }) } });
        const call = Function.prototype.call, apply = Function.prototype.apply;
        Function.prototype.call = function (...a) { look(a[0]); a.forEach(look); return Reflect.apply(this, a[0], a.slice(1)) };
        Function.prototype.apply = function (t, a) { look(t); return Reflect.apply(this, t, a || []) };
        for (const f of ['forEach', 'map', 'push', 'filter', 'includes']) { const g = Array.prototype[f]; Array.prototype[f] = function (...a) { look(this); a.forEach === undefined || a.length && look(a[0]); return Reflect.apply(g, this, a) } }
        box.innerHTML = '<p onclick="1">a</p>'; box.firstChild.click(); customElements.define('x-y', class extends HTMLElement {}); box.append(document.createElement('x-y'));
        new MutationObserver(() => {}).observe(box, { childList: true }); box.append('q'); await new Promise(r => setTimeout(r, 20)); Promise.reject(1); await new Promise(r => setTimeout(r, 20));
        try { null.x } catch (e) { e.stack }
        const old = Error.prepareStackTrace; Error.prepareStackTrace = (e, s) => { for (const c of s) { look(c.getThis && c.getThis()); const f = c.getFunction && c.getFunction(); if (f && /native code/.test(Function.prototype.toString.call(f)) || c.getFileName && /^rlight:/.test(c.getFileName()) && f) seen.add('function') } return '' };
        [1].forEach(() => { box.addEventListener('zz', () => { new Error().stack }) }); box.dispatchEvent(new Event('zz')); Error.prepareStackTrace = old;
        for (const n of names) delete P[n]; Function.prototype.call = call; Function.prototype.apply = apply;
        return [...seen];
    })()"#).await;
    assert_eq!(v, json!([]));
}
#[tokio::test(flavor = "multi_thread")]
async fn panic_stays_in_one_page() {
    let b = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap();
    let (bad, good) = (b.new_page(PageOptions::default()).await.unwrap(), b.new_page(PageOptions::default()).await.unwrap());
    let e = bad.with_view(|_| panic!("test")).await.map(|_: ()| ()).unwrap_err().to_string();
    assert_eq!(e, "page crashed: test");
    assert_eq!(good.eval("1 + 1").await.unwrap(), json!(2));
    assert!(bad.eval("1").await.is_err());
}
