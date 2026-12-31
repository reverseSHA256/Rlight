//! WebDriver BiDi over WebSocket, plus the classic WebDriver HTTP endpoints.
//!
//! `handle(socket, browser)` serves one connection. `router(browser)` has the HTTP side
//! (`/status`, `/session`, `/session/{id}` and the classic commands in webdriver.rs); it does no Host/Origin/token checks, so wrap it in the server's guard.
use crate::{http::Guard, header_check};
use axum::{
    Extension, Json, Router,
    extract::{Path, State, WebSocketUpgrade, ws::{Message, WebSocket}},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, delete, get},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use futures::{SinkExt, StreamExt};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use rl_engine::{Browser, Context, ContextOptions, Cookie, DialogRule, FrameInfo, FrameStep, InterceptAction, MAIN_WORLD, NavOptions, Page, PageEvent, PageOptions, RuntimeCmd, Viewport, WaitUntil};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{broadcast::error::{RecvError, TryRecvError}, mpsc};

#[path = "webdriver.rs"]
mod webdriver;

/// (kind, value, maxDepth, whole text, ignore case, at most, start nodes) -> nodes. For innerText the innermost elements that hold the text.
const LOCATE: &str = "function(kind, value, depth, full, icase, max, from) {
  const out = new Set();
  if (!from.length) from = [document];
  if (kind === 'xpath') {
    for (const n of from) { const r = document.evaluate(value, n, null, 7, null); for (let i = 0; i < r.snapshotLength; i++) out.add(r.snapshotItem(i)); }
    return [...out].slice(0, max);
  }
  const norm = s => icase ? s.toUpperCase() : s, want = norm(value);
  const find = (n, left) => {
    if (n.nodeType === 9 || n.nodeType === 11) return [...n.children].flatMap(c => find(c, left));
    if (!(n instanceof HTMLElement)) return [];
    const t = norm(n.innerText);
    if (!t.includes(want)) return [];
    const l = left === 0 ? [] : [...n.children].flatMap(c => find(c, left === null ? null : left - 1));
    return l.length ? l : !full || t === want ? [n] : [];
  };
  for (const n of from) for (const x of find(n, depth)) out.add(x);
  return [...out].slice(0, max);
}";
const WRAP: &str = include_str!("bidi.js");
/// Sessions whose prompts wait for the client in the default context: the last one to end sets that back.
static ASKING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const BINDING: &str = "__rlight_bidi_channel";
const EVENTS: &[&str] = &[
    "browsingContext.contextCreated", "browsingContext.contextDestroyed", "browsingContext.navigationStarted", "browsingContext.navigationCommitted",
    "browsingContext.navigationFailed", "browsingContext.fragmentNavigated", "browsingContext.historyUpdated", "browsingContext.domContentLoaded",
    "browsingContext.load", "browsingContext.userPromptOpened", "browsingContext.userPromptClosed",
    "network.beforeRequestSent", "network.authRequired", "network.responseStarted", "network.responseCompleted", "network.fetchError",
    "script.realmCreated", "script.realmDestroyed", "script.message", "log.entryAdded",
];
/// Valid in the spec, but this server never sends them.
const SILENT_EVENTS: &[&str] = &["browsingContext.navigationAborted", "browsingContext.downloadWillBegin", "browsingContext.downloadEnd", "input.fileDialogOpened"];
const KNOWN_UNSUPPORTED: &[&str] = &[
    "browser.setClientWindowState", "browser.setDownloadBehavior",
    "webExtension.install", "webExtension.uninstall", "emulation.setGeolocationOverride",
    "emulation.setScreenOrientationOverride", "emulation.setScreenSettingsOverride", "emulation.setNetworkConditions", "emulation.setScriptingEnabled",
    "emulation.setForcedColorsModeThemeOverride", "emulation.setTouchOverride", "emulation.setScrollbarTypeOverride",
];

#[derive(Debug)]
struct E(&'static str, String);
type Res<T> = Result<T, E>;
impl From<anyhow::Error> for E { fn from(e: anyhow::Error) -> Self { E("unknown error", format!("{e:#}")) } }
fn bad<T>(m: impl Into<String>) -> Res<T> { Err(E("invalid argument", m.into())) }
fn unsupported<T>(m: impl Into<String>) -> Res<T> { Err(E("unsupported operation", m.into())) }

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: AtomicU64 = AtomicU64::new(1);
    let mut r = [0u64; 2];
    for x in &mut r { let mut h = std::hash::RandomState::new().build_hasher(); h.write_u64(N.fetch_add(1, Ordering::Relaxed)); h.write_u64(now()); *x = h.finish(); }
    let [a, b] = r;
    format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xfff, 0x8000 | ((b >> 48) & 0x3fff), b & 0xffff_ffff_ffff)
}
fn need_str<'a>(p: &'a Value, k: &str) -> Res<&'a str> { p[k].as_str().ok_or_else(|| E("invalid argument", format!("\"{k}\" must be a string"))) }
fn opt_str<'a>(p: &'a Value, k: &str) -> Res<Option<&'a str>> { match &p[k] { Value::Null => Ok(None), Value::String(s) => Ok(Some(s)), _ => bad(format!("\"{k}\" must be a string")) } }
fn strings(p: &Value, k: &str) -> Res<Vec<String>> {
    match &p[k] {
        Value::Null => Ok(vec![]),
        Value::Array(a) => a.iter().map(|v| v.as_str().map(String::from).ok_or_else(|| E("invalid argument", format!("\"{k}\" must hold strings")))).collect(),
        _ => bad(format!("\"{k}\" must be an array")),
    }
}

struct Ctx {
    /// Page events the client was told of, see `caught_up`
    told_to: tokio::sync::watch::Sender<u64>,
    id: String,
    user: String,
    page: Page,
    opener: Option<String>,
    st: Mutex<CtxState>,
}
#[derive(Default)]
struct CtxState {
    url: String,
    loader: u64,
    /// Those of child frames have the number of the document in the upper 16 bits, as in the engine
    realms: HashSet<u32>,
    /// Child frames as the events told of them
    frames: HashMap<u32, FrameInfo>, /// How often each of them went somewhere
    frame_navs: HashMap<u32, u64>,
    reqs: HashMap<u64, Req>,
    logs: VecDeque<Value>,
    init: HashMap<String, u64>, // preload script -> engine id
    binding: bool,
    input: Input,
    /// A reload with ignoreCache is on its way
    fresh: bool, extra: Extra,
}
#[derive(Default)]
struct Input { x: f64, y: f64, buttons: Vec<i32>, keys: Vec<String> }
#[derive(Default, Clone)]
struct Req { data: Value, body: Option<String>, nav: Value, announced: bool, /** waits for the client in this phase */ paused: Option<&'static str>, response: Value, /** responseStarted was sent */ started: bool, /** authRequired was sent */ asked: bool,
    /// All headers it goes out with, and the ones the page or the client gave
    sent: Vec<(String, String)>, own: Vec<(String, String)>, /// Redirects the engine told of and the clients do not know yet; how many they know
    hops: Vec<(String, u16)>, redirects: u64, /// Data collectors that keep something of it: (collector, what)
    kept: Vec<(String, String)> }
impl Req {
    /// Times are milliseconds since `timeOrigin`, when the request began. What is not known (DNS, connection) stays 0.
    fn passed(&mut self, what: &str) { let t = &mut self.data["timings"]; if let Some(from) = t["timeOrigin"].as_u64() { t[what] = json!(now().saturating_sub(from).max(1)) } }
}
#[derive(Clone)]
struct Collector { contexts: Vec<String>, users: Vec<String>, types: Vec<String>, max: u64 }
/// What was set for a user context, for tabs that open later
#[derive(Clone, Default)]
struct Rules { agent: Option<String>, zone: Option<String>, locale: Option<String>, viewport: Option<Value>, dpr: Option<Value>, extra: Option<Extra> }

struct Sub { id: String, events: HashSet<String>, contexts: Vec<String>, users: Vec<String> }
struct Intercept { phases: Vec<String>, patterns: Vec<Value>, contexts: Vec<String> }
/// Headers for every request
#[derive(Default, Clone)]
struct Extra { headers: Vec<(String, String)>, no_cache: bool }
#[derive(Clone)]
struct Preload { source: String, world: u32, contexts: Vec<String>, users: Vec<String>, channel: bool }
#[derive(Default)]
struct Inner {
    active: bool,
    /// Who answers alert, confirm, prompt and beforeunload
    prompts: [Option<DialogRule>; 4],
    subs: Vec<Sub>,
    ctxs: BTreeMap<u64, Arc<Ctx>>,
    users: BTreeMap<String, Context>,
    /// From the capability "proxy": the address, and the context whose requests take that way
    proxy: Option<String>, home: Option<Context>,
    worlds: HashMap<String, u32>,
    preload: BTreeMap<String, Preload>,
    intercepts: BTreeMap<String, Intercept>,
    /// Counted in `ASKING`
    asking: bool, /// unhandledPromptBehavior of user contexts that have their own
    user_prompts: HashMap<String, [Option<DialogRule>; 4]>, collectors: BTreeMap<String, Collector>, rules: HashMap<String, Rules>,
    extra: Extra, // for new contexts
    out: Option<mpsc::UnboundedSender<String>>,
    classic: webdriver::State,
}
/// One BiDi session. `browser` is None only in tests.
struct Session { id: String, browser: Option<Browser>, inner: Mutex<Inner> }

/// Serves one BiDi connection; the client starts with `session.new`. Pages of the session close with it.
pub async fn handle(socket: WebSocket, browser: Browser) {
    let s = Session::new(Some(browser));
    run(socket, s.clone()).await;
    s.end().await;
}
async fn run(socket: WebSocket, s: Arc<Session>) {
    let (mut tx, mut rx) = socket.split();
    let (out, mut queue) = mpsc::unbounded_channel::<String>();
    s.inner.lock().unwrap().out = Some(out.clone());
    let writer = tokio::spawn(async move {
        while let Some(m) = queue.recv().await { if tx.send(Message::Text(m.into())).await.is_err() { return; } }
        let _ = tx.close().await;
    });
    while let Some(Ok(m)) = rx.next().await {
        match m {
            Message::Text(t) => s.on_message(t.as_str(), &out).await,
            Message::Binary(_) => { let _ = out.send(error(Value::Null, &E("invalid argument", "binary messages are not allowed".into())).to_string()); }
            Message::Close(_) => break,
            _ => {}
        }
        if writer.is_finished() { break; }
    }
    s.inner.lock().unwrap().out = None;
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
}
fn error(id: Value, e: &E) -> Value { json!({ "type": "error", "id": id, "error": e.0, "message": e.1 }) }

impl Session {
    fn new(browser: Option<Browser>) -> Arc<Self> { Arc::new(Session { id: new_id(), browser, inner: Mutex::default() }) }
    fn browser(&self) -> Res<&Browser> { self.browser.as_ref().ok_or_else(|| E("unknown error", "no browser".into())) }

    async fn on_message(self: &Arc<Self>, text: &str, out: &mpsc::UnboundedSender<String>) {
        let msg: Value = match serde_json::from_str(text) { Ok(v) => v, Err(e) => { let _ = out.send(error(Value::Null, &E("invalid argument", format!("not JSON: {e}"))).to_string()); return; } };
        let id = msg["id"].clone();
        let (Some(_), Some(method), true) = (id.as_u64(), msg["method"].as_str().map(String::from), msg["params"].is_object()) else {
            let id = if id.is_u64() { id } else { Value::Null };
            let _ = out.send(error(id, &E("invalid argument", "a command needs an integer id, a method and a params object".into())).to_string());
            return;
        };
        let (s, out) = (self.clone(), out.clone());
        let quick = ["session.", "storage.", "browser."].iter().any(|p| method.starts_with(p));
        let job = async move {
            let r = s.dispatch(&method, &msg["params"]).await;
            let _ = out.send(match r { Ok(v) => json!({ "type": "success", "id": id, "result": v }), Err(e) => error(id, &e) }.to_string());
        };
        // Long commands must not hold up the next one
        if quick { job.await } else { tokio::spawn(job); }
    }

