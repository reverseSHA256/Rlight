//! Automation scripts: plain JavaScript in its own V8 isolate on its own thread. Page actions are async calls
//! that a tokio task answers through the engine's `Page` handle, so the isolate never touches a page worker.
use anyhow::{Result, anyhow};
use futures::future::BoxFuture;
use rl_engine::{Browser, Context, Page, PageOptions};
use serde_json::Value;
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, mpsc}, time::Duration};
use tokio::sync::{OnceCell, mpsc as async_mpsc, oneshot};

pub type OnLine = Arc<dyn Fn(bool, &str) + Send + Sync>;
#[derive(Clone)]
pub struct RunOptions {
    pub timeout: Duration,
    /// Pages open here; None = the browser's default context
    pub context: Option<Context>,
    /// The first `new Page()` of the script is this page; it stays open afterwards
    pub page: Option<Page>,
    /// Called for every console line at once: (stderr, line)
    pub on_line: Option<OnLine>,
    /// Visible to the script as `args`
    pub args: Value,
    /// Told (name, value) of every $LP_* name that is filled in, so that the caller can keep the value out of its output
    pub on_secret: Option<Arc<dyn Fn(&str, &str) + Send + Sync>>,
    /// The script may only write new files below this folder; None = wherever it says
    pub write_below: Option<std::path::PathBuf>,
}
impl Default for RunOptions {
    fn default() -> Self { Self { timeout: Duration::from_secs(120), context: None, page: None, on_line: None, args: Value::Array(vec![]), on_secret: None, write_below: None } }
}
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ScriptOutput {
    pub console: Vec<String>,
    /// What the script returned (`return x;` at the top level), null otherwise
    pub value: Value,
    /// What the answers of the page left out, for the user and not for the script
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}
/// A failed script. Downcast from the anyhow error to get the output printed before the failure.
#[derive(Clone, Debug)]
pub struct ScriptError { pub message: String, pub console: Vec<String> }
impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.message) }
}
impl std::error::Error for ScriptError {}

struct Call { id: u32, page: u32, op: String, args: Value }
type Host = Arc<dyn Fn(Call) -> BoxFuture<'static, Result<Value>> + Send + Sync>;

pub async fn run_script(browser: &Browser, source: &str, options: RunOptions) -> Result<ScriptOutput> {
    let context = options.context.clone().unwrap_or_else(|| browser.default_context());
    let pages: Arc<Mutex<HashMap<u32, Arc<OnceCell<Page>>>>> = Default::default();
    if let Some(p) = &options.page { pages.lock().unwrap().insert(1, Arc::new(OnceCell::new_with(Some(p.clone())))); }
    let known = pages.clone();
    let notes: Arc<Mutex<Vec<String>>> = Default::default();
    let noted = notes.clone();
    let (text, on_secret) = (Arc::<str>::from(source), options.on_secret);
    let root = options.write_below.map(Arc::<std::path::Path>::from);
    let host: Host = Arc::new(move |mut call| {
        let (context, cell) = (context.clone(), known.lock().unwrap().entry(call.page).or_default().clone());
        let (text, on_secret) = (text.clone(), on_secret.clone());
        let (root, noted) = (root.clone(), noted.clone());
        Box::pin(async move {
            let on = move |k: &str, v: &str| if let Some(f) = &on_secret { f(k, v) };
            crate::secrets::expand_written(&mut call.args, &text, &on)?;
            let page = cell.get_or_try_init(|| context.new_page(PageOptions::default())).await?;
            let r = crate::ops::run_op_with(page, &call.op, &call.args, &on, root.as_deref()).await?;
            if matches!(call.op.as_str(), "links" | "tree") && let Some(n) = crate::ops::without_frames(page.frames().await?.len().saturating_sub(1), "page.markdown()") {
                let n = format!("page.{}(): {n}", call.op); let mut l = noted.lock().unwrap(); if !l.contains(&n) { l.push(n) }
            }
            Ok(r)
        })
    });
    let mut out = run_isolated(source, options.args, options.timeout, host, options.on_line).await;
    if let Ok(o) = &mut out { o.notes = std::mem::take(&mut *notes.lock().unwrap()) }
    let open: Vec<Page> = pages.lock().unwrap().values().filter_map(|c| c.get().cloned()).collect();
    let keep = options.page.map(|p| p.id());
    for p in open.into_iter().filter(|p| Some(p.id()) != keep) { let _ = tokio::time::timeout(Duration::from_secs(2), p.close()).await; }
    out
}

