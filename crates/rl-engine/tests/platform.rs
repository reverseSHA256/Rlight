//! Platform APIs inside the real engine, no network.
use rl_engine::*;
use serde_json::{json, Value};

async fn eval(js: &str) -> Value {
    let b = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap();
    let p = b.new_page(PageOptions::default()).await.unwrap();
    let o = NavOptions { html: Some("<html><body><div id=box>hi</div></body></html>".into()), ..Default::default() };
    p.goto("https://ex.com/a/b?x=1", o).await.unwrap();
    p.eval(&format!("(async()=>{{{js}}})().then(v=>new Promise(r=>setTimeout(r,1,v)))")).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_and_urls() {
    let v = eval(r#"return [window instanceof Window, box.id, typeof nope, location.href, new URL('../z?q#h','https://a.com/b/c/').href, setTimeout.toString(), document.URL,
        new TextDecoder().decode(new TextEncoder().encode('a€')), atob('aGk='), [...new Uint8Array(await crypto.subtle.digest('SHA-256', new Uint8Array(0)))][0], navigator.languages[0], String(window), innerWidth, document.createElement('p').constructor.toString(), fetch.toString(), XMLHttpRequest.prototype.open.toString(), (function(){ return 1 }).toString()]"#).await;
    assert_eq!(v, json!([true, "box", "undefined", "https://ex.com/a/b?x=1", "https://a.com/b/z?q#h", "function setTimeout() { [native code] }", "https://ex.com/a/b?x=1", "a€", "hi", 227, "en-US", "[object Window]", 1280, "function HTMLParagraphElement() { [native code] }", "function fetch() { [native code] }", "function open() { [native code] }", "function(){ return 1 }"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_and_events() {
    let v = eval(r#"const l=[], n0=history.length; onhashchange=e=>l.push(e.isTrusted, e.newURL); onpopstate=e=>l.push(e.state && e.state.n);
        history.pushState({n:1},'','/one'); history.pushState({n:2},'','/two'); history.back(); await new Promise(r=>setTimeout(r,60));
        l.push(location.pathname, document.URL, history.length-n0); location.hash='x'; await new Promise(r=>setTimeout(r,60)); l.push(location.href, document.URL); return l"#).await;
    assert_eq!(v, json!([1, "/one", "https://ex.com/one", 2, null, true, "https://ex.com/one#x", "https://ex.com/one#x", "https://ex.com/one#x"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn storage_messages_idb() {
    let v = eval(r#"localStorage.setItem('a','1'); localStorage.b=2; const l=[Object.keys(localStorage).sort().join(), localStorage.length];
        const c=new MessageChannel(); const got=new Promise(r=>c.port1.onmessage=e=>r(e.data)); c.port2.postMessage({x:new Map([[1,2]])}); l.push((await got).x.get(1));
        const p=r=>new Promise((a,b)=>{r.onsuccess=()=>a(r.result);r.onerror=()=>b(r.error)}); const o=indexedDB.open('d',1); o.onupgradeneeded=()=>o.result.createObjectStore('s',{autoIncrement:true});
        const db=await p(o); const s=db.transaction('s','readwrite').objectStore('s'); await p(s.add({v:1})); await p(s.add({v:2})); l.push((await p(s.getAll())).map(x=>x.v));
        const ch=await caches.open('c'); await ch.put('/k', new Response('body')); l.push(await (await caches.match('/k')).text());
        const w=new Response(new Blob(['ab']).stream().pipeThrough(new TextDecoderStream()).pipeThrough(new TextEncoderStream())); l.push(await w.text());
        const seen=[]; addEventListener('error',e=>{seen.push(e.message);e.preventDefault()}); setTimeout(()=>{throw new Error('t')}); addEventListener('unhandledrejection',e=>{seen.push(e.reason);e.preventDefault()}); Promise.reject('r'); await new Promise(r=>setTimeout(r,30)); l.push(seen.sort());
        await new Promise(r=>requestAnimationFrame(r)); return l"#).await;
    assert_eq!(v, json!(["a,b", 2, 2, [1, 2], "body", "ab", ["Uncaught Error: t", "r"]]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stealth_is_consistent() {
    let b = Browser::new(BrowserConfig { workers: 1, stealth: true, ..Default::default() }).unwrap();
    let p = b.new_page(PageOptions::default()).await.unwrap();
    p.goto("https://ex.com/", NavOptions { html: Some("<p>".into()), ..Default::default() }).await.unwrap();
    let v = p.eval("[navigator.webdriver, 'webdriver' in navigator, {Win32:'Windows',MacIntel:'macOS'}[navigator.platform] ?? 'Linux', performance.timing.loadEventEnd > 0, navigator.plugins.length, typeof chrome, Object.getOwnPropertyNames(navigator).length]").await.unwrap();
    assert_eq!(v, json!([false, true, v[2], true, 5, "object", 0]));
    assert_eq!(p.eval("navigator.userAgentData.platform").await.unwrap(), v[2]);
}

/// Try any script: JS='return 1' cargo test -p rl-engine --test platform -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn try_script() { println!("{}", eval(&std::env::var("JS").unwrap()).await); }