    async fn dispatch(self: &Arc<Self>, method: &str, p: &Value) -> Res<Value> {
        let active = self.inner.lock().unwrap().active;
        match method {
            "session.status" => return Ok(json!({ "ready": !active, "message": if active { "a session is active on this connection" } else { "ready" } })),
            "session.new" => {
                if active { return Err(E("session not created", "this connection already has a session".into())); }
                let caps = self.start(&p["capabilities"]).await?;
                return Ok(json!({ "sessionId": self.id, "capabilities": caps }));
            }
            _ => {}
        }
        if KNOWN_UNSUPPORTED.contains(&method) { return unsupported(format!("{method} is not supported")); }
        if !active { return Err(E("invalid session id", "no session; send session.new first".into())); }
        match method {
            "session.end" => { self.end().await; Ok(json!({})) }
            "session.subscribe" => self.subscribe(p),
            "session.unsubscribe" => self.unsubscribe(p),

            "browser.close" => { self.end().await; Ok(json!({})) }
            "browser.getUserContexts" => {
                let i = self.inner.lock().unwrap();
                Ok(json!({ "userContexts": std::iter::once("default").chain(i.users.keys().map(|k| &**k)).map(|k| json!({ "userContext": k })).collect::<Vec<_>>() }))
            }
            "browser.createUserContext" => {
                if p["acceptInsecureCerts"] == true { return unsupported("acceptInsecureCerts per user context is not supported"); }
                let proxy = self.proxy(&p["proxy"])?.or_else(|| self.inner.lock().unwrap().proxy.clone());
                let c = self.browser()?.new_context(ContextOptions { proxy, ..Default::default() })?;
                let id = new_id(); let own = if p["unhandledPromptBehavior"].is_null() { None } else { Some(prompt_rules(&p["unhandledPromptBehavior"])?) };
                if asks(&own.unwrap_or(self.inner.lock().unwrap().prompts)) { c.answers_dialogs(true); }
                if let Some(r) = own { self.inner.lock().unwrap().user_prompts.insert(id.clone(), r); }
                self.inner.lock().unwrap().users.insert(id.clone(), c);
                Ok(json!({ "userContext": id }))
            }
            "browser.removeUserContext" => {
                let id = need_str(p, "userContext")?;
                if id == "default" { return bad("the default user context cannot be removed"); }
                let ctxs = {
                    let mut i = self.inner.lock().unwrap();
                    if i.users.remove(id).is_none() { return Err(E("no such user context", id.into())); }
                    i.ctxs.values().filter(|c| c.user == id).cloned().collect::<Vec<_>>()
                };
                for c in ctxs { self.close_ctx(&c).await; }
                Ok(json!({}))
            }
            "browser.getClientWindows" => {
                let v = self.first_viewport();
                Ok(json!({ "clientWindows": [{ "clientWindow": "window-1", "active": true, "state": "normal", "x": 0, "y": 0, "width": v.width, "height": v.height }] }))
            }

            "browsingContext.create" => {
                match need_str(p, "type")? { "tab" | "window" => {} t => return bad(format!("unknown type {t}")) }
                let user = match opt_str(p, "referenceContext")? { Some(r) => self.ctx(r)?.user.clone(), None => opt_str(p, "userContext")?.unwrap_or("default").to_string() };
                Ok(json!({ "context": self.create(&user, None).await?.id }))
            }
            "browsingContext.close" => { let c = self.ctx_of(p)?; if p["promptUnload"] != true || c.page.try_close().await.unwrap_or(true) { self.close_ctx(&c).await; } Ok(json!({})) }
            "browsingContext.activate" => {
                let c = self.ctx_of(p)?; let all: Vec<_> = self.inner.lock().unwrap().ctxs.values().cloned().collect();
                for o in all { o.page.set_emulation(if o.id == c.id { Value::Null } else { json!({ "focus": false }) }).await?; }
                Ok(json!({}))
            }
            "browsingContext.getTree" => {
                let root = opt_str(p, "root")?;
                let depth = match p.get("maxDepth") {
                    None => u64::MAX,
                    Some(v) => v.as_u64().ok_or_else(|| E("invalid argument", "maxDepth must be an unsigned integer".into()))?,
                };
                let list: Vec<_> = self.inner.lock().unwrap().ctxs.values().cloned().collect();
                let mut contexts = vec![];
                for c in list {
                    if root.is_some_and(|r| r != c.id && !r.starts_with(&format!("{}:frame:", c.id))) { continue; }
                    let frames = c.page.frames().await?;
                    if let Some(f) = frames.iter().find(|f| root.map_or(f.parent.is_none(), |r| r == c.frame_id(f))) {
                        let mut info = c.tree(&frames, f, depth);
                        info["parent"] = json!(frames.iter().find(|p| Some(p.id) == f.parent).map(|p| c.frame_id(p)));
                        contexts.push(info);
                    }
                }
                if root.is_some() && contexts.is_empty() { return Err(E("no such frame", "unknown browsing context".into())); }
                Ok(json!({ "contexts": contexts }))
            }
            "browsingContext.navigate" => { let c = self.ctx_of(p)?; let u = need_str(p, "url")?.to_string(); self.navigate(c, Some(u), &p["wait"]).await }
            "browsingContext.reload" => { let c = self.ctx_of(p)?; if p["ignoreCache"] == true { c.st.lock().unwrap().fresh = true; c.send_extra().await?; } self.navigate(c, None, &p["wait"]).await }
            "browsingContext.traverseHistory" => {
                let c = self.ctx_of(p)?;
                let Some(d) = p["delta"].as_i64() else { return bad("\"delta\" must be an integer") };
                if !c.page.can_go(d).await? { return Err(E("no such history entry", format!("cannot move by {d}"))); }
                for _ in 0..d.unsigned_abs() {
                    let o = nav_options(WaitUntil::Commit);
                    let r = if d < 0 { c.page.go_back(o).await? } else { c.page.go_forward(o).await? };
                    if r.is_none() { return Err(E("no such history entry", format!("cannot move by {d}"))); }
                }
                Ok(json!({}))
            }
            "browsingContext.setViewport" => self.set_viewport(p).await,
            "browsingContext.handleUserPrompt" => {
                let c = self.ctx_of(p)?;
                let accept = match &p["accept"] { Value::Null => true, Value::Bool(b) => *b, _ => return bad("\"accept\" must be a boolean") };
                let text = opt_str(p, "userText")?.map(String::from);
                if c.page.answer_dialog(accept, text) { Ok(json!({})) } else { Err(E("no such alert", "no user prompt is open".into())) }
            }
            "browsingContext.captureScreenshot" => self.screenshot(p).await,
            "browsingContext.print" => self.print(p).await,
            "browsingContext.locateNodes" => self.locate(p).await,

            "script.evaluate" => {
                let (c, world) = self.target(&p["target"])?;
                let expression = need_str(p, "expression")?.to_string();
                let Some(await_promise) = p["awaitPromise"].as_bool() else { return bad("\"awaitPromise\" must be a boolean") };
                let r = c.page.runtime(RuntimeCmd::Evaluate { expression, return_by_value: false, await_promise, world }).await?;
                self.script_result(&c, world, r, p).await
            }
            "script.callFunction" => self.call_function(p).await,
            "script.disown" => {
                let (c, _) = self.target(&p["target"])?;
                if !p["handles"].is_array() { return bad("\"handles\" must be an array"); }
                for h in strings(p, "handles")? { let _ = c.page.runtime(RuntimeCmd::ReleaseObject { object_id: h }).await; }
                Ok(json!({}))
            }
            "script.getRealms" => {
                let (at, frame) = match opt_str(p, "context")? { Some(r) => { let (c, f) = self.place(r)?; (Some(c), Some(f.map_or(0, |f| f.base >> 24))) } None => (None, None) };
                let list: Vec<_> = match at { Some(c) => vec![c], None => self.inner.lock().unwrap().ctxs.values().cloned().collect() };
                if let Some(t) = opt_str(p, "type")? { if t != "window" { return Ok(json!({ "realms": [] })); } }
                Ok(json!({ "realms": list.iter().flat_map(|c| {
                    let mut w: Vec<u32> = c.st.lock().unwrap().realms.iter().copied().collect();
                    if !w.contains(&MAIN_WORLD) { w.push(MAIN_WORLD); } w.retain(|w| frame.is_none_or(|f| w >> 16 == f));
                    w.sort();
                    w.into_iter().map(|w| self.realm_info(c, w)).collect::<Vec<_>>()
                }).collect::<Vec<_>>() }))
            }
            "script.addPreloadScript" => self.add_preload(p).await,
            "script.removePreloadScript" => {
                let id = need_str(p, "script")?;
                let ctxs: Vec<_> = {
                    let mut i = self.inner.lock().unwrap();
                    if i.preload.remove(id).is_none() { return Err(E("no such script", id.into())); }
                    i.ctxs.values().cloned().collect()
                };
                for c in ctxs { let n = c.st.lock().unwrap().init.remove(id); if let Some(n) = n { c.page.remove_init_script(n).await?; } }
                Ok(json!({}))
            }

            "input.performActions" => { let c = self.ctx_of(p)?; self.perform(&c, &p["actions"]).await }
            "input.releaseActions" => {
                let c = self.ctx_of(p)?;
                let (x, y, buttons, keys) = { let mut s = c.st.lock().unwrap(); (s.input.x, s.input.y, std::mem::take(&mut s.input.buttons), std::mem::take(&mut s.input.keys)) };
                for k in keys.iter().rev() { let (key, code, _) = key_info(k); c.page.dispatch_key("keyup", &key, &code, None, 0).await?; }
                for b in buttons.into_iter().rev() { c.page.dispatch_mouse("mouseup", x, y, b).await?; }
                Ok(json!({}))
            }

            "input.setFiles" => {
                let c = self.ctx_of(p)?;
                let n = c.node(need_str(&p["element"], "sharedId")?).map_err(|e| E("no such element", e.1))?;
                if !p["files"].is_array() { return bad("\"files\" must be an array"); }
                self.choose_files(&c, n, &strings(p, "files")?).await?;
                Ok(json!({}))
            }

            "network.addIntercept" => {
                let phases = strings(p, "phases")?;
                if phases.is_empty() { return bad("\"phases\" must not be empty"); }
                if let Some(x) = phases.iter().find(|x| !PHASES.contains(&&***x)) { return bad(format!("unknown phase {x}")); }
                let patterns = match &p["urlPatterns"] { Value::Null => vec![], Value::Array(l) => l.clone(), _ => return bad("\"urlPatterns\" must be an array") };
                for x in &patterns { check_pattern(x)?; }
                let contexts = strings(p, "contexts")?;
                for c in &contexts { self.ctx(c)?; }
                let id = new_id();
                self.inner.lock().unwrap().intercepts.insert(id.clone(), Intercept { phases, patterns, contexts });
                self.sync_intercepts().await?;
                Ok(json!({ "intercept": id }))
            }
            "network.removeIntercept" => {
                let id = need_str(p, "intercept")?;
                if self.inner.lock().unwrap().intercepts.remove(id).is_none() { return Err(E("no such intercept", id.into())); }
                self.sync_intercepts().await?;
                Ok(json!({}))
            }
            "network.continueRequest" => {
                let r = self.blocked(p, &[REQUEST])?;
                let mut headers = headers_in(p)?;
                if opt_str(p, "url")?.is_some_and(|u| url::Url::parse(u).is_err()) { return bad("bad \"url\""); }
                if opt_str(p, "method")?.is_some_and(|m| !header_check::token(m)) { return bad("bad \"method\""); }
                if let Some(c) = cookies_in(p, |n, v, _| format!("{n}={v}"))? {
                    let h = headers.get_or_insert_with(|| r.2.own.clone());
                    h.retain(|h| !h.0.eq_ignore_ascii_case("cookie"));
                    if !c.is_empty() { h.push(("Cookie".into(), c.join("; "))); }
                }
                self.resolve(r, InterceptAction::Continue { url: opt_str(p, "url")?.map(String::from), method: opt_str(p, "method")?.map(String::from), headers, body: bytes_in(&p["body"])? })
            }
            "network.failRequest" => self.resolve(self.blocked(p, &[REQUEST, RESPONSE])?, InterceptAction::Fail { reason: "Failed".into() }),
            "network.continueResponse" => {
                let r = self.blocked(p, &[RESPONSE, AUTH])?;
                if !p["credentials"].is_null() { let a = sign_in(&r.2, &p["credentials"])?; return self.resolve(r, a); }
                let a = InterceptAction::Head { status: status_in(p)?, status_text: opt_str(p, "reasonPhrase")?.map(String::from), headers: response_headers(p, &r.2)? };
                self.resolve(r, a)
            }
            "network.continueWithAuth" => {
                let r = self.blocked(p, &[AUTH])?;
                let a = match need_str(p, "action")? {
                    "provideCredentials" => sign_in(&r.2, &p["credentials"])?,
                    "default" | "cancel" => InterceptAction::Continue { url: None, method: None, headers: None, body: None },
                    a => return bad(format!("unknown action {a}")),
                };
                self.resolve(r, a)
            }
            "network.provideResponse" => {
                let r = self.blocked(p, &[REQUEST, RESPONSE, AUTH])?;
                let (status, headers, text) = (status_in(p)?, response_headers(p, &r.2)?, opt_str(p, "reasonPhrase")?.map(String::from));
                let a = match bytes_in(&p["body"])? {
                    // Without a body the one of the server stays
                    None if r.2.paused != Some(REQUEST) => InterceptAction::Head { status, status_text: text, headers },
                    body => {
                        let was = &r.2.response;
                        InterceptAction::Fulfill { status: status.or(was["status"].as_u64().map(|s| s as u16)).unwrap_or(200), status_text: text.unwrap_or_default(), body: body.unwrap_or_default(),
                            headers: match headers { Some(h) => h, None => headers_in(was)?.unwrap_or_default() } }
                    }
                };
                self.resolve(r, a)
            }
            "network.setExtraHeaders" => {
                let Some(h) = headers_in(p)? else { return bad("\"headers\" must be an array") };
                self.extra(p, |x| x.headers = h.clone()).await
            }
            "network.setCacheBehavior" => {
                let off = match need_str(p, "cacheBehavior")? { "default" => false, "bypass" => true, b => return bad(format!("unknown cacheBehavior {b}")) };
                self.extra(p, |x| x.no_cache = off).await
            }
            "network.addDataCollector" => {
                let (contexts, users) = (strings(p, "contexts")?, strings(p, "userContexts")?); for c in &contexts { self.ctx(c)?; } for u in &users { self.user(u)?; }
                // both may be left out in Chrome: then everything is kept
                let types = if p["dataTypes"].is_null() { vec!["request".into(), "response".into()] } else { strings(p, "dataTypes")? };
                if types.is_empty() || types.iter().any(|t| t != "request" && t != "response") { return bad("\"dataTypes\" must hold request or response"); }
                let max = match &p["maxEncodedDataSize"] { Value::Null => u64::MAX, v => v.as_u64().filter(|n| *n > 0).ok_or_else(|| E("invalid argument", "maxEncodedDataSize must be at least 1".into()))? };
                let id = new_id(); self.inner.lock().unwrap().collectors.insert(id.clone(), Collector { contexts, users, types, max }); Ok(json!({ "collector": id }))
            }
            "network.removeDataCollector" => {
                let id = need_str(p, "collector")?;
                if self.inner.lock().unwrap().collectors.remove(id).is_none() { return Err(E("no such network collector", id.into())); }
                for c in self.inner.lock().unwrap().ctxs.values() { for r in c.st.lock().unwrap().reqs.values_mut() { r.kept.retain(|k| k.0 != id); } }
                Ok(json!({}))
            }
            "network.disownData" => {
                // An unknown request comes first, before the collector and the data
                need_str(p, "collector")?; self.request(p)?;
                let (c, id, what, _) = self.kept(p)?; let by = need_str(p, "collector")?;
                if let Some(r) = c.st.lock().unwrap().reqs.get_mut(&id) { r.kept.retain(|k| (&*k.0, &k.1) != (by, &what)); }
                Ok(json!({}))
            }
            "network.getData" => {
                let (c, id, what, max) = self.kept(p)?; let gone = |n: usize| if n as u64 > max { Err(E("no such network data", format!("{n} bytes are more than the collector keeps"))) } else { Ok(()) };
                if p["disown"] == true { let by = need_str(p, "collector")?; if let Some(r) = c.st.lock().unwrap().reqs.get_mut(&id) { r.kept.retain(|k| (&*k.0, &k.1) != (by, &what)); } }
                if what == "request" {
                    let body = c.st.lock().unwrap().reqs.get(&id).and_then(|r| r.body.clone()); gone(body.as_ref().map_or(0, |b| b.len()))?;
                    return match body { Some(b) => Ok(json!({ "bytes": { "type": "string", "value": b } })), None => Err(E("no such network data", "the request has no body".into())) };
                }
                let b = c.page.response_body(id).await.map_err(|e| E("no such network data", format!("{e:#}")))?; gone(b.len())?;
                Ok(json!({ "bytes": match std::str::from_utf8(&b) { Ok(t) => json!({ "type": "string", "value": t }), Err(_) => json!({ "type": "base64", "value": B64.encode(&b) }) } }))
            }
            "emulation.setUserAgentOverride" => {
                let ua = opt_str(p, "userAgent")?.unwrap_or("");
                for c in self.scope(p)? { c.page.set_user_agent(ua).await?; } self.remember(p, |r| r.agent = Some(ua.into()).filter(|u: &String| !u.is_empty()))?;
                Ok(json!({}))
            }
            "emulation.setTimezoneOverride" => {
                let z = opt_str(p, "timezone")?;
                for c in self.scope(p)? { c.page.set_timezone(z).await.map_err(|e| E("invalid argument", format!("{e:#}")))?; } self.remember(p, |r| r.zone = z.map(String::from))?;
                Ok(json!({}))
            }
            "emulation.setLocaleOverride" => {
                let l = opt_str(p, "locale")?;
                for c in self.scope(p)? { c.page.set_locale(l).await.map_err(|e| E("invalid argument", format!("{e:#}")))?; } self.remember(p, |r| r.locale = l.map(String::from))?;
                Ok(json!({}))
            }

            "storage.getCookies" => {
                let (user, jar) = self.partition(p)?; check_filter(p)?;
                let list: Vec<_> = jar.cookies().iter().filter(|c| cookie_matches(c, &p["filter"])).map(cookie_out).collect();
                Ok(json!({ "cookies": list, "partitionKey": { "userContext": user } }))
            }
            "storage.setCookie" => {
                let (user, jar) = self.partition(p)?;
                jar.set_cookie(cookie_in(&p["cookie"])?).map_err(|e| E("unable to set cookie", e.to_string()))?;
                Ok(json!({ "partitionKey": { "userContext": user } }))
            }
            "storage.deleteCookies" => {
                let (user, jar) = self.partition(p)?; check_filter(p)?;
                for c in jar.cookies().iter().filter(|c| cookie_matches(c, &p["filter"])) { jar.delete_cookie(&c.name, Some(&c.domain), Some(&c.path)); }
                Ok(json!({ "partitionKey": { "userContext": user } }))
            }
            _ => Err(E("unknown command", method.into())),
        }
    }

    // ---- session ----
    async fn start(self: &Arc<Self>, caps: &Value) -> Res<Value> {
        let want = |k: &str| caps["alwaysMatch"].get(k).or_else(|| caps["firstMatch"].as_array().and_then(|a| a.iter().find_map(|m| m.get(k)))).cloned().unwrap_or(Value::Null);
        let insecure = self.browser.as_ref().is_some_and(|b| b.config().insecure_tls);
        if want("acceptInsecureCerts") == true && !insecure { return Err(E("session not created", "acceptInsecureCerts needs the server to be started with TLS checks off".into())); }
        let behavior = match want("unhandledPromptBehavior") { Value::Null => json!({ "default": "dismiss and notify" }), Value::String(s) => json!({ "default": s }), v => v };
        let mut prompts = prompt_rules(&behavior)?;
        if self.inner.lock().unwrap().classic.on {
            let quiet = |k: &str| behavior[k].as_str().or(behavior["default"].as_str()).is_some_and(|s| matches!(s, "accept" | "dismiss"));
            let mut i = self.inner.lock().unwrap(); for (n, k) in ["alert", "confirm", "prompt", "beforeUnload"].iter().enumerate() { i.classic.prompts[n] = (prompts[n], !quiet(k)); if n < 3 { prompts[n] = Some(DialogRule::Ask); } }
        }
        let given = want("proxy"); let proxy = self.proxy(&given).map_err(|e| if e.0 == "unsupported operation" { E("session not created", e.1) } else { e })?;
        let home = match &proxy { Some(_) => Some(self.browser()?.new_context(ContextOptions { proxy: proxy.clone(), ..Default::default() })?), None => None };
        { let mut i = self.inner.lock().unwrap(); i.active = true; i.prompts = prompts; i.proxy = proxy; i.home = home; }
        if asks(&prompts) && self.browser.is_some() { self.home()?.answers_dialogs(true); let mut i = self.inner.lock().unwrap(); if i.home.is_none() { i.asking = true; ASKING.fetch_add(1, std::sync::atomic::Ordering::SeqCst); } }
        if self.browser.is_some() { if let Err(e) = self.create("default", None).await { self.inner.lock().unwrap().active = false; return Err(E("session not created", e.1)); } }
        let ua = self.browser.as_ref().and_then(|b| b.config().user_agent.clone()).unwrap_or_default();
        Ok(json!({ "acceptInsecureCerts": insecure, "proxy": if given.is_null() { json!({}) } else { given }, "browserName": "rlight", "browserVersion": env!("CARGO_PKG_VERSION"), "platformName": std::env::consts::OS,
            "setWindowRect": false, "userAgent": ua, "unhandledPromptBehavior": behavior }))
    }
    async fn end(&self) {
        let ctxs = { let mut i = self.inner.lock().unwrap(); let out = i.out.take(); let old = std::mem::take(&mut *i); i.out = out; if let (true, Some(b)) = (old.asking && ASKING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1, &self.browser) { b.default_context().answers_dialogs(false); } old.ctxs };
        for c in ctxs.values() { c.page.leave(); }
        for c in ctxs.into_values() { let _ = c.page.close().await; }
    }
    fn subscribe(&self, p: &Value) -> Res<Value> {
        let events = expand_events(&strings(p, "events")?)?;
        if events.is_empty() { return bad("\"events\" must not be empty"); }
        let (contexts, users) = (strings(p, "contexts")?, strings(p, "userContexts")?);
        if !contexts.is_empty() && !users.is_empty() { return bad("use contexts or userContexts, not both"); }
        for c in &contexts { self.ctx(c)?; }
        for u in &users { self.user(u)?; }
        let id = new_id();
        let ctxs: Vec<_> = { let mut i = self.inner.lock().unwrap(); i.subs.push(Sub { id: id.clone(), events: events.clone(), contexts, users }); i.ctxs.values().cloned().collect() };
        for c in ctxs {
            if events.contains("browsingContext.contextCreated") { self.emit("browsingContext.contextCreated", &c, c.info()); let mut l: Vec<_> = c.st.lock().unwrap().frames.values().cloned().collect(); l.sort_by_key(|f| f.id); for f in l { self.emit("browsingContext.contextCreated", &c, c.child_info(&f)); } }
            if events.contains("log.entryAdded") {
                let logs = std::mem::take(&mut c.st.lock().unwrap().logs);
                for l in logs { self.emit("log.entryAdded", &c, l); }
            }
        }
        Ok(json!({ "subscription": id }))
    }
    fn unsubscribe(&self, p: &Value) -> Res<Value> {
        let ids = strings(p, "subscriptions")?;
        let mut i = self.inner.lock().unwrap();
        if !ids.is_empty() {
            if let Some(x) = ids.iter().find(|x| !i.subs.iter().any(|s| s.id == **x)) { return bad(format!("no subscription {x}")); }
            i.subs.retain(|s| !ids.contains(&s.id));
            return Ok(json!({}));
        }
        let events = expand_events(&strings(p, "events")?)?;
        if events.is_empty() { return bad("give subscriptions or events"); }
        let contexts = strings(p, "contexts")?;
        if !contexts.is_empty() { return drop_events(&mut i.subs, &events, &contexts).map(|()| json!({})); }
        if let Some(e) = events.iter().find(|e| !i.subs.iter().any(|s| s.contexts.is_empty() && s.users.is_empty() && s.events.contains(*e))) { return bad(format!("not subscribed to {e}")); }
        for s in i.subs.iter_mut().filter(|s| s.contexts.is_empty() && s.users.is_empty()) { s.events.retain(|e| !events.contains(e)); }
        i.subs.retain(|s| !s.events.is_empty());
        Ok(json!({}))
    }
    fn emit(&self, method: &str, c: &Ctx, params: Value) -> bool { self.emit_to(method, &c.id, &c.user, params) }
    fn emit_to(&self, method: &str, ctx: &str, user: &str, params: Value) -> bool {
        let i = self.inner.lock().unwrap();
        let hit = i.subs.iter().any(|s| s.events.contains(method) && (s.contexts.is_empty() || s.contexts.iter().any(|c| c == ctx)) && (s.users.is_empty() || s.users.iter().any(|u| u == user)));
        if hit { if let Some(o) = &i.out { let _ = o.send(json!({ "type": "event", "method": method, "params": params }).to_string()); } }
        hit
    }