/// Stops the isolate when the caller drops the future (Ctrl-C) or time is up.
struct Stop(Arc<OnceLock<v8::IsolateHandle>>);
impl Drop for Stop { fn drop(&mut self) { if let Some(h) = self.0.get() { h.terminate_execution(); } } }

async fn run_isolated(source: &str, args: Value, timeout: Duration, host: Host, on_line: Option<OnLine>) -> Result<ScriptOutput> {
    let (call_tx, mut calls) = async_mpsc::unbounded_channel::<Call>();
    let (answer_tx, answers) = mpsc::channel::<(u32, Result<String, String>)>();
    let (done_tx, mut done) = oneshot::channel();
    let console: Arc<Mutex<Vec<String>>> = Default::default();
    let stop = Stop(Default::default());
    let (handle, lines, source) = (stop.0.clone(), console.clone(), source.to_string());
    std::thread::Builder::new().name("rl-script".into()).stack_size(8 << 20)
        .spawn(move || { let _ = done_tx.send(isolate_main(&source, &args.to_string(), call_tx, answers, lines, on_line, handle)); })?;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut running = tokio::task::JoinSet::new();
    let result = loop {
        tokio::select! {
            r = &mut done => break r.unwrap_or_else(|_| Err("the script thread crashed".into())),
            _ = &mut deadline => break Err(format!("script timed out after {} ms", timeout.as_millis())),
            Some(call) = calls.recv() => {
                let host = host.clone();
                running.spawn(async move {
                    let id = call.id;
                    // The sleep primitive needs no page
                    let r = if call.op == "sleep" {
                        let ms = call.args["ms"].as_f64().unwrap_or(0.0).clamp(0.0, 86_400_000.0);
                        tokio::time::sleep(Duration::from_millis(ms as u64)).await;
                        Ok(Value::Null)
                    } else { host(call).await };
                    (id, r.map(|v| v.to_string()).map_err(|e| format!("{e:#}")))
                });
            }
            Some(r) = running.join_next() => match r {
                Ok(answer) => { let _ = answer_tx.send(answer); }
                Err(e) => break Err(format!("a page action crashed: {e}")),
            },
        }
    };
    let console = std::mem::take(&mut *console.lock().unwrap());
    match result {
        Ok(value) => Ok(ScriptOutput { console, value, notes: vec![] }),
        Err(message) => Err(anyhow!(ScriptError { message, console })),
    }
}

struct Slot {
    calls: async_mpsc::UnboundedSender<Call>,
    console: Arc<Mutex<Vec<String>>>,
    on_line: Option<OnLine>,
    open_calls: usize,
    done: Option<Result<Value, String>>,
}

fn on_send(scope: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let id = a.get(0).uint32_value(scope).unwrap_or(0);
    let page = a.get(1).uint32_value(scope).unwrap_or(0);
    let op = a.get(2).to_rust_string_lossy(scope);
    let args = serde_json::from_str(&a.get(3).to_rust_string_lossy(scope)).unwrap_or(Value::Null);
    if let Some(s) = scope.get_slot_mut::<Slot>() {
        s.open_calls += 1;
        let _ = s.calls.send(Call { id, page, op, args });
    }
}
fn on_log(scope: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let line = a.get(0).to_rust_string_lossy(scope);
    let to_stderr = a.get(1).is_true();
    if let Some(s) = scope.get_slot::<Slot>() {
        if let Some(f) = &s.on_line { f(to_stderr, &line); }
        s.console.lock().unwrap().push(line);
    }
}
fn on_done(scope: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _: v8::ReturnValue) {
    let ok = a.get(0).is_true();
    let text = a.get(1).to_rust_string_lossy(scope);
    let result = if ok { serde_json::from_str(&text).map_err(|e| e.to_string()) } else { Err(text) };
    if let Some(s) = scope.get_slot_mut::<Slot>() { s.done.get_or_insert(result); }
}

