//! Runs the network classes (22-net.js) inside the real engine, without sockets.
use rl_engine::*;

async fn eval(js: &str) -> serde_json::Value {
    let browser = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap();
    let page = browser.new_page(PageOptions::default()).await.unwrap();
    let nav = NavOptions { html: Some("<p>x</p>".into()), wait_until: WaitUntil::DomContentLoaded, ..Default::default() };
    page.goto("https://a.test/x/", nav).await.unwrap();
    page.eval(js).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn bodies_streams_and_urls() {
    let v = eval(r#"(async () => {
        const out = {};
        out.json = await fetch('data:application/json,{"a":[1,"é"]}').then(r => r.json());
        const url = URL.createObjectURL(new Blob(['ab', new Uint8Array([99])], { type: 'text/plain' }));
        const r = await fetch(url), c = r.clone();
        out.blob = [url.startsWith('blob:https://a.test/'), await r.text(), (await c.arrayBuffer()).byteLength, r.headers.get('content-type')];
        const f = new FormData(); f.append('k', 'v'); f.append('f', new Blob(['zz']), 'n.txt');
        const back = await new Response(f).formData();
        out.form = [back.get('k'), back.get('f').name, await back.get('f').text()];
        out.stream = [];
        const s = ReadableStream.from([1, 2]).pipeThrough(new TransformStream({ transform(x, k) { k.enqueue(x * 2); } }));
        for await (const x of s) out.stream.push(x);
        out.xhr = await new Promise(done => {
            const x = new XMLHttpRequest(), ev = [];
            for (const t of ['loadstart', 'progress', 'load', 'loadend']) x.addEventListener(t, e => ev.push(t + e.isTrusted));
            x.responseType = 'json'; x.onloadend = () => done([ev, x.response, x.status]);
            x.open('GET', 'data:application/json,[7]'); x.send();
        });
        out.reader = await new Promise(done => { const x = new FileReader(); x.onload = () => done(x.result); x.readAsDataURL(new Blob(['hi'])); });
        out.sync = (() => { try { new XMLHttpRequest().open('GET', '/', false); } catch (e) { return e.name; } })();
        const ac = new AbortController(); ac.abort();
        out.abort = await fetch('/', { signal: ac.signal }).catch(e => e.name);
        return out;
    })()"#).await;
    assert_eq!(v, serde_json::json!({
        "json": {"a": [1, "é"]},
        "blob": [true, "abc", 3, "text/plain"],
        "form": ["v", "n.txt", "zz"],
        "stream": [2, 4],
        "xhr": [["loadstarttrue", "progresstrue", "loadtrue", "loadendtrue"], [7], 200],
        "reader": "data:application/octet-stream;base64,aGk=",
        "sync": "NotSupportedError",
        "abort": "AbortError",
    }));
}