    // ---- lookups ----
    /// The pages of the session that belong to no user context of its own: those of the server, or a place of its own when the session has a proxy.
    fn home(&self) -> Res<Context> { let own = self.inner.lock().unwrap().home.clone(); match own { Some(c) => Ok(c), None => Ok(self.browser()?.default_context()) } }
    /// A proxy configuration -> the address for the engine; None = as the server does it. What would be used in another way than asked is refused.
    fn proxy(&self, v: &Value) -> Res<Option<String>> {
        if v.is_null() { return Ok(None); }
        if !v.is_object() { return bad("\"proxy\" must be an object"); }
        let list = v["noProxy"].as_array().is_some_and(|l| !l.is_empty()) || v["noProxy"].as_str().is_some_and(|l| !l.is_empty());
        match need_str(v, "proxyType")? {
            "system" => Ok(None),
            "direct" => if self.browser.as_ref().is_some_and(|b| b.config().proxy.is_some()) { unsupported("proxy type direct is not supported on a server that was started with a proxy") } else { Ok(None) },
            "manual" => {
                if list { return unsupported("noProxy is not supported"); }
                let (http, ssl, socks) = (opt_str(v, "httpProxy")?, opt_str(v, "sslProxy")?, opt_str(v, "socksProxy")?);
                if http.is_some() && ssl.is_some() && http != ssl { return unsupported("different proxies for http and https are not supported"); }
                if (http.or(ssl).is_some() && socks.is_some()) || !v["ftpProxy"].is_null() { return unsupported("one proxy for everything is supported, not several"); }
                if socks.is_some() && !v["socksVersion"].is_null() && v["socksVersion"] != 5 { return if v["socksVersion"] == 4 { unsupported("SOCKS version 4 is not supported") } else { bad("bad socksVersion") }; }
                let at = match (http.or(ssl), socks) { (Some(h), _) => format!("http://{h}"), (None, Some(x)) => format!("socks5://{x}"), _ => return bad("manual proxy without an address") };
                if url::Url::parse(&at).ok().and_then(|u| u.host_str().map(|h| !h.is_empty())) != Some(true) { return bad(format!("bad proxy address {at}")); }
                Ok(Some(at))
            }
            t @ ("pac" | "autodetect") => unsupported(format!("proxy type {t} is not supported")),
            t => bad(format!("unknown proxy type {t}")),
        }
    }
    fn ctx(&self, id: &str) -> Res<Arc<Ctx>> { self.inner.lock().unwrap().ctxs.values().find(|c| c.id == id).cloned().ok_or_else(|| E("no such frame", format!("no browsing context {id}"))) }
    /// A context with the child frame its id names, if it names one
    fn place(&self, id: &str) -> Res<(Arc<Ctx>, Option<FrameInfo>)> {
        let Some((top, n)) = id.split_once(":frame:") else { return Ok((self.ctx(id)?, None)) };
        let none = || E("no such frame", format!("no browsing context {id}")); let c = self.ctx(top).map_err(|_| none())?;
        let f = n.parse().ok().and_then(|n: u32| c.st.lock().unwrap().frames.get(&n).cloned()).ok_or_else(none)?; Ok((c, Some(f)))
    }
    fn ctx_of(&self, p: &Value) -> Res<Arc<Ctx>> { self.ctx(need_str(p, "context")?) }
    fn user(&self, id: &str) -> Res<Context> {
        if id == "default" { return self.home(); }
        self.inner.lock().unwrap().users.get(id).cloned().ok_or_else(|| E("no such user context", id.into()))
    }
    /// Contexts named by "contexts" / "userContexts", or all.
    fn scope(&self, p: &Value) -> Res<Vec<Arc<Ctx>>> {
        let (cs, us) = (strings(p, "contexts")?, strings(p, "userContexts")?);
        for u in &us { self.user(u)?; }
        if !cs.is_empty() { return cs.iter().map(|c| self.ctx(c)).collect(); }
        Ok(self.inner.lock().unwrap().ctxs.values().filter(|c| us.is_empty() || us.contains(&c.user)).cloned().collect())
    }
    fn partition(&self, p: &Value) -> Res<(String, Context)> {
        let q = &p["partition"];
        let user = match q["type"].as_str() {
            Some("context") => self.ctx(need_str(q, "context")?)?.user.clone(),
            _ => { if !q["sourceOrigin"].is_null() { return unsupported("cookie partitions by origin are not supported"); } q["userContext"].as_str().unwrap_or("default").to_string() }
        };
        let c = self.user(&user)?;
        Ok((user, c))
    }
    fn world(&self, sandbox: Option<&str>) -> u32 {
        let Some(s) = sandbox.filter(|s| !s.is_empty()) else { return MAIN_WORLD };
        let mut i = self.inner.lock().unwrap();
        let n = i.worlds.len() as u32 + 1000;
        *i.worlds.entry(s.into()).or_insert(n)
    }
    fn target(&self, t: &Value) -> Res<(Arc<Ctx>, u32)> {
        if let Some(r) = t["realm"].as_str() {
            let none = || E("no such frame", format!("no realm {r}"));
            let mut it = r.rsplitn(3, '.');
            let (w, l, c) = (it.next(), it.next(), it.next());
            let (Some(w), Some(l), Some(c)) = (w.and_then(|x| x.parse::<u32>().ok()), l.and_then(|x| x.parse::<u64>().ok()), c) else { return Err(none()) };
            let c = self.ctx(c).map_err(|_| none())?;
            if c.st.lock().unwrap().loader != l || w >> 16 != 0 && c.child_of(w).is_none() { return Err(none()); }
            return Ok((c, w));
        }
        let (c, f) = self.place(need_str(t, "context")?)?;
        let w = self.world(opt_str(t, "sandbox")?) | f.map_or(0, |f| f.base >> 8);
        self.realm_up(&c, w);
        Ok((c, w))
    }
    /// A sandbox is an isolated JS world of the page, made on first use.
    fn realm_up(&self, c: &Ctx, w: u32) {
        let fresh = c.st.lock().unwrap().realms.insert(w);
        if fresh { let v = self.realm_info(c, w); self.emit("script.realmCreated", c, v); }
    }
    /// The document of a child frame is gone.
    fn realms_gone(&self, c: &Ctx, f: &FrameInfo) {
        if f.base == 0 { return; }
        let gone: Vec<u32> = { let mut s = c.st.lock().unwrap(); let l = s.realms.iter().copied().filter(|w| w >> 16 == f.base >> 24).collect(); s.realms.retain(|w| w >> 16 != f.base >> 24); l };
        for w in gone { self.emit("script.realmDestroyed", c, json!({ "realm": c.realm(w) })); }
    }
    fn realm_info(&self, c: &Ctx, w: u32) -> Value {
        let mut v = json!({ "realm": c.realm(w), "origin": origin(&c.st.lock().unwrap().url), "type": "window", "context": c.id });
        if let Some(f) = c.child_of(w) { v["context"] = json!(c.frame_id(&f)); v["origin"] = json!(f.origin); } let w = w & 0xffff;
        if w != MAIN_WORLD { if let Some((n, _)) = self.inner.lock().unwrap().worlds.iter().find(|x| *x.1 == w) { v["sandbox"] = json!(n); } }
        v
    }
    /// Remembers a setting for the tabs that these user contexts open later; without contexts and userContexts for all.
    fn remember(&self, p: &Value, f: impl Fn(&mut Rules)) -> Res<()> {
        if !p["contexts"].is_null() || !p["context"].is_null() { return Ok(()); }
        let us = strings(p, "userContexts")?; let mut i = self.inner.lock().unwrap();
        for u in if us.is_empty() { vec![String::new()] } else { us } { f(i.rules.entry(u).or_default()); } Ok(())
    }
    fn first_viewport(&self) -> Viewport { Viewport::default() }
    fn request(&self, p: &Value) -> Res<(Arc<Ctx>, u64)> {
        let id = need_str(p, "request")?;
        let none = || E("no such request", id.into());
        let (c, n) = id.rsplit_once('.').ok_or_else(none)?;
        let n: u64 = n.parse().map_err(|_| none())?;
        let c = self.ctx(c).map_err(|_| none())?;
        if !c.st.lock().unwrap().reqs.contains_key(&n) { return Err(none()); }
        Ok((c, n))
    }

    /// The request whose data a command names, what of it, and how much of it is kept.
    fn kept(&self, p: &Value) -> Res<(Arc<Ctx>, u64, String, u64)> {
        let (what, by) = (opt_str(p, "dataType")?.unwrap_or("response"), opt_str(p, "collector")?); if !matches!(what, "request" | "response") { return bad(format!("unknown dataType {what}")); }
        if let Some(b) = by { if !self.inner.lock().unwrap().collectors.contains_key(b) { return Err(E("no such network collector", b.into())); } }
        need_str(p, "request")?; let none = |t: &str| E("no such network data", t.into()); let (c, id) = self.request(p).map_err(|e| none(&e.1))?;
        let l: Vec<String> = c.st.lock().unwrap().reqs.get(&id).map(|r| r.kept.iter().filter(|k| k.1 == what && by.is_none_or(|b| b == k.0)).map(|k| k.0.clone()).collect()).unwrap_or_default();
        let max = { let i = self.inner.lock().unwrap(); l.iter().filter_map(|k| i.collectors.get(k)).map(|x| x.max).max() }.ok_or_else(|| none("no data collector kept it; add one before the request"))?;
        Ok((c, id, what.into(), max))
    }

    // ---- browsing contexts ----
    async fn create(self: &Arc<Self>, user: &str, opener: Option<String>) -> Res<Arc<Ctx>> {
        let page = self.user(user)?.new_page(PageOptions::default()).await?;
        let mut rx = page.events();
        let c = Arc::new(Ctx { told_to: Default::default(), id: new_id(), user: user.into(), page, opener, st: Mutex::new(CtxState { url: "about:blank".into(), ..Default::default() }) });
        let (prompts, preload) = {
            let mut i = self.inner.lock().unwrap();
            i.ctxs.insert(now() * 1000 + c.page.id() % 1000, c.clone());
            (i.user_prompts.get(user).copied().unwrap_or(i.prompts), i.preload.clone())
        };
        c.page.set_dialog_rules(prompts);
        for (id, s) in preload { if s.contexts.is_empty() && (s.users.is_empty() || s.users.contains(&c.user)) { self.install(&c, &id, &s).await?; } }
        self.sync_intercept(&c).await?;
        let rules: Vec<Rules> = { let i = self.inner.lock().unwrap(); ["", user].iter().filter_map(|k| i.rules.get(*k).cloned()).collect() };
        for r in &rules {
            if let Some(a) = &r.agent { c.page.set_user_agent(a).await?; }
            if let Some(z) = &r.zone { c.page.set_timezone(Some(z)).await?; }
            if let Some(l) = &r.locale { c.page.set_locale(Some(l)).await?; }
            let mut q = json!({ "context": c.id }); if let Some(v) = &r.viewport { q["viewport"] = v.clone(); } if let Some(v) = &r.dpr { q["devicePixelRatio"] = v.clone(); } if q.as_object().is_some_and(|q| q.len() > 1) { self.set_viewport(&q).await?; }
        }
        let x = rules.iter().rev().find_map(|r| r.extra.clone()).unwrap_or_else(|| self.inner.lock().unwrap().extra.clone());
        if x.no_cache || !x.headers.is_empty() { c.st.lock().unwrap().extra = x; c.send_extra().await?; }
        self.emit("browsingContext.contextCreated", &c, c.info());
        let (s, c2) = (Arc::downgrade(self), c.clone());
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(e) => { let Some(s) = s.upgrade() else { return }; s.on_event(&c2, &e).await; c2.told_to.send_replace(rx.position()); if matches!(*e, PageEvent::Closed) { return; } }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
        Ok(c)
    }
    fn drop_ctx(&self, c: &Arc<Ctx>) {
        let had = { let mut i = self.inner.lock().unwrap(); let n = i.ctxs.len(); i.ctxs.retain(|_, x| x.id != c.id); n != i.ctxs.len() };
        if had { self.emit("browsingContext.contextDestroyed", c, c.info()); }
    }
    async fn close_ctx(&self, c: &Arc<Ctx>) { self.drop_ctx(c); let _ = c.page.close().await; }