fn isolate_main(source: &str, args: &str, calls: async_mpsc::UnboundedSender<Call>, answers: mpsc::Receiver<(u32, Result<String, String>)>,
    console: Arc<Mutex<Vec<String>>>, on_line: Option<OnLine>, handle: Arc<OnceLock<v8::IsolateHandle>>) -> Result<Value, String> {
    let isolate = &mut rl_engine::script_isolate();
    let _ = handle.set(isolate.thread_safe_handle());
    isolate.set_slot(Slot { calls, console, on_line, open_calls: 0, done: None });
    v8::scope!(let scope, isolate);
    let context = rl_engine::script_context(scope).ok_or("the script engine did not start")?;
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    macro_rules! ok {
        ($e:expr) => { match $e {
            Some(v) => v,
            None => return Err(match scope.message() { Some(m) => {
                let line = m.get_line_number(scope).unwrap_or(0);
                format!("{} (line {line})", m.get(scope).to_rust_string_lossy(scope))
            } None => "the script was stopped".into() }),
        } };
    }
    let undefined: v8::Local<v8::Value> = v8::undefined(scope).into();
    let code = ok!(v8::String::new(scope, include_str!("prelude.js")));
    let prelude = ok!(v8::Script::compile(scope, code, None));
    let prelude = ok!(prelude.run(scope)).cast::<v8::Function>();
    let native: [v8::Local<v8::Value>; 4] = [
        ok!(v8::Function::new(scope, on_send)).into(), ok!(v8::Function::new(scope, on_log)).into(),
        ok!(v8::Function::new(scope, on_done)).into(), ok!(v8::String::new(scope, args)).into(),
    ];
    let pair = ok!(prelude.call(scope, undefined, &native)).cast::<v8::Array>();
    let settle = ok!(pair.get_index(scope, 0)).cast::<v8::Function>();
    let run = ok!(pair.get_index(scope, 1)).cast::<v8::Function>();

    let wrapped = ok!(v8::String::new(scope, &format!("(async () => {{{source}\n}})\n//# sourceURL=script.js")));
    let main = ok!(v8::Script::compile(scope, wrapped, None));
    let main = ok!(main.run(scope));
    if !main.is_function() { return Err("the script is not valid: unbalanced braces".into()); }
    ok!(run.call(scope, undefined, &[main]));
    loop {
        let slot = scope.get_slot_mut::<Slot>().expect("set above");
        if let Some(r) = slot.done.take() { return r; }
        if slot.open_calls == 0 { return Err("the script waits for something that can never happen".into()); }
        let Ok((id, answer)) = answers.recv() else { return Err("the script was stopped".into()) };
        scope.get_slot_mut::<Slot>().expect("set above").open_calls -= 1;
        let (good, text) = match &answer { Ok(t) => (true, t), Err(t) => (false, t) };
        let a: [v8::Local<v8::Value>; 3] = [v8::Integer::new_from_unsigned(scope, id).into(), v8::Boolean::new(scope, good).into(), ok!(v8::String::new(scope, text)).into()];
        ok!(settle.call(scope, undefined, &a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn echo() -> Host {
        Arc::new(|c: Call| Box::pin(async move {
            match c.op.as_str() {
                "click" if c.args["selector"] == "#gone" => anyhow::bail!("no element matches #gone"),
                "title" => { tokio::time::sleep(Duration::from_millis(20)).await; Ok(json!(format!("page {}", c.page))) }
                _ => Ok(json!({ "op": c.op, "args": c.args })),
            }
        }))
    }
    async fn go(src: &str, ms: u64) -> Result<ScriptOutput> { run_isolated(src, json!(["a", 2]), Duration::from_millis(ms), echo(), None).await }

    #[tokio::test]
    async fn actions_reach_the_host() {
        let o = go("const page = new Page(), other = new Page(); console.log('hi', {a: 1}, args[1]);\n\
            const t = await Promise.all([page.title(), other.title()]); await sleep(5);\n\
            const e = await page.evaluate((x, y) => x + y, 1, 'b');\n\
            return { t, g: await page.goto('http://x/', { waitUntil: 'load' }), e: e.args.expression, s: await page.select('#s', 'a', 'b') };", 5000).await.unwrap();
        assert_eq!(o.console, ["hi {\"a\":1} 2"]);
        assert_eq!(o.value["t"], json!(["page 1", "page 2"]));
        assert_eq!(o.value["g"]["args"], json!({ "url": "http://x/", "waitUntil": "load" }));
        assert_eq!(o.value["e"], json!("((x, y) => x + y)(1,\"b\")"));
        assert_eq!(o.value["s"]["args"], json!({ "selector": "#s", "values": ["a", "b"] }));
    }
    #[tokio::test]
    async fn failures_are_reported() {
        let e = go("console.log('before'); await new Page().click('#gone');", 5000).await.unwrap_err();
        assert!(e.to_string().starts_with("Error: click: no element matches #gone\n") && e.to_string().contains("script.js:1:"), "{e}");
        assert_eq!(e.downcast_ref::<ScriptError>().unwrap().console, ["before"]);
        assert!(go("try { await new Page().click('#gone') } catch (e) { return e.message }", 5000).await.unwrap().value == "click: no element matches #gone");
        assert!(go("let let = 1", 5000).await.unwrap_err().to_string().contains("SyntaxError"));
        assert!(go("await new Promise(() => {})", 5000).await.unwrap_err().to_string().contains("never happen"));
        assert!(go("throw 'plain'", 5000).await.unwrap_err().to_string().contains("plain"));
    }
    #[tokio::test]
    async fn endless_loops_time_out() {
        assert!(go("for (;;) {}", 200).await.unwrap_err().to_string().contains("timed out"));
        assert!(go("await sleep(60000)", 100).await.unwrap_err().to_string().contains("timed out"));
    }
    #[tokio::test]
    async fn recorded_steps_replay() {
        let mut r = crate::Recorder::default();
        r.push("goto", json!({ "url": "https://example.com/\"q\"" }));
        r.push("fill", json!({ "selector": "#a", "value": "it's\n\u{2028}" }));
        r.push("type", json!({ "text": "x" }));
        r.push("click", json!({ "x": 1, "y": 2 }));
        r.push("evaluate", json!({ "expression": "1+1" }));
        r.push("press", json!({ "key": "Enter" }));
        r.push("extract", json!({ "schema": { "t": "h1" } }));
        let o = go(&r.to_script(), 5000).await.unwrap();
        assert_eq!(o.value, json!({ "op": "extract", "args": { "schema": { "t": "h1" } } }));
        assert_eq!(o.console.len(), 1);
    }
    #[tokio::test]
    async fn recorded_pages_waits_and_notes_replay() {
        let mut r = crate::Recorder::default();
        r.push_on(7, "goto", json!({ "url": "http://a" }));
        r.push_on(9, "waitForFunction", json!({ "expression": "x", "timeout": 5 }));
        r.push_on(9, "waitForLoadState", json!({ "state": "load" }));
        r.push_on(9, "waitForTimeout", json!({ "ms": 1 }));
        r.push_on(9, "setCookie", json!({ "name": "a", "value": "b" }));
        r.push_on(9, "title", json!({}));
        r.note("not recorded: run\nthrow 1");
        let s = r.to_script();
        assert!(s.contains("await page2.waitForFunction(\"x\", {\"timeout\":5});") && s.contains("await page2.setCookie({\"name\":\"a\",\"value\":\"b\"});") && s.contains("// not recorded: run throw 1\n"), "{s}");
        assert_eq!(go(&s, 5000).await.unwrap().value, "page 2");
    }
    #[tokio::test]
    async fn extraction_reads_elements() {
        let schema = json!({ "title": "h1", "items": [{ "selector": "li", "fields": { "name": "b", "link": "a@href", "id": "@id", "price": { "selector": "i", "type": "number" } } }], "none": "h9", "has": { "selector": "h1", "type": "exists" } });
        let code = crate::extract::expression(&schema).unwrap();
        let dom = "const E = (textContent, attrs = {}, kids = {}) => ({ textContent, innerHTML: textContent, getAttribute: (n) => attrs[n] ?? null,\n\
            querySelector: (s) => kids[s]?.[0] ?? null, querySelectorAll: (s) => kids[s] ?? [] });\n\
            const li = (n) => E('', { id: 'i' + n }, { b: [E(' n ' + n)], a: [E('', { href: '/' + n })], i: [E('$ 1,20' + n + '.5')] });\n\
            globalThis.URL = class { constructor(a, b) { this.href = b + a } };\n\
            globalThis.document = Object.assign(E('', {}, { h1: [E('Hello \\n World')], li: [li(1), li(2)] }), { baseURI: 'http://h' });\n";
        let o = go(&format!("{dom}return {code};"), 5000).await.unwrap();
        assert_eq!(o.value, json!({ "title": "Hello World", "none": null, "has": true, "items": [
            { "name": "n 1", "link": "http://h/1", "id": "i1", "price": 1201.5 }, { "name": "n 2", "link": "http://h/2", "id": "i2", "price": 1202.5 }] }));
    }
}