    async fn navigate(self: &Arc<Self>, c: Arc<Ctx>, url: Option<String>, wait: &Value) -> Res<Value> {
        if !wait.is_null() && !wait.is_string() { return bad("\"wait\" must be a string"); }
        let until = match wait.as_str() { None | Some("none") => WaitUntil::Commit, Some("interactive") => WaitUntil::DomContentLoaded, Some("complete") => WaitUntil::Load, Some(w) => return bad(format!("unknown wait {w}")) };
        let background = matches!(wait.as_str(), None | Some("none"));
        let target = match &url {
            Some(u) => { let base = c.st.lock().unwrap().url.clone(); url::Url::parse(u).or_else(|_| url::Url::parse(&base).and_then(|b| b.join(u))).map_err(|e| E("invalid argument", format!("bad URL {u}: {e}")))?.to_string() }
            None => c.st.lock().unwrap().url.clone(),
        };
        // Another place in the same document: no new page
        let (at, loader) = { let s = c.st.lock().unwrap(); (s.url.clone(), s.loader) };
        if url.is_some() && target.contains('#') && loader != 0 && cut(&at) == cut(&target) {
            c.page.runtime(RuntimeCmd::Evaluate { expression: format!("location.href = {}", json!(target)), return_by_value: true, await_promise: false, world: MAIN_WORLD }).await?;
            return Ok(json!({ "navigation": c.nav(loader), "url": target }));
        }
        let mut rx = c.page.events();
        let (c2, t2) = (c.clone(), target.clone());
        let mut job = tokio::spawn(async move { if url.is_some() { c2.page.goto(&t2, nav_options(until)).await } else { c2.page.reload(nav_options(until)).await } });
        if background {
            loop {
                tokio::select! {
                    biased;
                    e = rx.recv() => match e {
                        Ok(e) => if let PageEvent::NavigationStarted { url, loader_id } = &*e {
                            let (s, nav, url) = (self.clone(), c.nav(*loader_id), url.clone());
                            let r = json!({ "navigation": nav, "url": url });
                            tokio::spawn(async move { if !matches!(job.await, Ok(Ok(_))) { s.emit("browsingContext.navigationFailed", &c, json!({ "context": c.id, "navigation": nav, "timestamp": now(), "url": url, "userContext": c.user })); } });
                            return Ok(r);
                        },
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return Err(E("unknown error", "the page closed".into())),
                    },
                    r = &mut job => { let r = joined(r)?; return Ok(json!({ "navigation": null, "url": r.url })); }
                }
            }
        }
        let r = joined(job.await); c.caught_up().await;
        let mut nav = Value::Null;
        loop {
            match rx.try_recv() {
                Ok(e) => match &*e {
                    PageEvent::NavigationStarted { loader_id, .. } => nav = json!(c.nav(*loader_id)),
                    PageEvent::Navigated { loader_id, url } => { nav = json!(c.nav(*loader_id)); c.commit(*loader_id, url); }
                    _ => {}
                },
                Err(TryRecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
        match r {
            Ok(r) => Ok(json!({ "navigation": nav, "url": r.url })),
            Err(e) => { self.emit("browsingContext.navigationFailed", &c, json!({ "context": c.id, "navigation": nav, "timestamp": now(), "url": target, "userContext": c.user })); Err(e) }
        }
    }
    async fn set_viewport(&self, p: &Value) -> Res<Value> {
        let list = if p["context"].is_null() { if p["userContexts"].is_null() { return bad("give context or userContexts"); } self.scope(p)? } else { vec![self.ctx_of(p)?] };
        if p["context"].is_null() { if p.get("viewport").is_some_and(|v| !v.is_null()) { for k in ["width", "height"] { if !p["viewport"][k].is_u64() { return bad(format!("bad viewport {k}")); } } } self.remember(p, |r| { if let Some(v) = p.get("viewport") { r.viewport = Some(v.clone()); } if let Some(v) = p.get("devicePixelRatio") { r.dpr = Some(v.clone()); } })?; }
        let dim = |k: &str| p["viewport"][k].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n <= 10_000_000).ok_or_else(|| E("invalid argument", format!("bad viewport {k}")));
        for c in list {
            let mut v = c.page.with_view(|v| v.viewport).await?;
            let d = Viewport::default();
            match p.get("viewport") { None => {} Some(Value::Null) => (v.width, v.height) = (d.width, d.height), Some(_) => (v.width, v.height) = (dim("width")?, dim("height")?) }
            match p.get("devicePixelRatio") { None => {} Some(Value::Null) => v.device_scale_factor = d.device_scale_factor,
                Some(x) => v.device_scale_factor = x.as_f64().filter(|x| *x > 0.0).ok_or_else(|| E("invalid argument", "bad devicePixelRatio".into()))? as f32 }
            c.page.set_viewport(v).await?;
        }
        Ok(json!({}))
    }
    async fn screenshot(&self, p: &Value) -> Res<Value> {
        use rl_layout::{Clip, ImageFormat, ScreenshotOptions};
        let c = self.ctx_of(p)?;
        let full_page = match p["origin"].as_str() { None | Some("viewport") => false, Some("document") => true, Some(o) => return bad(format!("unknown origin {o}")) };
        let format = match p["format"]["type"].as_str() {
            None | Some("image/png") => ImageFormat::Png,
            Some("image/jpeg") => ImageFormat::Jpeg { quality: (p["format"]["quality"].as_f64().unwrap_or(0.8).clamp(0.0, 1.0) * 100.0) as u8 },
            Some(t) => return unsupported(format!("image format {t} is not supported")),
        };
        let clip = match p["clip"]["type"].as_str() {
            None => None,
            Some("box") => {
                let n = |k: &str| p["clip"][k].as_f64().map(|x| x as f32).ok_or_else(|| E("invalid argument", format!("bad clip {k}")));
                let (sx, sy) = if full_page { (0.0, 0.0) } else { c.page.with_view(|v| v.scroll).await? };
                Some(Clip { x: n("x")? + sx as f32, y: n("y")? + sy as f32, width: n("width")?, height: n("height")? })
            }
            Some("element") => { let [x, y, width, height] = self.rect(&c, c.node(need_str(&p["clip"]["element"], "sharedId")?)?).await?; Some(Clip { x, y, width, height }) }
            Some(t) => return bad(format!("unknown clip type {t}")),
        };
        if clip.is_some_and(|c| c.width <= 0.0 || c.height <= 0.0) { return Err(E("unable to capture screen", "the clip area is empty".into())); }
        let png = rl_layout::screenshot(&c.page, self.browser()?, ScreenshotOptions { full_page, clip, format, ..Default::default() }).await.map_err(|e| E("unable to capture screen", format!("{e:#}")))?;
        Ok(json!({ "data": B64.encode(png) }))
    }
    async fn print(&self, p: &Value) -> Res<Value> {
        let c = self.ctx_of(p)?;
        let ranges = p["pageRanges"].as_array().into_iter().flatten().map(|r| {
            let s = r.as_str().map(String::from).or(r.as_u64().map(|n| n.to_string())).unwrap_or_default();
            rl_layout::page_range(&s).ok_or_else(|| E("invalid argument", format!("bad page range {r}")))
        }).collect::<Res<Vec<_>>>()?;
        let cm = |v: &Value, d: f64| (v.as_f64().unwrap_or(d) / 2.54) as f32;
        let m = &p["margin"]; for k in ["top", "right", "bottom", "left"] { if !m[k].is_null() && !m[k].is_number() { return bad(format!("\"margin.{k}\" must be a number")); } if m[k].as_f64().is_some_and(|n| n < 0.0) { return bad(format!("\"margin.{k}\" must not be negative")); } }
        if p["scale"].as_f64().is_some_and(|s| !(0.1..=2.0).contains(&s)) { return bad("\"scale\" must be between 0.1 and 2"); }
        let o = rl_layout::PdfOptions { node: None, strip: vec![],
            reader_mode: false,
            paper_width: cm(&p["page"]["width"], 21.59), paper_height: cm(&p["page"]["height"], 27.94),
            margins: [cm(&m["top"], 1.0), cm(&m["right"], 1.0), cm(&m["bottom"], 1.0), cm(&m["left"], 1.0)],
            landscape: p["orientation"] == "landscape", scale: p["scale"].as_f64().unwrap_or(1.0) as f32, print_background: p["background"] == true, ranges,
        };
        Ok(json!({ "data": B64.encode(rl_layout::pdf(&c.page, self.browser()?, o).await?) }))
    }
    async fn rect(&self, c: &Ctx, n: NodeId) -> Res<[f32; 4]> {
        if crate::cdp::base_of(n) != 0 { return Ok(c.page.node_rect(n).await?); }
        c.page.with_view(move |v| rl_engine::layout_provider().and_then(|l| l.rects(v).get(&n).copied())).await?.ok_or_else(|| E("no such element", "the element is not rendered".into()))
    }
    async fn locate(&self, p: &Value) -> Res<Value> {
        let (c, frame) = self.place(need_str(p, "context")?)?; let top = frame.map_or(DOC, |f| f.base | DOC);
        let l = &p["locator"];
        let start = p["startNodes"].as_array().map(|a| a.iter().map(|n| c.node(need_str(n, "sharedId")?)).collect::<Res<Vec<_>>>()).transpose()?;
        let max = match &p["maxNodeCount"] { Value::Null => usize::MAX, v => v.as_u64().filter(|n| *n > 0).ok_or_else(|| E("invalid argument", "maxNodeCount must be at least 1".into()))? as usize };
        let kind = need_str(l, "type")?.to_string();
        if kind == "context" {
            let target = need_str(&l["value"], "context")?;
            let frames = c.page.frames().await?;
            let missing = || E("no such frame", format!("no child browsing context {target}"));
            let child = frames.iter().find(|f| c.frame_id(f) == target).ok_or_else(missing)?;
            let owner = frames.iter().find(|f| Some(f.id) == child.parent).ok_or_else(missing)?;
            let (base, n) = (owner.base, child.node.ok_or_else(missing)?);
            let (id, loader, depth) = (c.id.clone(), c.st.lock().unwrap().loader, dom_depth(p));
            let nodes = c.page.with_node(base + n, move |v, node| {
                if start.is_some_and(|roots| !roots.iter().any(|&r| crate::cdp::base_of(r) == base && ((r-base) as usize) < v.doc.nodes.len() && v.doc.contains(r-base, node))) {
                    return vec![];
                }
                vec![tree_value(v.doc, node, base, depth, &id, loader)]
            }).await?.into_iter().collect::<Res<Vec<_>>>()?;
            return Ok(json!({ "nodes": nodes }));
        }
        let none = |m: &str| Err(E("invalid selector", m.into()));
        let mut ax = (None, None);
        match &*kind {
            "css" => {}
            "xpath" | "innerText" => return self.locate_js(p, &kind, max).await,
            "accessibility" => { ax = (opt_str(&l["value"], "role")?.map(str::to_ascii_lowercase), opt_str(&l["value"], "name")?.map(crate::cdp::squash)); if ax == (None, None) { return none("give a role, a name or both"); } }
            _ => return bad(format!("unknown locator type {kind}")),
        }
        let value = if kind == "css" { need_str(l, "value")?.to_string() } else { String::new() };
        let (dom_depth, loader, id) = (dom_depth(p), c.st.lock().unwrap().loader, c.id.clone());
        let start = start.unwrap_or_else(|| vec![top]); let base = start.first().map_or(0, |n| crate::cdp::base_of(*n));
        if start.iter().any(|n| crate::cdp::base_of(*n) != base) { return unsupported("startNodes of different frames are not supported"); }
        let nodes = c.page.with_node(base, move |v, _| {
            let d: &Document = v.doc;
            let mut found = vec![];
            for root in start.into_iter().map(|n| n - base) {
                if root as usize >= d.nodes.len() { continue; }
                let hits = if kind == "css" { d.query_all(root, &value)? } else { by_accessibility(d, root, ax.0.as_deref(), ax.1.as_deref()) };
                for h in hits { if !found.contains(&h) { found.push(h); } }
            }
            found.truncate(max);
            Ok::<_, String>(found.into_iter().map(|n| tree_value(d, n, base, dom_depth, &id, loader)).collect::<Res<Vec<_>>>())
        }).await?.map_err(|e| E("invalid selector", e))??;
        Ok(json!({ "nodes": nodes }))
    }

    /// Locators that need what only the page's own functions know.
    async fn locate_js(&self, p: &Value, kind: &str, max: usize) -> Res<Value> {
        let l = &p["locator"];
        let value = need_str(l, "value")?;
        if value.is_empty() { return Err(E("invalid selector", format!("{kind} must not be empty"))); }
        let depth = match &l["maxDepth"] { Value::Null => Value::Null, v if v.is_u64() => v.clone(), _ => return bad("maxDepth must be a positive integer") };
        let full = match opt_str(l, "matchType")? { None | Some("full") => true, Some("partial") => false, Some(m) => return bad(format!("unknown matchType {m}")) };
        let args = [json!(kind), json!(value), depth, json!(full), json!(l["ignoreCase"] == true), json!(max.min(u32::MAX as usize))].iter().map(plain)
            .chain(std::iter::once(json!({ "type": "array", "value": p["startNodes"].as_array().cloned().unwrap_or_default() }))).collect::<Vec<_>>();
        let q = json!({ "functionDeclaration": LOCATE, "awaitPromise": false, "target": { "context": p["context"] }, "arguments": args, "serializationOptions": { "maxDomDepth": p["serializationOptions"].get("maxDomDepth").cloned().unwrap_or(json!(0)) } });
        let mut r = self.call_function(&q).await?;
        if r["type"] == "exception" { return Err(E("invalid selector", format!("{value}: {}", r["exceptionDetails"]["text"].as_str().unwrap_or("")))); }
        Ok(json!({ "nodes": r["result"].get_mut("value").map(Value::take).unwrap_or(json!([])) }))
    }

    // ---- script ----
    async fn call_function(&self, p: &Value) -> Res<Value> {
        let (c, world) = self.target(&p["target"])?;
        let f = need_str(p, "functionDeclaration")?;
        let Some(await_promise) = p["awaitPromise"].as_bool() else { return bad("\"awaitPromise\" must be a boolean") };
        let mut refs = vec![]; if !p["arguments"].is_null() && !p["arguments"].is_array() { return bad("\"arguments\" must be an array"); }
        let mut channel = false;
        let args = p["arguments"].as_array().map(|a| a.iter().map(|v| encode(v, &c, &mut refs, &mut channel)).collect::<Res<Vec<_>>>()).transpose()?.unwrap_or_default();
        let this = if p["this"].is_null() { json!({ "t": "undefined" }) } else { encode(&p["this"], &c, &mut refs, &mut channel)? };
        if channel { c.bind().await?; }
        let mut a = vec![json!({ "value": { "binding": BINDING, "context": c.id, "self": this, "args": args } })];
        for r in refs {
            a.push(match r {
                Ref::Handle(h) => json!({ "objectId": h }),
                Ref::Node(n) => {
                    let o = c.page.runtime(RuntimeCmd::ResolveNode { node: n, world }).await.map_err(|e| E("no such node", format!("{e:#}")))?;
                    let o = remote_of(&o);
                    match o["objectId"].as_str() { Some(id) => json!({ "objectId": id }), None => return Err(E("no such node", "the node is gone".into())) }
                }
            });
        }
        let r = c.page.runtime(RuntimeCmd::CallFunctionOn { function: wrap(f), this: None, args: a, return_by_value: false, await_promise, world }).await
            .map_err(|e| { let m = format!("{e:#}"); if m.contains("Could not find object") || m.contains("Invalid remote object id") { E("no such handle", m) } else { E("unknown error", m) } })?;
        self.script_result(&c, world, r, p).await
    }
    async fn script_result(&self, c: &Ctx, world: u32, r: Value, p: &Value) -> Res<Value> {
        let root = p["resultOwnership"] == "root";
        let realm = c.realm(world);
        if let Some(x) = r.get("exceptionDetails").filter(|x| !x.is_null()) {
            let text = x["exception"]["description"].as_str().and_then(|d| d.lines().next()).or_else(|| x["text"].as_str()).unwrap_or("JavaScript error").to_string();
            let frames: Vec<_> = match x["stackTrace"]["callFrames"].as_array() {
                Some(a) => a.iter().map(|f| json!({ "columnNumber": f["columnNumber"].as_u64().unwrap_or(0), "functionName": f["functionName"].as_str().unwrap_or(""), "lineNumber": f["lineNumber"].as_u64().unwrap_or(0), "url": f["url"].as_str().unwrap_or("") })).collect(),
                None => stack_frames(x["exception"]["description"].as_str().unwrap_or("")),
            };
            let exception = self.value(c, world, &x["exception"], p, root).await?;
            return Ok(json!({ "type": "exception", "realm": realm, "exceptionDetails": { "columnNumber": x["columnNumber"].as_u64().unwrap_or(0), "lineNumber": x["lineNumber"].as_u64().unwrap_or(0),
                "text": text, "exception": exception, "stackTrace": { "callFrames": frames } } }));
        }
        Ok(json!({ "type": "success", "realm": realm, "result": self.value(c, world, &r["result"], p, root).await? }))
    }
    /// CDP RemoteObject -> BiDi RemoteValue. Releases the object unless the client wants to own it.
    async fn value(&self, c: &Ctx, world: u32, o: &Value, p: &Value, root: bool) -> Res<Value> {
        let Some(oid) = o["objectId"].as_str() else { return Ok(primitive(o)) };
        let depth = p["serializationOptions"]["maxObjectDepth"].clone();
        let call = |op: &str, by_value| RuntimeCmd::CallFunctionOn { function: wrap("null"), this: None, return_by_value: by_value, await_promise: false, world,
            args: vec![json!({ "value": { "op": op, "depth": depth, "context": c.id, "binding": BINDING } }), json!({ "objectId": oid })] };
        let r = c.page.runtime(call("ser", true)).await?;
        let Some(s) = r["result"]["value"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()) else { return Err(E("unknown error", format!("cannot serialize the result: {}", r["exceptionDetails"]))) };
        let mut v = s["value"].clone();
        if s["nodes"].as_u64().unwrap_or(0) > 0 {
            let ids = if v["type"] == "node" { vec![self.node_id(c, oid).await?] } else {
                let arr = c.page.runtime(call("nodes", false)).await?;
                let Some(aid) = arr["result"]["objectId"].as_str() else { return Err(E("unknown error", "cannot read the nodes of the result".into())) };
                let props = c.page.runtime(RuntimeCmd::GetProperties { object_id: aid.into(), own_only: true }).await?;
                let mut ids = vec![0; s["nodes"].as_u64().unwrap_or(0) as usize];
                for q in props["result"].as_array().into_iter().flatten() {
                    let (Some(i), Some(oid)) = (q["name"].as_str().and_then(|n| n.parse::<usize>().ok()), q["value"]["objectId"].as_str()) else { continue };
                    if i < ids.len() { ids[i] = self.node_id(c, oid).await?; }
                    let _ = c.page.runtime(RuntimeCmd::ReleaseObject { object_id: oid.into() }).await;
                }
                let _ = c.page.runtime(RuntimeCmd::ReleaseObject { object_id: aid.into() }).await;
                ids
            };
            let (depth, loader, id) = (dom_depth(p), c.st.lock().unwrap().loader, c.id.clone());
            let mut nodes = vec![];
            if ids.iter().all(|n| crate::cdp::base_of(*n) == 0) { nodes = c.page.with_view(move |w| ids.into_iter().map(|n| tree_value(w.doc, n, 0, depth, &id, loader)).collect::<Res<Vec<_>>>()).await??; }
            else { for n in ids { let id = id.clone(); nodes.push(c.page.with_node(n, move |w, m| tree_value(w.doc, m, n - m, depth, &id, loader)).await??); } }
            fill_nodes(&mut v, &nodes);
        }
        if root { v["handle"] = json!(oid); } else { let _ = c.page.runtime(RuntimeCmd::ReleaseObject { object_id: oid.into() }).await; }
        Ok(v)
    }
    async fn node_id(&self, c: &Ctx, oid: &str) -> Res<NodeId> {
        let r = c.page.runtime(RuntimeCmd::NodeForObject { object_id: oid.into() }).await?;
        [&r, &r["nodeId"], &r["node"], &r["result"], &r["result"]["value"]].iter().find_map(|v| v.as_u64()).map(|n| n as NodeId).ok_or_else(|| E("no such node", format!("unexpected answer for a node: {r}")))
    }
    async fn install(&self, c: &Ctx, id: &str, s: &Preload) -> Res<()> {
        if s.channel { c.bind().await?; }
        let n = c.page.add_init_script(&s.source, s.world).await?;
        c.st.lock().unwrap().init.insert(id.into(), n);
        Ok(())
    }
    async fn add_preload(&self, p: &Value) -> Res<Value> {
        let f = need_str(p, "functionDeclaration")?;
        let world = self.world(opt_str(p, "sandbox")?);
        let mut args = vec![];
        for a in p["arguments"].as_array().into_iter().flatten() {
            if a["type"] != "channel" { return bad("preload script arguments must be channels"); }
            args.push(channel_spec(a)?);
        }
        let (contexts, users) = (strings(p, "contexts")?, strings(p, "userContexts")?);
        let spec = json!({ "binding": BINDING, "context": "", "self": { "t": "undefined" }, "args": args });
        let s = Preload { source: format!("({})({spec});", wrap(f)), world, contexts, users, channel: !args.is_empty() };
        let list = self.scope(p)?;
        let id = new_id();
        self.inner.lock().unwrap().preload.insert(id.clone(), s.clone());
        for c in list { self.install(&c, &id, &s).await?; }
        Ok(json!({ "script": id }))
    }

    // ---- input ----
    async fn perform(&self, c: &Ctx, actions: &Value) -> Res<Value> {
        let Some(sources) = actions.as_array() else { return bad("\"actions\" must be an array") };
        for s in sources {
            if !matches!(s["type"].as_str(), Some("none" | "key" | "pointer" | "wheel")) || !s["actions"].is_array() { return bad("each source needs a type (none, key, pointer, wheel) and actions"); }
        }
        let ticks = sources.iter().map(|s| s["actions"].as_array().map_or(0, |a| a.len())).max().unwrap_or(0);
        for t in 0..ticks {
            let mut wait = 0;
            for s in sources {
                let Some(a) = s["actions"].get(t) else { continue };
                wait = wait.max(a["duration"].as_u64().unwrap_or(0));
                match (s["type"].as_str().unwrap_or(""), a["type"].as_str().unwrap_or("")) {
                    (_, "pause") => {}
                    ("key", k @ ("keyDown" | "keyUp")) => {
                        let v = need_str(a, "value")?.to_string(); if !one_letter(&v) { return bad(format!("{v:?} is not one key")); }
                        let (key, code, text) = key_info(&v);
                        let mods = {
                            let mut st = c.st.lock().unwrap();
                            let keys = &mut st.input.keys;
                            if k == "keyUp" { keys.retain(|x| *x != v); } else if !keys.contains(&v) { keys.push(v); }
                            modifiers(keys)
                        };
                        if k == "keyDown" { let text = text.filter(|_| mods & 7 == 0); c.page.dispatch_key("keydown", &key, &code, text.as_deref(), mods).await?; } else { c.page.dispatch_key("keyup", &key, &code, None, mods).await?; }
                    }
                    ("pointer", "pointerMove") => {
                        let (x, y) = self.point(c, a, true).await?; within(c, x, y).await?;
                        { let mut st = c.st.lock().unwrap(); (st.input.x, st.input.y) = (x, y); }
                        let b = c.st.lock().unwrap().input.buttons.first().copied().unwrap_or(0);
                        c.page.dispatch_mouse("mousemove", x, y, b).await?;
                    }
                    ("pointer", k @ ("pointerDown" | "pointerUp")) => {
                        let Some(b) = a["button"].as_i64().map(|b| b as i32) else { return bad("\"button\" must be an integer") };
                        let (x, y) = {
                            let mut st = c.st.lock().unwrap();
                            let i = &mut st.input;
                            if k == "pointerUp" { i.buttons.retain(|x| *x != b); } else if !i.buttons.contains(&b) { i.buttons.push(b); }
                            (i.x, i.y)
                        };
                        c.page.dispatch_mouse(if k == "pointerDown" { "mousedown" } else { "mouseup" }, x, y, b).await?;
                    }
                    ("wheel", "scroll") => {
                        let (x, y) = self.point(c, a, false).await?; within(c, x, y).await?;
                        // scroll() fires the wheel event at the mouse position
                        c.page.dispatch_mouse("mousemove", x, y, 0).await?;
                        c.page.scroll(None, a["deltaX"].as_f64().unwrap_or(0.0), a["deltaY"].as_f64().unwrap_or(0.0)).await?;
                    }
                    (s, a) => return bad(format!("action {a} does not fit source {s}")),
                }
            }
            if wait > 0 { tokio::time::sleep(Duration::from_millis(wait)).await; }
        }
        Ok(json!({}))
    }
    /// Target of an action in viewport coordinates.
    async fn point(&self, c: &Ctx, a: &Value, pointer: bool) -> Res<(f64, f64)> {
        let (Some(x), Some(y)) = (a["x"].as_f64(), a["y"].as_f64()) else { return bad("\"x\" and \"y\" must be numbers") };
        match &a["origin"] {
            Value::Null => Ok((x, y)),
            Value::String(s) if s == "viewport" => Ok((x, y)),
            Value::String(s) if s == "pointer" && pointer => { let st = c.st.lock().unwrap(); Ok((st.input.x + x, st.input.y + y)) }
            o if o["type"] == "element" => {
                let r = self.rect(c, c.node(need_str(&o["element"], "sharedId")?)?).await?;
                let (sx, sy) = c.page.with_view(|v| v.scroll).await?;
                Ok(((r[0] + r[2] / 2.0) as f64 - sx + x, (r[1] + r[3] / 2.0) as f64 - sy + y))
            }
            _ => bad("bad origin"),
        }
    }

    // ---- network ----
    async fn sync_intercepts(&self) -> Res<()> {
        let list: Vec<_> = self.inner.lock().unwrap().ctxs.values().cloned().collect();
        for c in list { self.sync_intercept(&c).await?; }
        Ok(())
    }
    async fn sync_intercept(&self, c: &Ctx) -> Res<()> {
        let (request, response) = {
            let i = self.inner.lock().unwrap();
            let on = |f: &dyn Fn(&str) -> bool| i.intercepts.values().any(|x| (x.contexts.is_empty() || x.contexts.contains(&c.id)) && x.phases.iter().any(|p| f(p)));
            (on(&|p| p == REQUEST), on(&|p| p != REQUEST))
        };
        let all = |on: bool| on.then(|| vec!["*".to_string()]);
        c.page.set_intercept(all(request)).await?;
        Ok(c.page.set_intercept_responses(all(response)).await?)
    }
    /// The request named by a command, if it waits in one of these phases.
    fn blocked(&self, p: &Value, phases: &[&str]) -> Res<(Arc<Ctx>, u64, Req)> {
        let (c, id) = self.request(p)?;
        let r = c.st.lock().unwrap().reqs.get(&id).cloned().unwrap_or_default();
        match r.paused {
            Some(x) if phases.contains(&x) => Ok((c, id, r)),
            Some(x) => bad(format!("the request is blocked in phase {x}, where this command does not fit")),
            None => Err(E("no such request", "the request is not blocked".into())),
        }
    }
    fn resolve(&self, (c, id, _): (Arc<Ctx>, u64, Req), a: InterceptAction) -> Res<Value> {
        // Of two answers only the first counts
        if c.st.lock().unwrap().reqs.get_mut(&id).and_then(|r| r.paused.take()).is_none() { return Err(E("no such request", "the request is not blocked".into())); }
        c.page.resolve_request(id, a);
        Ok(json!({}))
    }
    fn matching(&self, c: &Ctx, url: &str, phase: &str) -> Vec<String> {
        self.inner.lock().unwrap().intercepts.iter().filter(|(_, x)| x.phases.iter().any(|p| p == phase) && (x.contexts.is_empty() || x.contexts.contains(&c.id)) && (x.patterns.is_empty() || x.patterns.iter().any(|p| url_matches(p, url)))).map(|x| x.0.clone()).collect()
    }
    /// Changes what every request of some contexts, or of all present and future ones, carries.
    async fn extra(&self, p: &Value, f: impl Fn(&mut Extra)) -> Res<Value> {
        let list = self.scope(p)?;
        if p["contexts"].is_null() && p["userContexts"].is_null() { f(&mut self.inner.lock().unwrap().extra); }
        else if p["contexts"].is_null() { let base = self.inner.lock().unwrap().extra.clone(); self.remember(p, |r| f(r.extra.get_or_insert_with(|| base.clone())))?; }
        for c in list { f(&mut c.st.lock().unwrap().extra); c.send_extra().await?; }
        Ok(json!({}))
    }
    async fn choose_files(&self, c: &Ctx, n: NodeId, files: &[String]) -> Res<()> {
        use crate::files::Refused;
        crate::files::choose(self.browser()?, &c.page, n, files).await.map_err(|e| match e { Refused::Off(m) => E("unsupported operation", m), Refused::Bad(m) => E("unable to set file input", m) })
    }
    fn before_request(&self, c: &Ctx, id: u64, blocked: Vec<String>) {
        let Some(r) = ({ let mut st = c.st.lock().unwrap(); st.reqs.get_mut(&id).map(|r| { r.announced = true; r.clone() }) }) else { return };
        let mut v = c.net_base(&r, &blocked);
        v["initiator"] = json!({ "type": "other" });
        self.emit("network.beforeRequestSent", c, v);
    }

    /// Every redirect is an answer of its own, followed by a request with the same id.
    fn hops(&self, c: &Ctx, id: u64, last: &str) {
        let hops = c.st.lock().unwrap().reqs.get_mut(&id).map(|r| std::mem::take(&mut r.hops)).unwrap_or_default();
        for (i, (from, status)) in hops.iter().enumerate() {
            let to = hops.get(i + 1).map_or(last, |h| &h.0); let Some(r) = c.st.lock().unwrap().reqs.get(&id).cloned() else { return };
            let mut v = c.net_base(&r, &[]); v["request"]["url"] = json!(from); v["response"] = response_data(from, *status, &[("location".into(), to.into())], "", false);
            self.emit("network.responseStarted", c, v.clone()); self.emit("network.responseCompleted", c, v);
            if let Some(r) = c.st.lock().unwrap().reqs.get_mut(&id) { r.redirects += 1; r.data["url"] = json!(to); }
            self.before_request(c, id, vec![]);
        }
    }
    /// The data collectors that want something of a new request of this page
    fn collected_by(&self, c: &Ctx) -> Vec<(String, String)> {
        self.inner.lock().unwrap().collectors.iter().filter(|(_, x)| (x.contexts.is_empty() || x.contexts.contains(&c.id)) && (x.users.is_empty() || x.users.contains(&c.user))).flat_map(|(id, x)| x.types.iter().map(|t| (id.clone(), t.clone()))).collect()
    }
    /// Sends responseStarted or authRequired, once per request unless it is blocked again.
    fn response(&self, c: &Ctx, id: u64, v: Value, phase: &'static str, blocked: &[String]) {
        let Some((r, again)) = ({
            let mut st = c.st.lock().unwrap();
            st.reqs.get_mut(&id).map(|r| {
                r.response = v; r.passed("responseStart");
                let again = std::mem::replace(if phase == AUTH { &mut r.asked } else { &mut r.started }, true);
                if !blocked.is_empty() { r.paused = Some(phase); }
                (r.clone(), again)
            })
        }) else { return };
        if !r.announced { self.before_request(c, id, vec![]); }
        if again && blocked.is_empty() { return; }
        let mut v = c.net_base(&r, blocked);
        v["response"] = r.response;
        self.emit(&format!("network.{phase}"), c, v);
    }

    // ---- page events ----
    async fn on_event(self: &Arc<Self>, c: &Arc<Ctx>, e: &PageEvent) {
        let nav = |url: &str, loader: u64| json!({ "context": c.id, "navigation": c.nav(loader), "timestamp": now(), "url": url, "userContext": c.user });
        let here = || { let s = c.st.lock().unwrap(); (s.url.clone(), s.loader) };
        match e {
            PageEvent::NavigationStarted { url, loader_id } => { self.emit("browsingContext.navigationStarted", c, nav(url, *loader_id)); }
            PageEvent::Navigated { url, loader_id } => {
                let gone: Vec<_> = { let mut s = c.st.lock().unwrap(); let w = std::mem::take(&mut s.realms); drop(s); w.into_iter().map(|w| c.realm(w)).collect() };
                for r in gone { self.emit("script.realmDestroyed", c, json!({ "realm": r })); }
                c.commit(*loader_id, url);
                self.emit("browsingContext.navigationCommitted", c, nav(url, *loader_id));
            }
            PageEvent::Frame { frame: f, step } => {
                let (old, loader, count) = { let mut s = c.st.lock().unwrap(); let start = *step == FrameStep::Started; let n = s.frame_navs.entry(f.id).or_default(); *n += u64::from(start); let n = *n; (if start { None } else { s.frames.insert(f.id, f.clone()) }, s.loader, n) };
                let nav = |n: &str| self.emit(&format!("browsingContext.{n}"), c, json!({ "context": c.frame_id(f), "navigation": format!("{}.{loader}.{count}", c.frame_id(f)), "timestamp": now(), "url": f.url, "userContext": c.user }));
                match step {
                    FrameStep::Attached => { self.emit("browsingContext.contextCreated", c, c.child_info(f)); }
                    FrameStep::Navigated => {
                        if let Some(o) = old.filter(|o| o.base != f.base) { self.realms_gone(c, &o); }
                        nav("navigationCommitted"); self.realm_up(c, f.base >> 8 | MAIN_WORLD);
                    }
                    FrameStep::Moved => { let o = old.map(|o| o.url).unwrap_or_default(); if cut(&o) == cut(&f.url) && o != f.url { nav("fragmentNavigated"); } else { self.emit("browsingContext.historyUpdated", c, json!({ "context": c.frame_id(f), "timestamp": now(), "url": f.url, "userContext": c.user })); } }
                    FrameStep::DomContentLoaded => { nav("domContentLoaded"); }
                    FrameStep::Load => { nav("load"); }
                    FrameStep::Started => { nav("navigationStarted"); }
                    FrameStep::Stopped => {}
                }
            }
            PageEvent::FrameDetached { id } => {
                let f = { let mut s = c.st.lock().unwrap(); s.frame_navs.remove(id); s.frames.remove(id) }; let Some(f) = f else { return };
                self.realms_gone(c, &f); self.emit("browsingContext.contextDestroyed", c, c.child_info(&f));
            }
            PageEvent::NavigatedWithinDocument { url } => {
                let (old, loader) = here();
                c.st.lock().unwrap().url = url.clone();
                if cut(&old) == cut(url) && old != *url { self.emit("browsingContext.fragmentNavigated", c, nav(url, loader)); }
                else { self.emit("browsingContext.historyUpdated", c, json!({ "context": c.id, "timestamp": now(), "url": url, "userContext": c.user })); }
            }
            PageEvent::DomContentLoaded => { let (u, l) = here(); self.emit("browsingContext.domContentLoaded", c, nav(&u, l)); }
            PageEvent::Load => { let fresh = std::mem::take(&mut c.st.lock().unwrap().fresh); if fresh { let _ = c.send_extra().await; } let (u, l) = here(); self.emit("browsingContext.load", c, nav(&u, l)); }
            PageEvent::Settled => {}
            PageEvent::ContextCreated { world } => {
                self.realm_up(c, *world);
                // Clients drop what they kept from the old document when a sandbox appears again
                let all: Vec<u32> = self.inner.lock().unwrap().worlds.values().copied().collect();
                for w in all { self.realm_up(c, w); }
            }
            PageEvent::RequestHeaders { id, headers } => {
                let kept = self.collected_by(c); let mut st = c.st.lock().unwrap(); let r = st.reqs.entry(*id).or_default(); r.sent = headers.clone(); if !r.announced { r.kept = kept; }
            }
            PageEvent::Redirected { id, hops } => if let Some(r) = c.st.lock().unwrap().reqs.get_mut(id) { r.hops = hops.clone(); },
            PageEvent::Request { id, loader_id, url, method, headers, body, resource_type } => {
                let document = resource_type.eq_ignore_ascii_case("document");
                let known = {
                    let mut st = c.st.lock().unwrap();
                    if st.reqs.len() > 5000 { let mut k: Vec<_> = st.reqs.iter().filter(|r| r.1.paused.is_none()).map(|r| *r.0).collect(); k.sort(); for k in &k[..k.len() / 2] { st.reqs.remove(k); } }
                    let r = st.reqs.entry(*id).or_default();
                    r.nav = if document { json!(c.nav(*loader_id)) } else { Value::Null };
                    if !r.announced { r.data = c.request_data(*id, url, method, headers, &r.sent, body, resource_type); r.body = body.clone(); r.own = headers.clone(); }
                    r.announced
                };
                // A blocked request is announced by RequestPaused
                if !known && self.matching(c, url, REQUEST).is_empty() { self.before_request(c, *id, vec![]); }
            }
            PageEvent::RequestPaused { id, url, method, headers, body, resource_type } => {
                let hits = self.matching(c, url, REQUEST);
                if hits.is_empty() { c.page.resolve_request(*id, InterceptAction::Continue { url: None, method: None, headers: None, body: None }); return; }
                {
                    let mut st = c.st.lock().unwrap();
                    let r = st.reqs.entry(*id).or_default();
                    r.data = c.request_data(*id, url, method, headers, &r.sent, body, resource_type); r.own = headers.clone();
                    r.body = body.clone();
                    r.paused = Some(REQUEST);
                }
                self.before_request(c, *id, hits);
                // Nobody listens, so nobody could answer
                let heard = { let i = self.inner.lock().unwrap(); i.subs.iter().any(|s| s.events.contains("network.beforeRequestSent")) };
                if !heard { eprintln!("bidi: request {url} is blocked but the client is not subscribed to network.beforeRequestSent"); }
            }
            PageEvent::ResponsePaused { id, url, status, headers, mime, from_cache, auth } => {
                let phase = if *auth { AUTH } else { RESPONSE }; self.hops(c, *id, url);
                let hits = c.st.lock().unwrap().reqs.contains_key(id).then(|| self.matching(c, url, phase)).unwrap_or_default();
                let v = response_data(url, *status, headers, mime, *from_cache);
                self.response(c, *id, v, phase, &hits);
                if hits.is_empty() { c.page.resolve_request(*id, InterceptAction::Continue { url: None, method: None, headers: None, body: None }); }
            }
            PageEvent::Response { id, url, status, headers, mime, from_cache } => {
                self.hops(c, *id, url); let v = response_data(url, *status, headers, mime, *from_cache);
                if !v["authChallenges"].is_null() { self.response(c, *id, v.clone(), AUTH, &[]); }
                self.response(c, *id, v, RESPONSE, &[]);
            }
            PageEvent::RequestFinished { id, bytes } => {
                let Some(r) = c.st.lock().unwrap().reqs.get_mut(id).map(|r| { r.passed("responseEnd"); r.clone() }) else { return };
                if r.response.is_null() { return; }
                let mut v = c.net_base(&r, &[]);
                v["response"] = r.response;
                v["response"]["bytesReceived"] = json!(bytes); v["response"]["bodySize"] = json!(bytes); v["response"]["content"]["size"] = json!(bytes);
                self.emit("network.responseCompleted", c, v);
            }
            PageEvent::RequestFailed { id, error, .. } => {
                let Some(r) = c.st.lock().unwrap().reqs.get(id).cloned() else { return };
                if !r.announced { self.before_request(c, *id, vec![]); }
                let mut v = c.net_base(&r, &[]);
                v["errorText"] = json!(error);
                self.emit("network.fetchError", c, v);
            }
            PageEvent::Console { level, text, args, world } => {
                let l = match level.as_str() { "error" | "assert" => "error", "warn" | "warning" => "warn", "debug" | "trace" => "debug", _ => "info" };
                self.log(c, json!({ "type": "console", "level": l, "source": { "realm": c.realm(*world), "context": c.id }, "text": text, "timestamp": now(),
                    "method": if level == "warning" { "warn" } else { level }, "args": args.iter().map(console_arg).collect::<Vec<_>>() }));
            }
            PageEvent::Exception { text, stack, world } => self.log(c, json!({ "type": "javascript", "level": "error", "source": { "realm": c.realm(*world), "context": c.id }, "text": text, "timestamp": now(),
                "stackTrace": { "callFrames": stack_frames(stack.as_deref().unwrap_or("")) } })),
            // Reading the message's objects needs the page's thread, which may stand still at a dialog whose event is next in line
            PageEvent::BindingCalled { name, payload, world } if name == BINDING => {
                let (s, c2, p, w) = (self.clone(), c.clone(), payload.clone(), *world); let mut job = Box::pin(async move { s.message(&c2, w, &p).await });
                let blocked = tokio::select! { biased; _ = &mut job => false, _ = c.page.dialog_opened() => true };
                if blocked { tokio::spawn(job); }
            }
            PageEvent::BindingCalled { .. } => {}
            PageEvent::Dialog { kind, message, default } => {
                let rule = { let i = self.inner.lock().unwrap(); let n = prompt_kind(kind); if i.classic.on { i.classic.prompts[n].0 } else { i.user_prompts.get(&c.user).unwrap_or(&i.prompts)[n] } };
                let mut v = json!({ "context": c.id, "handler": match rule { Some(DialogRule::Ask) => "ignore", Some(DialogRule::Dismiss) => "dismiss", _ => "accept" }, "message": message, "type": kind, "userContext": c.user });
                if kind == "prompt" { v["defaultValue"] = json!(default); }
                self.emit("browsingContext.userPromptOpened", c, v);
            }
            PageEvent::DialogClosed { kind, accepted, text } => {
                let mut v = json!({ "context": c.id, "accepted": accepted, "type": kind, "userContext": c.user });
                if let Some(t) = text { v["userText"] = json!(t); }
                self.emit("browsingContext.userPromptClosed", c, v);
            }
            PageEvent::Popup { url } => self.open_popup(c.clone(), url.clone()),
            PageEvent::WorkerStarted { .. } | PageEvent::DragIntercepted { .. } | PageEvent::WorkerStopped { .. } => {}
            PageEvent::Closed => self.drop_ctx(c),
            // WebDriver BiDi has no messages for the tools of a page.
            PageEvent::ToolsAdded { .. } | PageEvent::ToolsRemoved { .. } | PageEvent::ToolInvoked { .. } | PageEvent::ToolResponded { .. } => {}
        }
    }
    async fn message(&self, c: &Ctx, world: u32, payload: &str) {
        let Ok(m) = serde_json::from_str::<Value>(payload) else { return };
        let mut data = m["value"].clone();
        if let Some(k) = m["id"].as_u64().filter(|k| *k > 0) {
            let expression = format!("(()=>{{const q=globalThis[Symbol.for({BINDING:?})].m,v=q[{k}];delete q[{k}];return v}})()");
            if let Ok(r) = c.page.runtime(RuntimeCmd::Evaluate { expression, return_by_value: false, await_promise: false, world }).await {
                let p = json!({ "serializationOptions": { "maxObjectDepth": m["depth"] } });
                if let Ok(v) = self.value(c, world, &r["result"], &p, m["root"] == true).await { data = v; }
            }
        }
        self.emit("script.message", c, json!({ "channel": m["channel"], "data": data, "source": { "realm": c.realm(world), "context": c.id } }));
    }
    /// Plain fn on purpose: create() spawns on_event(), so an async call here would be a type cycle.
    fn open_popup(self: &Arc<Self>, c: Arc<Ctx>, url: String) {
        let s = self.clone();
        tokio::spawn(async move {
            if let Ok(n) = s.create(&c.user, Some(c.id.clone())).await { if !url.is_empty() && url != "about:blank" { let _ = n.page.goto(&url, nav_options(WaitUntil::Commit)).await; } }
        });
    }
    fn log(&self, c: &Ctx, v: Value) {
        if !self.emit("log.entryAdded", c, v.clone()) { let l = &mut c.st.lock().unwrap().logs; if l.len() >= 200 { l.pop_front(); } l.push_back(v); }
    }
}

impl Ctx {
    /// Returns once the client was told of all that has happened: the events of a load come before its answer.
    async fn caught_up(&self) {
        let end = self.page.event_position(); if *self.told_to.borrow() >= end { return; }
        let _ = tokio::time::timeout(Duration::from_secs(1), self.told_to.subscribe().wait_for(|n| *n >= end)).await;
    }
    fn frame_id(&self, f: &FrameInfo) -> String {
        if f.parent.is_none() { self.id.clone() } else { format!("{}:frame:{}", self.id, f.id) }
    }
    fn tree(&self, frames: &[FrameInfo], f: &FrameInfo, depth: u64) -> Value {
        let children = if depth == 0 { Value::Null } else {
            Value::Array(frames.iter().filter(|x| x.parent == Some(f.id)).map(|x| self.tree(frames, x, depth - 1)).collect())
        };
        json!({ "context": self.frame_id(f), "url": f.url, "userContext": self.user, "children": children,
            "originalOpener": if f.parent.is_none() { self.opener.as_ref() } else { None }, "clientWindow": "window-1" })
    }
    fn info(&self) -> Value { json!({ "context": self.id, "url": self.st.lock().unwrap().url, "userContext": self.user, "children": [], "parent": null, "originalOpener": self.opener, "clientWindow": "window-1" }) }
    /// The child frame a world number belongs to
    fn child_of(&self, w: u32) -> Option<FrameInfo> { if w >> 16 == 0 { return None; } self.st.lock().unwrap().frames.values().find(|f| f.base >> 24 == w >> 16).cloned() }
    fn child_info(&self, f: &FrameInfo) -> Value { json!({ "context": self.frame_id(f), "url": f.url, "userContext": self.user, "children": [], "parent": self.frame_name(f.parent.unwrap_or(0)), "originalOpener": null, "clientWindow": "window-1" }) }
    fn frame_name(&self, uid: u32) -> String { if uid == 0 { self.id.clone() } else { format!("{}:frame:{uid}", self.id) } }
    fn nav(&self, loader: u64) -> String { format!("{}.{loader}", self.id) }
    fn realm(&self, world: u32) -> String { format!("{}.{}.{world}", self.id, self.st.lock().unwrap().loader) }
    fn commit(&self, loader: u64, url: &str) { let mut s = self.st.lock().unwrap(); if loader >= s.loader { s.loader = loader; s.url = url.into(); } }
    fn node(&self, shared: &str) -> Res<NodeId> { parse_shared(shared, &self.id, self.st.lock().unwrap().loader) }
    async fn send_extra(&self) -> Res<()> {
        let mut x = { let s = self.st.lock().unwrap(); let mut x = s.extra.clone(); x.no_cache |= s.fresh; x };
        if x.no_cache { for k in ["Cache-Control", "Pragma"] { if !x.headers.iter().any(|h| h.0.eq_ignore_ascii_case(k)) { x.headers.push((k.into(), "no-cache".into())); } } }
        Ok(self.page.set_extra_headers(x.headers).await?)
    }
    async fn bind(&self) -> Res<()> {
        if std::mem::replace(&mut self.st.lock().unwrap().binding, true) { return Ok(()); }
        Ok(self.page.add_binding(BINDING, None).await?)
    }
    fn request_data(&self, id: u64, url: &str, method: &str, headers: &[(String, String)], sent: &[(String, String)], body: &Option<String>, kind: &str) -> Value {
        // what the client changes does not count here: it hears of the request before
        let headers = if sent.is_empty() { headers } else { sent }; let names: HashSet<&str> = headers.iter().filter(|h| h.0.eq_ignore_ascii_case("cookie")).flat_map(|h| h.1.split("; ")).filter_map(|c| c.split_once('=').map(|c| c.0)).collect();
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        let cookies: Vec<Value> = if names.is_empty() { vec![] } else { self.page.context().cookies().iter().filter(|c| names.contains(&*c.name) && webdriver::covers(&c.domain, &host)).map(cookie_out).collect() };
        let k = kind.to_ascii_lowercase();
        let dest = match k.as_str() { "document" | "script" | "image" | "font" => &*k, "stylesheet" => "style", _ => "" };
        json!({ "request": format!("{}.{id}", self.id), "url": url, "method": method, "headers": headers_out(headers), "cookies": cookies, "headersSize": null, "bodySize": body.as_ref().map_or(0, |b| b.len()),
            "destination": dest, "initiatorType": if k == "document" { Value::Null } else { json!(k) },
            "timings": { "timeOrigin": now(), "requestTime": 0, "redirectStart": 0, "redirectEnd": 0, "fetchStart": 0, "dnsStart": 0, "dnsEnd": 0, "connectStart": 0, "connectEnd": 0, "tlsStart": 0, "requestStart": 0, "responseStart": 0, "responseEnd": 0 } })
    }
    fn net_base(&self, r: &Req, blocked: &[String]) -> Value {
        let mut v = json!({ "context": self.id, "isBlocked": !blocked.is_empty(), "navigation": r.nav, "redirectCount": r.redirects, "request": r.data, "timestamp": now(), "userContext": self.user });
        if !blocked.is_empty() { v["intercepts"] = json!(blocked); }
        v
    }
}

/// A letter with its accents, or one emoji of several parts
fn one_letter(s: &str) -> bool {
    let mut n = 0; let mut glued = false; let flag = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    for c in s.chars() { if c == '\u{200d}' { glued = true; continue; } if !glued && !matches!(c, '\u{300}'..='\u{36f}' | '\u{fe00}'..='\u{fe0f}' | '\u{20e3}' | '\u{1f3fb}'..='\u{1f3ff}') { n += 1; } glued = false; }
    n == 1 || n == 2 && s.chars().all(flag)
}
/// The pointer cannot leave the window.
async fn within(c: &Ctx, x: f64, y: f64) -> Res<()> {
    let v = c.page.with_view(|v| v.viewport).await?;
    if x < 0.0 || y < 0.0 || x > v.width as f64 || y > v.height as f64 { return Err(E("move target out of bounds", format!("({x}, {y}) is outside of the window of {} x {}", v.width, v.height))); } Ok(())
}
fn joined(r: Result<anyhow::Result<rl_engine::NavResult>, tokio::task::JoinError>) -> Res<rl_engine::NavResult> { Ok(r.map_err(|e| E("unknown error", e.to_string()))??) }
fn nav_options(wait_until: WaitUntil) -> NavOptions { NavOptions { wait_until, timeout: Duration::from_secs(300), ..Default::default() } }
fn wrap(f: &str) -> String { WRAP.trim().replacen("/*FN*/", &format!("{f}\n"), 1) }
fn expand_events(names: &[String]) -> Res<HashSet<String>> {
    let mut out = HashSet::new();
    for n in names {
        let all = || EVENTS.iter().chain(SILENT_EVENTS);
        if SILENT_EVENTS.contains(&&**n) { return unsupported(format!("the event {n} is not supported")); }
        if n.contains('.') { if all().any(|e| e == n) { out.insert(n.clone()); continue; } }
        else { let k = out.len(); out.extend(all().filter(|e| e.split('.').next() == Some(n) && !SILENT_EVENTS.contains(e)).map(|e| e.to_string())); if out.len() > k || all().any(|e| e.split('.').next() == Some(n)) { continue; } }
        return bad(format!("unknown event {n}"));
    }
    Ok(out)
}
fn cut(u: &str) -> &str { u.split('#').next().unwrap_or("") }
/// Ends the subscription of these contexts to these events; other contexts and events of the same subscription stay.
fn drop_events(subs: &mut Vec<Sub>, events: &HashSet<String>, contexts: &[String]) -> Res<()> {
    for e in events { for c in contexts { if !subs.iter().any(|s| s.events.contains(e) && s.contexts.contains(c)) { return bad(format!("{c} is not subscribed to {e}")); } } }
    let mut rest = vec![];
    for s in subs.iter_mut().filter(|s| s.contexts.iter().any(|c| contexts.contains(c))) {
        let (gone, keep): (HashSet<_>, HashSet<_>) = std::mem::take(&mut s.events).into_iter().partition(|e| events.contains(e));
        s.events = keep;
        let left: Vec<_> = s.contexts.iter().filter(|c| !contexts.contains(c)).cloned().collect();
        if !gone.is_empty() && !left.is_empty() { rest.push(Sub { id: s.id.clone(), events: gone, contexts: left, users: vec![] }); }
    }
    subs.extend(rest);
    subs.retain(|s| !s.events.is_empty());
    Ok(())
}
fn origin(u: &str) -> String { url::Url::parse(u).map(|u| u.origin().ascii_serialization()).unwrap_or_else(|_| "null".into()) }

// ---- values ----
enum Ref { Handle(String), Node(NodeId) }
fn parse_shared(s: &str, ctx: &str, loader: u64) -> Res<NodeId> {
    let none = || E("no such node", format!("no node {s} in this document"));
    let mut it = s.rsplitn(3, '.');
    let (n, l, c) = (it.next(), it.next(), it.next());
    if c != Some(ctx) || l.and_then(|l| l.parse().ok()) != Some(loader) { return Err(none()); }
    n.and_then(|n| n.parse().ok()).ok_or_else(none)
}
fn channel_spec(v: &Value) -> Res<Value> {
    let c = &v["value"];
    Ok(json!({ "t": "channel", "v": { "channel": need_str(c, "channel")?, "depth": c["serializationOptions"]["maxObjectDepth"], "root": c["ownership"] == "root" } }))
}
/// BiDi LocalValue -> the small form bidi.js reads. Objects that live in the page go into `refs`.
fn encode(v: &Value, c: &Ctx, refs: &mut Vec<Ref>, channel: &mut bool) -> Res<Value> { encode_with(v, &|s| c.node(s), refs, channel) }
fn encode_with(v: &Value, node: &dyn Fn(&str) -> Res<NodeId>, refs: &mut Vec<Ref>, channel: &mut bool) -> Res<Value> {
    if let Some(s) = v["sharedId"].as_str() { refs.push(Ref::Node(node(s)?)); return Ok(json!({ "t": "ref", "v": refs.len() - 1 })); }
    if let Some(h) = v["handle"].as_str() { refs.push(Ref::Handle(h.into())); return Ok(json!({ "t": "ref", "v": refs.len() - 1 })); }
    let t = need_str(v, "type")?;
    let x = &v["value"];
    let fail = || bad(format!("bad value for type {t}"));
    Ok(match t {
        "undefined" | "null" => json!({ "t": t }),
        "string" | "bigint" | "date" if x.is_string() => json!({ "t": t, "v": x }),
        "boolean" if x.is_boolean() => json!({ "t": t, "v": x }),
        "number" if x.is_number() || matches!(x.as_str(), Some("NaN" | "-0" | "Infinity" | "-Infinity")) => json!({ "t": t, "v": x }),
        "regexp" if x["pattern"].is_string() => json!({ "t": t, "v": x }),
        "array" | "set" => { let Some(a) = x.as_array() else { return fail() }; json!({ "t": t, "v": a.iter().map(|v| encode_with(v, node, refs, channel)).collect::<Res<Vec<_>>>()? }) }
        "object" | "map" => {
            let Some(a) = x.as_array() else { return fail() };
            let mut out = vec![];
            for p in a {
                let Some([k, v]) = p.as_array().map(|p| p.as_slice()) else { return fail() };
                let k = if k.is_string() { json!({ "t": "string", "v": k }) } else { encode_with(k, node, refs, channel)? };
                out.push(json!([k, encode_with(v, node, refs, channel)?]));
            }
            json!({ "t": t, "v": out })
        }
        "channel" => { *channel = true; channel_spec(v)? }
        _ => return fail(),
    })
}
fn remote_of(r: &Value) -> &Value { if r["object"].is_object() { &r["object"] } else if r["result"].is_object() { &r["result"] } else { r } }
fn number(n: &Value) -> Value { json!({ "type": "number", "value": n }) }
/// RemoteObject without an object id
fn primitive(o: &Value) -> Value {
    let special = o["unserializableValue"].as_str();
    match o["type"].as_str() {
        Some("undefined") | None => json!({ "type": "undefined" }),
        Some("string") => json!({ "type": "string", "value": o["value"] }),
        Some("boolean") => json!({ "type": "boolean", "value": o["value"] }),
        Some("number") => match special { Some(s) => json!({ "type": "number", "value": s }), None => number(&o["value"]) },
        Some("bigint") => json!({ "type": "bigint", "value": special.or(o["value"].as_str()).unwrap_or("0").trim_end_matches('n') }),
        Some("symbol") => json!({ "type": "symbol" }),
        Some("function") => json!({ "type": "function" }),
        Some(_) if o["subtype"] == "null" => json!({ "type": "null" }),
        Some(_) => match o.get("value") { Some(v) => plain(v), None => json!({ "type": "object" }) },
    }
}
fn plain(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(_) => json!({ "type": "boolean", "value": v }),
        Value::Number(_) => number(v),
        Value::String(_) => json!({ "type": "string", "value": v }),
        Value::Array(a) => json!({ "type": "array", "value": a.iter().map(plain).collect::<Vec<_>>() }),
        Value::Object(o) => json!({ "type": "object", "value": o.iter().map(|(k, v)| json!([k, plain(v)])).collect::<Vec<_>>() }),
    }
}
/// Console arguments are RemoteObjects; anything else is taken as plain JSON.
fn console_arg(v: &Value) -> Value {
    let is_remote = v["type"].as_str().is_some_and(|t| ["undefined", "string", "boolean", "number", "bigint", "symbol", "function", "object"].contains(&t));
    if !is_remote { return plain(v); }
    if v["objectId"].is_string() && v.get("value").is_none() {
        let t = match v["subtype"].as_str() { Some(s @ ("array" | "date" | "regexp" | "map" | "set" | "weakmap" | "weakset" | "error" | "promise" | "typedarray" | "arraybuffer" | "node" | "generator")) => s, _ => if v["type"] == "function" { "function" } else { "object" } };
        return json!({ "type": t });
    }
    primitive(v)
}
fn fill_nodes(v: &mut Value, nodes: &[Value]) {
    match v {
        Value::Object(o) => {
            if o.get("type").is_some_and(|t| t == "node") {
                if let Some(n) = o.remove("node").and_then(|n| n.as_u64()).and_then(|n| nodes.get(n as usize)) { for (k, x) in n.as_object().into_iter().flatten() { o.insert(k.clone(), x.clone()); } }
                return;
            }
            if let Some(x) = o.get_mut("value") { fill_nodes(x, nodes); }
        }
        Value::Array(a) => for x in a { fill_nodes(x, nodes); },
        _ => {}
    }
}
fn dom_depth(p: &Value) -> Option<u64> { match p["serializationOptions"].get("maxDomDepth") { None => Some(0), Some(v) => v.as_u64() } }
/// `node_value` for a depth that a client chose; None = all of it
fn tree_value(d: &Document, n: NodeId, base: NodeId, depth: Option<u64>, ctx: &str, loader: u64) -> Res<Value> {
    use crate::cdp::{DEEPEST, levels, too_deep};
    if depth.is_none_or(|x| x > DEEPEST as u64 / 2) { let l = levels(d, n); if l > DEEPEST { return Err(E("unknown error", too_deep(l))); } }
    Ok(node_value(d, n, base, depth, ctx, loader))
}
/// `base` = what the frame adds to its node numbers. Calls itself for every level, see `tree_value`.
fn node_value(d: &Document, n: NodeId, base: NodeId, depth: Option<u64>, ctx: &str, loader: u64) -> Value {
    if n as usize >= d.nodes.len() { return json!({ "type": "node" }); }
    let mut v = Map::new();
    let kids = d.children(n).count();
    v.insert("childNodeCount".into(), json!(kids));
    let kind = match &d.node(n).data {
        NodeData::Document => 9,
        NodeData::Doctype { .. } => 10,
        NodeData::Fragment => 11,
        NodeData::ShadowRoot { open, .. } => { v.insert("mode".into(), json!(if *open { "open" } else { "closed" })); 11 }
        NodeData::Text(t) => { v.insert("nodeValue".into(), json!(t)); 3 }
        NodeData::Comment(t) => { v.insert("nodeValue".into(), json!(t)); 8 }
        NodeData::Pi { data, .. } => { v.insert("nodeValue".into(), json!(data)); 7 }
        NodeData::Element { name, attrs, shadow, .. } => {
            v.insert("localName".into(), json!(&*name.local));
            v.insert("namespaceURI".into(), json!(&*name.ns));
            v.insert("attributes".into(), Value::Object(attrs.iter().map(|a| (match &a.name.prefix { Some(p) => format!("{p}:{}", a.name.local), None => a.name.local.to_string() }, json!(&*a.value))).collect()));
            v.insert("shadowRoot".into(), if *shadow == NIL { Value::Null } else { node_value(d, *shadow, base, Some(0), ctx, loader) });
            1
        }
    };
    v.insert("nodeType".into(), json!(kind));
    if depth != Some(0) && kids > 0 { v.insert("children".into(), d.children(n).map(|k| node_value(d, k, base, depth.map(|x| x - 1), ctx, loader)).collect()); }
    json!({ "type": "node", "sharedId": format!("{ctx}.{loader}.{}", base + n), "value": v })
}
/// Innermost elements whose text matches.
/// The start node counts too. Hidden parts are not in the accessibility tree.
fn by_accessibility(d: &Document, root: NodeId, role: Option<&str>, name: Option<&str>) -> Vec<NodeId> {
    let hidden = |n: NodeId| matches!(d.tag(n), "head" | "script" | "style" | "template" | "noscript") || d.attr(n, "hidden").is_some() || d.attr(n, "aria-hidden") == Some("true")
        || d.attr(n, "style").is_some_and(|s| { let s = s.replace(' ', "").to_ascii_lowercase(); s.contains("display:none") || s.contains("visibility:hidden") });
    let plain = |r: &str| match r { "image" => "img".to_string(), "presentation" => "none".into(), r => r.to_ascii_lowercase() };
    let role = role.map(plain);
    let (mut out, mut stack) = (vec![], vec![root]);
    while let Some(n) = stack.pop() {
        if d.is_element(n) {
            if hidden(n) { continue; }
            let r = crate::cdp::ax_role(d, n);
            if role.as_ref().is_none_or(|x| *x == plain(&r)) && name.is_none_or(|x| crate::cdp::ax_name(d, n, &r) == x) { out.push(n); }
        }
        let k: Vec<_> = d.children(n).collect(); stack.extend(k.into_iter().rev());
    }
    out
}
fn prompt_kind(k: &str) -> usize { match k { "alert" => 0, "confirm" => 1, "prompt" => 2, _ => 3 } }
fn asks(r: &[Option<DialogRule>; 4]) -> bool { r.contains(&Some(DialogRule::Ask)) }
/// unhandledPromptBehavior -> rules. Without a word about beforeUnload the page may go.
fn prompt_rules(v: &Value) -> Res<[Option<DialogRule>; 4]> {
    let Some(o) = v.as_object() else { return bad("unhandledPromptBehavior must be a string or an object") };
    if let Some(k) = o.keys().find(|k| !matches!(&***k, "default" | "alert" | "confirm" | "prompt" | "beforeUnload" | "file")) { return bad(format!("unknown prompt type {k}")); }
    let one = |k: &str| Ok(match &v[k] {
        Value::Null => None,
        Value::String(s) => Some(match &**s { "accept" | "accept and notify" => DialogRule::Accept, "dismiss" | "dismiss and notify" => DialogRule::Dismiss, "ignore" => DialogRule::Ask, _ => return bad(format!("unknown unhandledPromptBehavior {s}")) }),
        _ => return bad("unhandledPromptBehavior must hold strings"),
    });
    let rest = one("default")?.or(Some(DialogRule::Dismiss));
    Ok([one("alert")?.or(rest), one("confirm")?.or(rest), one("prompt")?.or(rest), one("beforeUnload")?.or(rest.filter(|r| *r == DialogRule::Ask))])
}
fn stack_frames(s: &str) -> Vec<Value> {
    s.lines().filter_map(|l| {
        let l = l.trim().strip_prefix("at ")?;
        let (f, loc) = match l.rsplit_once(" (") { Some((f, r)) => (f, r.trim_end_matches(')')), None => ("", l) };
        let mut it = loc.rsplitn(3, ':');
        let (col, line, url) = (it.next()?.parse::<u64>().ok()?, it.next()?.parse::<u64>().ok()?, it.next()?);
        Some(json!({ "functionName": f, "url": url, "lineNumber": line.saturating_sub(1), "columnNumber": col.saturating_sub(1) }))
    }).collect()
}

// ---- network and cookies ----
const REQUEST: &str = "beforeRequestSent";
const RESPONSE: &str = "responseStarted";
const AUTH: &str = "authRequired";
const PHASES: &[&str] = &[REQUEST, RESPONSE, AUTH];
fn response_data(url: &str, status: u16, headers: &[(String, String)], mime: &str, from_cache: bool) -> Value {
    let len = headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-length")).and_then(|h| h.1.parse::<u64>().ok());
    let mut v = json!({ "url": url, "protocol": "", "status": status, "statusText": reason(status), "fromCache": from_cache, "headers": headers_out(headers), "mimeType": mime,
        "bytesReceived": 0, "headersSize": null, "bodySize": len, "content": { "size": len.unwrap_or(0) } });
    if status == 401 { let l = crate::auth::challenges(headers); if !l.is_empty() { v["authChallenges"] = l.iter().map(|(s, r)| json!({ "scheme": s, "realm": r })).collect(); } }
    v
}
fn status_in(p: &Value) -> Res<Option<u16>> { match &p["statusCode"] { Value::Null => Ok(None), v => v.as_u64().filter(|n| (100..1000).contains(n)).map(|n| Some(n as u16)).ok_or_else(|| E("invalid argument", "bad statusCode".into())) } }
/// "cookies" as text, made from name, value and the whole entry
fn cookies_in(p: &Value, f: impl Fn(&str, &str, &Value) -> String) -> Res<Option<Vec<String>>> {
    let a = match &p["cookies"] { Value::Null => return Ok(None), Value::Array(a) => a, _ => return bad("\"cookies\" must be an array") };
    a.iter().map(|c| {
        let (n, v) = (need_str(c, "name")?, bytes_in(&c["value"])?.unwrap_or_default()); let v = String::from_utf8_lossy(&v);
        // Selenium has no other way to send attributes than in the value: "1; Path=/"
        if !header_check::cookie_name(n) || !header_check::header_value(&v) || ["domain", "path", "sameSite"].iter().any(|k| c[*k].as_str().is_some_and(|x| !header_check::cookie_value(x))) { return bad(format!("bad cookie {n:?}")); }
        Ok(f(n, &v, c))
    }).collect::<Res<Vec<_>>>().map(Some)
}
/// "headers" and "cookies" of a changed response; None = as they came.
fn response_headers(p: &Value, r: &Req) -> Res<Option<Vec<(String, String)>>> {
    let mut headers = headers_in(p)?;
    let set = cookies_in(p, |n, v, c| {
        let mut s = format!("{n}={v}");
        for (k, name) in [("domain", "Domain"), ("path", "Path"), ("expiry", "Expires"), ("maxAge", "Max-Age"), ("sameSite", "SameSite")] { match &c[k] { Value::String(x) => s += &format!("; {name}={x}"), Value::Number(x) => s += &format!("; {name}={x}"), _ => {} } }
        for (k, name) in [("httpOnly", "HttpOnly"), ("secure", "Secure")] { if c[k] == true { s += "; "; s += name; } }
        s
    })?;
    if let Some(set) = set {
        let h = match &mut headers { Some(h) => h, None => headers.insert(headers_in(&r.response)?.unwrap_or_default()) };
        h.retain(|h| !h.0.eq_ignore_ascii_case("set-cookie"));
        h.extend(set.into_iter().map(|c| ("set-cookie".to_string(), c)));
    }
    Ok(headers)
}
fn sign_in(r: &Req, c: &Value) -> Res<InterceptAction> {
    if r.paused != Some(AUTH) { return bad("credentials fit only a request in phase authRequired"); }
    if c["type"] != "password" { return bad("credentials need type \"password\""); }
    let (user, password) = (need_str(c, "username")?.to_string(), need_str(c, "password")?.to_string());
    if !r.response["authChallenges"].as_array().into_iter().flatten().any(|c| c["scheme"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("basic"))) { return unsupported("the server does not offer HTTP Basic, and other ways to sign in are not supported"); }
    Ok(InterceptAction::Auth { user, password })
}
fn headers_out(h: &[(String, String)]) -> Value { h.iter().map(|(k, v)| json!({ "name": k, "value": { "type": "string", "value": v } })).collect() }
fn bytes_in(v: &Value) -> Res<Option<Vec<u8>>> {
    if v.is_null() { return Ok(None); }
    let s = need_str(v, "value")?;
    match v["type"].as_str() {
        Some("string") => Ok(Some(s.as_bytes().to_vec())),
        Some("base64") => B64.decode(s).map(Some).map_err(|e| E("invalid argument", format!("bad base64: {e}"))),
        _ => bad("bytes need type \"string\" or \"base64\""),
    }
}
fn headers_in(p: &Value) -> Res<Option<Vec<(String, String)>>> {
    let a = match &p["headers"] { Value::Null => return Ok(None), Value::Array(a) => a, _ => return bad("\"headers\" must be an array") };
    a.iter().map(|h| {
        let (n, v) = (need_str(h, "name")?, String::from_utf8_lossy(&bytes_in(&h["value"])?.unwrap_or_default()).into_owned());
        if header_check::token(n) && header_check::header_value(&v) && rl_engine::check_header(n, &v).is_ok() { Ok((n.to_string(), v)) } else { bad(format!("bad header {n:?}")) }
    }).collect::<Res<Vec<_>>>().map(Some)
}
fn check_filter(p: &Value) -> Res<()> { if p["filter"].is_null() || p["filter"].is_object() { Ok(()) } else { bad("\"filter\" must be an object") } }
fn check_pattern(x: &Value) -> Res<()> {
    match x["type"].as_str() {
        Some("string") => { let u = need_str(x, "pattern")?; if url::Url::parse(u).is_err() { return bad(format!("the URL pattern {u:?} is no address")); } }
        Some("pattern") => {
            for k in ["protocol", "hostname", "port", "pathname", "search"] { opt_str(x, k)?; }
            if x["port"].as_str().is_some_and(|p| !p.is_empty() && p.parse::<u16>().is_err()) { return bad(format!("bad port {} in a URL pattern", x["port"])); }
        }
        _ => return bad("a URL pattern needs type \"string\" or \"pattern\""),
    }
    Ok(())
}
fn reason(s: u16) -> &'static str { StatusCode::from_u16(s).ok().and_then(|s| s.canonical_reason()).unwrap_or("") }
fn url_matches(p: &Value, url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    if p["type"] == "string" { return p["pattern"].as_str().is_some_and(|x| url::Url::parse(x).map_or(x == url, |x| x == u)); }
    let eq = |k: &str, have: &str| p[k].as_str().is_none_or(|w| w.trim_end_matches(':').trim_start_matches('?') == have);
    eq("protocol", u.scheme()) && eq("hostname", u.host_str().unwrap_or("")) && eq("port", &u.port().map(|p| p.to_string()).unwrap_or_default())
        && p["pathname"].as_str().is_none_or(|w| w.trim_start_matches('/') == u.path().trim_start_matches('/')) && eq("search", u.query().unwrap_or(""))
}
fn same_site(c: &Cookie) -> String { c.same_site.as_deref().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "default".into()) }
fn cookie_out(c: &Cookie) -> Value {
    let mut v = json!({ "name": c.name, "value": { "type": "string", "value": c.value }, "domain": c.domain, "path": c.path, "size": c.name.len() + c.value.len(), "httpOnly": c.http_only, "secure": c.secure, "sameSite": same_site(c) });
    if let Some(e) = c.expires { v["expiry"] = json!(e as i64); }
    v
}
fn cookie_in(v: &Value) -> Res<Cookie> {
    let ss = match v["sameSite"].as_str() { None | Some("default") => None, Some("none") => Some("None".into()), Some("lax") => Some("Lax".into()), Some("strict") => Some("Strict".into()), Some(x) => return bad(format!("unknown sameSite {x}")) };
    let value = bytes_in(&v["value"])?.ok_or_else(|| E("invalid argument", "a cookie needs a value".into()))?;
    if !header_check::cookie_name(need_str(v, "name")?) || std::str::from_utf8(&value).is_ok_and(|x| !header_check::cookie_value(x)) || !header_check::cookie_value(opt_str(v, "path")?.unwrap_or("")) { return Err(E("unable to set cookie", "a cookie cannot hold line breaks or semicolons".into())); }
    if !v["expiry"].is_null() && !v["expiry"].is_u64() { return bad("\"expiry\" must be a positive integer"); }
    Ok(Cookie { name: need_str(v, "name")?.into(), value: String::from_utf8(value).map_err(|_| E("unable to set cookie", "the value is not text".into()))?, domain: need_str(v, "domain")?.into(),
        path: opt_str(v, "path")?.unwrap_or("/").into(), expires: v["expiry"].as_f64(), http_only: v["httpOnly"] == true, secure: v["secure"] == true, same_site: ss })
}
fn cookie_matches(c: &Cookie, f: &Value) -> bool {
    let Some(f) = f.as_object() else { return true };
    let have = cookie_out(c);
    f.iter().all(|(k, w)| if k == "value" { bytes_in(w).ok().flatten().is_some_and(|b| b == c.value.as_bytes()) } else { have.get(k) == Some(w) })
}

// ---- keys ----
fn modifiers(keys: &[String]) -> u32 { keys.iter().map(|k| match &*key_info(k).0 { "Alt" => 1, "Control" => 2, "Meta" => 4, "Shift" => 8, _ => 0 }).fold(0, |a, b| a | b) }
/// WebDriver key value -> (key, code, typed text)
fn key_info(v: &str) -> (String, String, Option<String>) {
    let c = v.chars().next().unwrap_or('\0');
    let named = |k: &str, code: &str| (k.to_string(), code.to_string(), None);
    match c {
        '\u{E001}' => named("Cancel", ""), '\u{E002}' => named("Help", "Help"), '\u{E003}' => named("Backspace", "Backspace"), '\u{E004}' => named("Tab", "Tab"),
        '\u{E006}' | '\n' | '\r' => ("Enter".into(), "Enter".into(), Some("\r".into())), '\u{E007}' => ("Enter".into(), "NumpadEnter".into(), Some("\r".into())),
        '\u{E008}' => named("Shift", "ShiftLeft"), '\u{E009}' => named("Control", "ControlLeft"), '\u{E00A}' => named("Alt", "AltLeft"), '\u{E03D}' => named("Meta", "MetaLeft"),
        '\u{E050}' => named("Shift", "ShiftRight"), '\u{E051}' => named("Control", "ControlRight"), '\u{E052}' => named("Alt", "AltRight"), '\u{E053}' => named("Meta", "MetaRight"),
        '\u{E00B}' => named("Pause", "Pause"), '\u{E00C}' => named("Escape", "Escape"), '\u{E00D}' | ' ' => (" ".into(), "Space".into(), Some(" ".into())),
        '\u{E00E}' | '\u{E054}' => named("PageUp", "PageUp"), '\u{E00F}' | '\u{E055}' => named("PageDown", "PageDown"), '\u{E010}' | '\u{E056}' => named("End", "End"), '\u{E011}' | '\u{E057}' => named("Home", "Home"),
        '\u{E012}' | '\u{E058}' => named("ArrowLeft", "ArrowLeft"), '\u{E013}' | '\u{E059}' => named("ArrowUp", "ArrowUp"), '\u{E014}' | '\u{E05A}' => named("ArrowRight", "ArrowRight"), '\u{E015}' | '\u{E05B}' => named("ArrowDown", "ArrowDown"),
        '\u{E016}' | '\u{E05C}' => named("Insert", "Insert"), '\u{E017}' | '\u{E05D}' => named("Delete", "Delete"),
        '\u{E01A}'..='\u{E023}' => { let d = char::from(b'0' + (c as u32 - 0xE01A) as u8); (d.into(), format!("Numpad{d}"), Some(d.into())) }
        '\u{E031}'..='\u{E03C}' => { let f = format!("F{}", c as u32 - 0xE030); (f.clone(), f, None) }
        _ => {
            let code = match c { 'a'..='z' | 'A'..='Z' => format!("Key{}", c.to_ascii_uppercase()), '0'..='9' => format!("Digit{c}"), '-' => "Minus".into(), '=' => "Equal".into(), ',' => "Comma".into(), '.' => "Period".into(),
                '/' => "Slash".into(), ';' => "Semicolon".into(), '\'' => "Quote".into(), '[' => "BracketLeft".into(), ']' => "BracketRight".into(), '\\' => "Backslash".into(), '`' => "Backquote".into(), _ => String::new() };
            (v.into(), code, Some(v.into()))
        }
    }
}

// ---- classic WebDriver HTTP ----
pub(crate) struct Registry { browser: Browser, sessions: Mutex<HashMap<String, Arc<Session>>> }
/// `/status`, `/session`, `/session/{id}`. A WebSocket to `/session` starts without a session, one to `/session/{id}` joins it.
impl Registry {
    pub(crate) fn new(browser: Browser) -> Arc<Self> { Arc::new(Self { browser, sessions: Mutex::default() }) }
    pub(crate) fn len(&self) -> usize { self.sessions.lock().unwrap().len() }
}
pub(crate) fn router(r: Arc<Registry>) -> Router {
    Router::new()
        .route("/status", get(|| async { Json(json!({ "value": { "ready": true, "message": "ready" } })) }))
        .route("/session", get(ws_new).post(http_new))
        .route("/session/{id}", delete(http_end).get(ws_join))
        .route("/session/{id}/{*rest}", any(http_command))
        .with_state(r)
}
fn http_error(s: StatusCode, error: &str, message: &str) -> Response { (s, Json(json!({ "value": { "error": error, "message": message, "stacktrace": "" } }))).into_response() }
async fn ws_new(State(r): State<Arc<Registry>>, Extension(g): Extension<Arc<Guard>>, ws: WebSocketUpgrade) -> Response { let b = r.browser.clone(); g.accept(ws, move |w, _| handle(w, b)) }
async fn ws_join(State(r): State<Arc<Registry>>, Extension(g): Extension<Arc<Guard>>, Path(id): Path<String>, ws: WebSocketUpgrade) -> Response {
    let Some(s) = r.sessions.lock().unwrap().get(&id).cloned() else { return http_error(StatusCode::NOT_FOUND, "invalid session id", &id) };
    if s.inner.lock().unwrap().out.is_some() { return http_error(StatusCode::CONFLICT, "unknown error", "the session already has a connection"); }
    g.accept(ws, move |w, _| async move { run(w, s.clone()).await; if !s.inner.lock().unwrap().active { r.sessions.lock().unwrap().remove(&id); } })
}
async fn http_new(State(r): State<Arc<Registry>>, h: HeaderMap, body: String) -> Response {
    let Ok(b) = serde_json::from_str::<Value>(&body) else { return http_error(StatusCode::BAD_REQUEST, "invalid argument", "the body is not JSON") };
    let s = Session::new(Some(r.browser.clone()));
    if let Err(e) = webdriver::check(&b["capabilities"]) { return webdriver::respond(Err(e)); }
    // A client that asked for the BiDi address hears of prompts by events, and they are answered at once as before.
    s.inner.lock().unwrap().classic.on = ![&b["capabilities"]["alwaysMatch"]].into_iter().chain(b["capabilities"]["firstMatch"].as_array().into_iter().flatten()).any(|c| c["webSocketUrl"] == true);
    match s.start(&b["capabilities"]).await {
        Ok(mut caps) => {
            let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
            let want = |k: &str| { let c = &b["capabilities"]; c["alwaysMatch"].get(k).or_else(|| c["firstMatch"].as_array().and_then(|a| a.iter().find_map(|m| m.get(k)))).cloned().unwrap_or(Value::Null) };
            webdriver::begin(&s, want, &mut caps);
            caps["webSocketUrl"] = json!(format!("ws://{host}/session/{}", s.id));
            r.sessions.lock().unwrap().insert(s.id.clone(), s.clone());
            Json(json!({ "value": { "sessionId": s.id, "capabilities": caps } })).into_response()
        }
        Err(e) => webdriver::respond(Err(e)),
    }
}
async fn http_command(State(r): State<Arc<Registry>>, Path((id, rest)): Path<(String, String)>, m: Method, body: String) -> Response {
    let Some(s) = r.sessions.lock().unwrap().get(&id).cloned() else { return http_error(StatusCode::NOT_FOUND, "invalid session id", &id) };
    let b = if m == Method::POST { match serde_json::from_str::<Value>(&body) { Ok(b) if b.is_object() => b, _ => return http_error(StatusCode::BAD_REQUEST, "invalid argument", "the body is not a JSON object") } } else { Value::Null };
    let last = m == Method::DELETE && rest == "window";
    let v = s.classic_command(m.as_str(), &rest, &b).await;
    // Closing the last window ends the session
    if last && v.as_ref().is_ok_and(|v| v.as_array().is_some_and(|a| a.is_empty())) { r.sessions.lock().unwrap().remove(&id); s.end().await; }
    webdriver::respond(v)
}
async fn http_end(State(r): State<Arc<Registry>>, Path(id): Path<String>) -> Response {
    let s = r.sessions.lock().unwrap().remove(&id);
    match s { Some(s) => { s.end().await; Json(json!({ "value": null })).into_response() } None => http_error(StatusCode::NOT_FOUND, "invalid session id", &id) }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn ask(s: &Arc<Session>, text: &str) -> Value {
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.on_message(text, &tx).await;
        serde_json::from_str(&rx.recv().await.unwrap()).unwrap()
    }
    async fn cmd(s: &Arc<Session>, m: &str, p: Value) -> Value { ask(s, &json!({ "id": 7, "method": m, "params": p }).to_string()).await }

    #[tokio::test]
    async fn dispatcher() {
        let s = Session::new(None);
        assert_eq!(ask(&s, "{oops").await["error"], "invalid argument");
        assert_eq!(ask(&s, r#"{"id":1,"method":"x"}"#).await["error"], "invalid argument");
        assert_eq!(cmd(&s, "session.status", json!({})).await["result"]["ready"], true);
        assert_eq!(cmd(&s, "browsingContext.getTree", json!({})).await["error"], "invalid session id");
        let r = cmd(&s, "session.new", json!({ "capabilities": {} })).await;
        assert_eq!((&r["type"], &r["id"], &r["result"]["capabilities"]["browserName"]), (&json!("success"), &json!(7), &json!("rlight")));
        assert_eq!(cmd(&s, "session.new", json!({ "capabilities": {} })).await["error"], "session not created");
        assert_eq!(cmd(&s, "browsingContext.getTree", json!({})).await["result"]["contexts"], json!([]));
        assert_eq!(cmd(&s, "browsingContext.close", json!({ "context": "x" })).await["error"], "no such frame");
        assert_eq!(cmd(&s, "foo.bar", json!({})).await["error"], "unknown command");
        assert_eq!(cmd(&s, "network.continueResponse", json!({ "request": "1" })).await["error"], "no such request");
        assert_eq!(cmd(&s, "network.addIntercept", json!({ "phases": ["responseStarted"] })).await["type"], "success");
        assert_eq!(cmd(&s, "network.failRequest", json!({ "request": "a.1" })).await["error"], "no such request");
        assert_eq!(cmd(&s, "script.evaluate", json!({ "expression": "1", "awaitPromise": true, "target": { "realm": "a.1.0" } })).await["error"], "no such frame");
        assert_eq!(cmd(&s, "session.end", json!({})).await["type"], "success");
        assert_eq!(cmd(&s, "session.subscribe", json!({ "events": ["log"] })).await["error"], "invalid session id");
    }
    #[test]
    fn prompt_behaviour() {
        use DialogRule::*;
        assert_eq!(prompt_rules(&json!({ "default": "dismiss and notify" })).unwrap(), [Some(Dismiss), Some(Dismiss), Some(Dismiss), None]);
        assert_eq!(prompt_rules(&json!({ "default": "ignore", "alert": "accept" })).unwrap(), [Some(Accept), Some(Ask), Some(Ask), Some(Ask)]);
        assert_eq!(prompt_rules(&json!({ "beforeUnload": "dismiss" })).unwrap()[3], Some(Dismiss));
        for v in [json!("x"), json!({ "default": "maybe" }), json!({ "popup": "accept" }), json!({ "default": 1 })] { assert_eq!(prompt_rules(&v).unwrap_err().0, "invalid argument", "{v}"); }
    }
    #[test]
    fn drops_single_contexts() {
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        let of = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut subs = vec![Sub { id: "s".into(), events: set(&["a", "b"]), contexts: of(&["1", "2"]), users: vec![] }];
        assert_eq!(drop_events(&mut subs, &set(&["a"]), &of(&["3"])).unwrap_err().0, "invalid argument");
        drop_events(&mut subs, &set(&["a"]), &of(&["1"])).unwrap();
        let has = |subs: &[Sub], e: &str, c: &str| subs.iter().any(|s| s.events.contains(e) && s.contexts.iter().any(|x| x == c));
        assert_eq!([has(&subs, "a", "1"), has(&subs, "a", "2"), has(&subs, "b", "1"), has(&subs, "b", "2")], [false, true, true, true]);
        drop_events(&mut subs, &set(&["a", "b"]), &of(&["2"])).unwrap();
        assert_eq!([has(&subs, "a", "2"), has(&subs, "b", "1"), has(&subs, "b", "2")], [false, true, false]);
    }
    #[test]
    fn cookies_of_a_changed_response() {
        let r = Req { response: json!({ "headers": headers_out(&[("X".into(), "1".into()), ("Set-Cookie".into(), "old=1".into())]) }), ..Default::default() };
        let p = json!({ "cookies": [{ "name": "a", "value": { "type": "string", "value": "b" }, "path": "/", "maxAge": 5, "secure": true }] });
        assert_eq!(response_headers(&p, &r).unwrap().unwrap(), [("X".to_string(), "1".to_string()), ("set-cookie".into(), "a=b; Path=/; Max-Age=5; Secure".into())]);
        assert!(response_headers(&json!({}), &r).unwrap().is_none());
    }
    #[tokio::test]
    async fn subscriptions() {
        let s = Session::new(None);
        cmd(&s, "session.new", json!({})).await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.inner.lock().unwrap().out = Some(tx);
        assert!(!s.emit_to("browsingContext.load", "c", "default", json!({})));
        assert_eq!(cmd(&s, "session.subscribe", json!({ "events": ["nope.x"] })).await["error"], "invalid argument");
        let id = cmd(&s, "session.subscribe", json!({ "events": ["browsingContext"] })).await["result"]["subscription"].clone();
        assert!(s.emit_to("browsingContext.load", "c", "default", json!({ "a": 1 })));
        let e: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(e, json!({ "type": "event", "method": "browsingContext.load", "params": { "a": 1 } }));
        assert!(!s.emit_to("log.entryAdded", "c", "default", json!({})));
        assert_eq!(cmd(&s, "session.unsubscribe", json!({ "subscriptions": [id] })).await["type"], "success");
        assert!(!s.emit_to("browsingContext.load", "c", "default", json!({})));
        assert_eq!(cmd(&s, "session.unsubscribe", json!({ "events": ["log.entryAdded"] })).await["error"], "invalid argument");
    }
    #[test]
    fn local_values() {
        let (mut refs, mut ch) = (vec![], false);
        let node = |s: &str| parse_shared(s, "ctx", 3);
        let v = encode_with(&json!({ "type": "object", "value": [["a", { "type": "number", "value": "NaN" }], ["n", { "sharedId": "ctx.3.42" }], ["h", { "handle": "0.5" }]] }), &node, &mut refs, &mut ch).unwrap();
        assert_eq!(v["v"][1], json!([{ "t": "string", "v": "n" }, { "t": "ref", "v": 0 }]));
        assert!(matches!(refs[0], Ref::Node(42)) && matches!(&refs[1], Ref::Handle(h) if h == "0.5") && !ch);
        assert_eq!(encode_with(&json!({ "sharedId": "ctx.2.42" }), &node, &mut refs, &mut ch).unwrap_err().0, "no such node");
        assert_eq!(encode_with(&json!({ "type": "number", "value": "1" }), &node, &mut refs, &mut ch).unwrap_err().0, "invalid argument");
        encode_with(&json!({ "type": "channel", "value": { "channel": "c" } }), &node, &mut refs, &mut ch).unwrap();
        assert!(ch);
    }
    #[test]
    fn remote_values() {
        assert_eq!(primitive(&json!({ "type": "number", "unserializableValue": "-0" })), json!({ "type": "number", "value": "-0" }));
        assert_eq!(primitive(&json!({ "type": "bigint", "unserializableValue": "12n" })), json!({ "type": "bigint", "value": "12" }));
        assert_eq!(primitive(&json!({ "type": "object", "subtype": "null", "value": null })), json!({ "type": "null" }));
        let mut v = json!({ "type": "array", "value": [{ "type": "node", "node": 0 }, { "type": "object", "value": [["k", { "type": "node", "node": 1 }]] }] });
        fill_nodes(&mut v, &[json!({ "type": "node", "sharedId": "a" }), json!({ "type": "node", "sharedId": "b" })]);
        assert_eq!((&v["value"][0]["sharedId"], &v["value"][1]["value"][0][1]["sharedId"]), (&json!("a"), &json!("b")));
        assert!(wrap("x => x // c").contains("(x => x // c\n)"));
    }
    #[test]
    fn nodes_and_text() {
        let mut d = Document::new();
        let (div, p) = (d.create_element("div"), d.create_element("p"));
        let t = d.create_text(" Hello\n World ");
        d.set_attr(p, "id", "x");
        d.append(DOC, div); d.append(div, p); d.append(p, t);
        let v = node_value(&d, div, 0, Some(1), "c", 1);
        assert_eq!((&v["value"]["localName"], &v["value"]["children"][0]["value"]["attributes"]["id"]), (&json!("div"), &json!("x")));
        assert!(v["value"]["children"][0]["value"].get("children").is_none());
        assert_eq!(v["sharedId"], json!(format!("c.1.{div}")));
    }
    #[test]
    fn network_and_cookies() {
        let p = json!({ "type": "pattern", "protocol": "https", "hostname": "a.com" });
        assert!(url_matches(&p, "https://a.com/x?y") && !url_matches(&p, "http://a.com/") && !url_matches(&p, "https://b.com/"));
        assert!(url_matches(&json!({ "type": "string", "pattern": "https://a.com" }), "https://a.com/"));
        let c = cookie_in(&json!({ "name": "n", "value": { "type": "string", "value": "v" }, "domain": "a.com", "sameSite": "lax", "expiry": 5 })).unwrap();
        assert!(cookie_matches(&c, &json!({ "name": "n", "sameSite": "lax", "value": { "type": "string", "value": "v" } })) && !cookie_matches(&c, &json!({ "domain": "b.com" })));
        assert_eq!(cookie_out(&c)["expiry"], 5);
        assert_eq!(key_info("\u{E009}").0, "Control");
        assert_eq!(modifiers(&["\u{E008}".into(), "\u{E009}".into()]), 10);
        assert_eq!(stack_frames("Error: x\n    at f (https://a.com/s.js:10:5)")[0]["lineNumber"], 9);
    }
    /// Drives the real engine, no sockets.
    #[tokio::test(flavor = "multi_thread")]
    async fn live_page() {
        let s = Session::new(Some(Browser::new(rl_engine::BrowserConfig { workers: 1, ..Default::default() }).unwrap()));
        let (tx, mut rx) = mpsc::unbounded_channel();
        s.inner.lock().unwrap().out = Some(tx);
        cmd(&s, "session.new", json!({})).await;
        cmd(&s, "session.subscribe", json!({ "events": ["browsingContext", "log", "script"] })).await;
        let tree = cmd(&s, "browsingContext.getTree", json!({})).await;
        let c = tree["result"]["contexts"][0]["context"].clone();
        let url = "data:text/html,<title>T</title><p id=a>One</p><p id=b>Two</p><script>console.log('hi',1)</script>";
        let r = cmd(&s, "browsingContext.navigate", json!({ "context": c, "url": url, "wait": "complete" })).await;
        assert!(r["result"]["navigation"].is_string(), "{r}");
        let t = json!({ "context": c });
        let ev = async |e: &str| { let r = cmd(&s, "script.evaluate", json!({ "expression": e, "awaitPromise": true, "target": t })).await; r["result"].clone() };
        assert_eq!(ev("Promise.resolve(6*7)").await["result"], json!({ "type": "number", "value": 42 }));
        assert_eq!(ev("({a:[1,null]})").await["result"], json!({ "type": "object", "value": [["a", { "type": "array", "value": [{ "type": "number", "value": 1 }, { "type": "null" }] }]] }));
        let r = ev("throw new Error('no')").await;
        assert_eq!((&r["type"], &r["exceptionDetails"]["exception"]["type"]), (&json!("exception"), &json!("error")), "{r}");
        let r = cmd(&s, "browsingContext.locateNodes", json!({ "context": c, "locator": { "type": "css", "value": "p" } })).await;
        assert_eq!(r["result"]["nodes"].as_array().unwrap().len(), 2, "{r}");
        let id = r["result"]["nodes"][1]["sharedId"].clone();
        let call = |f: &str, args: Value, own: &str| json!({ "functionDeclaration": f, "awaitPromise": true, "target": t, "arguments": args, "resultOwnership": own });
        let r = cmd(&s, "script.callFunction", call("e => e.id", json!([{ "sharedId": id }]), "none")).await;
        assert_eq!(r["result"]["result"]["value"], "b", "{r}");
        let r = cmd(&s, "script.callFunction", call("() => [document.querySelector('#b'), document.body]", json!([]), "none")).await;
        assert_eq!((&r["result"]["result"]["value"][0]["sharedId"], &r["result"]["result"]["value"][1]["value"]["localName"]), (&id, &json!("body")), "{r}");
        let r = cmd(&s, "script.callFunction", call("() => document.querySelector('#b')", json!([]), "root")).await;
        assert_eq!(r["result"]["result"]["sharedId"], id, "{r}");
        let h = r["result"]["result"]["handle"].clone();
        assert!(h.is_string());
        let r = cmd(&s, "script.callFunction", call("(e, send) => { send({ e }); return e.textContent }", json!([{ "handle": h }, { "type": "channel", "value": { "channel": "ch" } }]), "none")).await;
        assert_eq!(r["result"]["result"]["value"], "Two", "{r}");
        let mut seen = vec![];
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            let e: Value = serde_json::from_str(&e).unwrap();
            let m = e["method"].as_str().unwrap().to_string();
            if m == "log.entryAdded" { assert_eq!((&e["params"]["text"], &e["params"]["args"][1]), (&json!("hi 1"), &json!({ "type": "number", "value": 1 })), "{e}"); }
            let last = m == "script.message";
            if last { assert_eq!(e["params"]["data"]["value"][0][1]["sharedId"], id, "{e}"); }
            seen.push(m);
            if last { break; }
        }
        for m in ["browsingContext.contextCreated", "browsingContext.navigationStarted", "browsingContext.navigationCommitted", "browsingContext.domContentLoaded", "browsingContext.load", "log.entryAdded", "script.message"] { assert!(seen.iter().any(|x| x == m), "no {m} in {seen:?}"); }
        ev("window.SavedDate = Date; document.body.appendChild(document.createElement('iframe')); 1").await;
        let tree = cmd(&s, "browsingContext.getTree", json!({ "root": c })).await;
        let frame = &tree["result"]["contexts"][0]["children"][0]["context"];
        assert!(frame.is_string(), "{tree}");
        let r = cmd(&s, "browsingContext.locateNodes", json!({ "context": c, "locator": { "type": "context", "value": { "context": frame } } })).await;
        assert_eq!(r["result"]["nodes"][0]["value"]["localName"], "iframe", "{r}");
        for (zone, hour, utc) in [("Asia/Kolkata", 5, 18), ("America/New_York", 19, 5)] {
            let r = cmd(&s, "emulation.setTimezoneOverride", json!({ "contexts": [c], "timezone": zone })).await;
            assert_eq!(r["type"], "success", "{r}");
            assert_eq!(ev("new SavedDate(1970,0,1).getUTCHours()").await["result"]["value"], utc);
            assert_eq!(ev("new SavedDate(0).getHours()").await["result"]["value"], hour);
        }
        let r = cmd(&s, "emulation.setLocaleOverride", json!({ "contexts": [c], "locale": "de-DE" })).await;
        assert_eq!(r["type"], "success", "{r}");
        assert_eq!(ev("Intl.NumberFormat().resolvedOptions().locale").await["result"]["value"], "de-DE");
        // Input and a blocked request
        ev("document.body.innerHTML='<input id=i>';window.log=[];onclick=e=>log.push('click');document.querySelector('#i').focus()").await;
        let press = |v: &str| json!([{ "type": "keyDown", "value": v }, { "type": "keyUp", "value": v }]);
        for v in ["h", "\u{E008}"] { let r = cmd(&s, "input.performActions", json!({ "context": c, "actions": [{ "type": "key", "id": "k", "actions": press(v) }] })).await; assert_eq!(r["type"], "success", "{r}"); }
        let r = cmd(&s, "input.performActions", json!({ "context": c, "actions": [{ "type": "pointer", "id": "m", "actions": [{ "type": "pointerMove", "x": 5, "y": 5 }, { "type": "pointerDown", "button": 0 }, { "type": "pointerUp", "button": 0 }] }] })).await;
        assert_eq!(r["type"], "success", "{r}");
        assert_eq!(ev("document.querySelector('#i').value+log").await["result"]["value"], "hclick");
        assert!(cmd(&s, "network.addIntercept", json!({ "phases": ["beforeRequestSent"] })).await["result"]["intercept"].is_string());
        cmd(&s, "session.subscribe", json!({ "events": ["network"] })).await;
        assert_eq!(cmd(&s, "browsingContext.navigate", json!({ "context": c, "url": "http://example.test/", "wait": "none" })).await["type"], "success");
        let mut seen = vec![];
        while let Ok(Some(e)) = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
            let e: Value = serde_json::from_str(&e).unwrap();
            let m = e["method"].as_str().unwrap().to_string();
            if m == "network.beforeRequestSent" {
                assert_eq!(e["params"]["isBlocked"], true, "{e}");
                let r = cmd(&s, "network.provideResponse", json!({ "request": e["params"]["request"]["request"], "statusCode": 200, "headers": [{ "name": "content-type", "value": { "type": "string", "value": "text/html" } }], "body": { "type": "string", "value": "<h1>Fake</h1>" } })).await;
                assert_eq!(r["type"], "success", "{r}");
            }
            let last = m == "browsingContext.load" && e["params"]["context"] == c; // the frame above has its own
            seen.push(m);
            if last { break; }
        }
        assert_eq!(seen.iter().filter(|m| *m == "network.beforeRequestSent").count(), 1, "{seen:?}");
        assert!(seen.iter().any(|m| m == "network.responseCompleted"), "{seen:?}");
        assert_eq!(ev("document.querySelector('h1').textContent").await["result"]["value"], "Fake");
        cmd(&s, "session.end", json!({})).await;
    }
}
