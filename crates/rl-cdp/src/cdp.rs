//! CDP targets, sessions, event translation and method dispatch. No sockets here.
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use crate::header_check;
use futures::FutureExt;
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use rl_engine::*;
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Notify, broadcast, mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel}};

#[path = "lp/mod.rs"]
mod lp;
#[path = "webmcp.rs"]
mod webmcp;
#[path = "lp/settings.rs"]
mod lp_settings;

#[derive(Debug, Clone)]
pub struct CdpError { pub code: i64, pub message: String }
type Res<T = Value> = Result<T, CdpError>;
impl From<anyhow::Error> for CdpError { fn from(e: anyhow::Error) -> Self { err(format!("{e:#}")) } }
fn err(m: impl Into<String>) -> CdpError { CdpError { code: -32000, message: m.into() } }
fn bad(m: impl Into<String>) -> CdpError { CdpError { code: -32602, message: m.into() } }
fn unsup(m: &str) -> CdpError { err(format!("{m} is not supported")) }
fn no_method(m: &str) -> CdpError { CdpError { code: -32601, message: format!("'{m}' wasn't found") } }

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn wall() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) }
fn mono() -> f64 { static T: OnceLock<Instant> = OnceLock::new(); 1000.0 + T.get_or_init(Instant::now).elapsed().as_secs_f64() }
/// 32 hex digits, unique in this process and not guessable from outside.
fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: AtomicU64 = AtomicU64::new(1);
    let n = N.fetch_add(1, Relaxed);
    let h = |x: u64| { let mut h = std::collections::hash_map::RandomState::new().build_hasher(); h.write_u64(n ^ x); h.finish() };
    format!("{:016X}{:016X}", h(1), h(2))
}
fn s<'a>(p: &'a Value, k: &str) -> Option<&'a str> { p.get(k).and_then(Value::as_str) }
fn need<'a>(p: &'a Value, k: &str) -> Res<&'a str> { s(p, k).ok_or_else(|| bad(format!("Invalid parameters: {k}: string value expected"))) }
fn b(p: &Value, k: &str) -> bool { p.get(k).and_then(Value::as_bool).unwrap_or(false) }
fn f(p: &Value, k: &str) -> f64 { p.get(k).and_then(Value::as_f64).unwrap_or(0.0) }

/// `*` and `?` wildcards, as in Fetch and Network patterns.
pub fn glob(p: &str, t: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (p.chars().collect(), t.chars().collect());
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        if i < p.len() && p[i] == '*' { star = Some((i, j)); i += 1; }
        else if i < p.len() && (p[i] == '?' || p[i] == t[j]) { i += 1; j += 1; }
        else if let Some((si, sj)) = star { i = si + 1; j = sj + 1; star = Some((si, sj + 1)); }
        else { return false; }
    }
    p[i..].iter().all(|c| *c == '*')
}

// ---- id encoding: every id carries the document epoch, so ids from an old document never hit a node of the new one ----
pub fn enc_node(epoch: u64, n: NodeId) -> u64 { ((epoch - 1) << 32) + n as u64 + 1 }
pub fn dec_node(epoch: u64, id: u64) -> Option<NodeId> { if id == 0 || (id - 1) >> 32 != epoch - 1 { None } else { Some((id - 1) as u32) } }
fn enc_ctx(epoch: u64, w: u32) -> u64 { epoch * 100_000 + w as u64 + 1 }
fn dec_ctx(epoch: u64, id: u64) -> Option<u32> { if id == 0 || (id - 1) / 100_000 != epoch { None } else { Some(((id - 1) % 100_000) as u32) } }
/// Contexts of child frames have numbers from here on; `TState::below` tells which world of which frame each one is.
const BELOW: u32 = 50_000;
const GONE: u32 = u32::MAX;
fn enc_obj(epoch: u64, v: &mut Value) { if let Some(Value::String(o)) = v.get_mut("objectId") { *o = format!("{epoch}.{o}"); } }
fn dec_obj(epoch: u64, id: &str) -> Res<String> {
    match id.split_once('.') { Some((e, r)) if e.parse() == Ok(epoch) => Ok(r.into()), _ => Err(err("Could not find object with given id")) }
}
fn wrap_result(epoch: u64, v: &mut Value) {
    if let Some(r) = v.get_mut("result") { if let Value::Array(a) = r { for p in a { wrap_prop(epoch, p) } } else { enc_obj(epoch, r) } }
    if let Some(Value::Array(a)) = v.get_mut("internalProperties") { for p in a { wrap_prop(epoch, p) } }
    if let Some(e) = v.get_mut("exceptionDetails") {
        if e.get("exceptionId").is_none() { e["exceptionId"] = json!(1); }
        for k in ["lineNumber", "columnNumber"] { if e.get(k).is_none() { e[k] = json!(0); } }
        if e.get("text").is_none() { e["text"] = json!("Uncaught"); }
        if let Some(x) = e.get_mut("exception") { enc_obj(epoch, x) }
        let x = e.get("exception").cloned();
        if let Some(r) = v.get("result") { if r.is_null() { v["result"] = x.unwrap_or(json!({ "type": "undefined" })); } } else { v["result"] = x.unwrap_or(json!({ "type": "undefined" })); }
    }
}
fn wrap_prop(epoch: u64, p: &mut Value) { for k in ["value", "get", "set", "symbol"] { if let Some(v) = p.get_mut(k) { enc_obj(epoch, v) } } }

fn headers_json(h: &[(String, String)]) -> Value {
    let mut m = Map::new();
    for (k, v) in h {
        match m.get_mut(k) { Some(Value::String(o)) => { o.push_str(if k.eq_ignore_ascii_case("set-cookie") { "\n" } else { ", " }); o.push_str(v); } _ => { m.insert(k.clone(), json!(v)); } }
    }
    Value::Object(m)
}
fn headers_obj(v: Option<&Value>) -> Res<Vec<(String, String)>> {
    v.and_then(Value::as_object).ok_or_else(|| bad("Invalid parameters: headers: object expected"))?.iter().map(|(k, v)| {
        if !header_check::token(k) { return Err(bad("Invalid header name")); }
        let v = v.as_str().ok_or_else(|| bad("Invalid header value, string expected"))?;
        if header_check::header_value(v) && rl_engine::check_header(k, v).is_ok() { Ok((k.clone(), v.to_string())) } else { Err(bad("Invalid header value")) }
    }).collect()
}
fn headers_list(v: Option<&Value>) -> Res<Option<Vec<(String, String)>>> {
    let Some(v) = v else { return Ok(None) };
    v.as_array().ok_or_else(|| bad("Invalid parameters: headers: array expected"))?.iter().map(|h| {
        let (n, v) = (need(h, "name")?, need(h, "value")?);
        if header_check::token(n) && header_check::header_value(v) && rl_engine::check_header(n, v).is_ok() { Ok((n.to_string(), v.to_string())) } else { Err(bad(format!("Invalid header: {n}"))) }
    }).collect::<Res<Vec<_>>>().map(Some)
}
fn res_type(t: &str) -> &'static str {
    match t.to_ascii_lowercase().as_str() {
        "document" | "iframe" | "navigation" => "Document", "script" => "Script", "stylesheet" | "style" | "css" => "Stylesheet", "image" => "Image", "font" => "Font",
        "media" => "Media", "xhr" => "XHR", "fetch" => "Fetch", "websocket" => "WebSocket", "ping" | "beacon" => "Ping", "manifest" => "Manifest", "cspviolationreport" => "CSPViolationReport", _ => "Other",
    }
}
fn net_error(e: &str) -> String {
    if let Some(i) = e.find("net::ERR_") { return e[i..].split(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || c == '_')).next().unwrap_or("net::ERR_FAILED").into(); }
    let l = e.to_ascii_lowercase();
    let has = |w: &[&str]| w.iter().any(|x| l.contains(x));
    (if has(&["blocked", "private network", "not allowed", "robots"]) { "net::ERR_BLOCKED_BY_CLIENT" }
    else if has(&["dns", "resolve", "lookup"]) { "net::ERR_NAME_NOT_RESOLVED" }
    else if has(&["refused"]) { "net::ERR_CONNECTION_REFUSED" }
    else if has(&["timed out", "timeout"]) { "net::ERR_TIMED_OUT" }
    else if has(&["certificate", "tls", "ssl"]) { "net::ERR_CERT_INVALID" }
    else if has(&["redirect"]) { "net::ERR_TOO_MANY_REDIRECTS" }
    else if has(&["invalid url", "relative url"]) { "net::ERR_INVALID_URL" }
    else if has(&["abort", "cancel"]) { "net::ERR_ABORTED" }
    else if has(&["reset", "closed"]) { "net::ERR_CONNECTION_CLOSED" }
    else { "net::ERR_FAILED" }).into()
}
/// Chrome's form of an error: message, then one "    at" line per call frame. Clients cut the frames off by their number.
fn error_text(text: &str, stack: Option<&str>) -> (String, Vec<Value>) {
    let mut desc = text.trim_start_matches("Uncaught ").to_string();
    let mut frames = vec![];
    for l in stack.unwrap_or("").lines().skip(1) {
        let l = l.trim(); let at = l.strip_prefix("at ");
        let (func, loc) = match at.and_then(|a| a.strip_suffix(')')).and_then(|a| a.rsplit_once(" (")) { Some(x) => x, None => ("", at.unwrap_or(l)) };
        let mut it = loc.rsplitn(3, ':');
        let (Some(c), Some(n), Some(url)) = (it.next().and_then(|x| x.parse::<i64>().ok()), it.next().and_then(|x| x.parse::<i64>().ok()), it.next()) else { continue };
        desc.push_str(&format!("\n    at {}", at.unwrap_or(l)));
        frames.push(json!({ "functionName": func, "scriptId": "0", "url": url, "lineNumber": n - 1, "columnNumber": c - 1 }));
    }
    (desc, frames)
}
fn status_text(c: u16) -> &'static str { axum::http::StatusCode::from_u16(c).ok().and_then(|c| c.canonical_reason()).unwrap_or("") }
fn cookie_json(c: &Cookie) -> Value {
    let mut v = json!({ "name": c.name, "value": c.value, "domain": c.domain, "path": c.path, "expires": c.expires.unwrap_or(-1.0), "size": c.name.len() + c.value.len(),
        "httpOnly": c.http_only, "secure": c.secure, "session": c.expires.is_none(), "priority": "Medium", "sameParty": false, "sourceScheme": if c.secure { "Secure" } else { "NonSecure" }, "sourcePort": if c.secure { 443 } else { 80 } });
    if let Some(x) = &c.same_site { v["sameSite"] = json!(match x.to_ascii_lowercase().as_str() { "strict" => "Strict", "none" => "None", _ => "Lax" }); }
    v
}
fn parse_cookie(p: &Value, page_url: &str) -> Res<Cookie> {
    let name = need(p, "name")?.to_string(); let value = need(p, "value")?.to_string();
    if !header_check::cookie_name(&name) || !header_check::cookie_value(&value) || !header_check::cookie_value(s(p, "path").unwrap_or("")) { return Err(bad("Sanitizing cookie failed")); }
    let u = s(p, "url").filter(|u| !u.is_empty()).or(Some(page_url)).and_then(|u| url::Url::parse(u).ok());
    let domain = s(p, "domain").filter(|d| !d.is_empty()).map(str::to_string).or_else(|| u.as_ref().and_then(|u| u.host_str().map(str::to_string)))
        .ok_or_else(|| bad("At least one of the url or domain needs to be specified"))?;
    Ok(Cookie { name, value, domain, path: s(p, "path").filter(|x| !x.is_empty()).unwrap_or("/").into(),
        expires: p.get("expires").and_then(Value::as_f64).filter(|e| *e >= 0.0), http_only: b(p, "httpOnly"),
        secure: p.get("secure").and_then(Value::as_bool).unwrap_or_else(|| s(p, "url").is_some_and(|u| u.starts_with("https:"))), same_site: s(p, "sameSite").map(str::to_string) })
}
fn no_cookie(e: anyhow::Error) -> CdpError { bad(format!("Invalid cookie fields: {e}")) }
fn cookie_matches(c: &Cookie, u: &url::Url) -> bool {
    let host = u.host_str().unwrap_or(""); let d = c.domain.trim_start_matches('.');
    (host == d || (host.ends_with(d) && host[..host.len() - d.len()].ends_with('.')))
        && (u.path() == c.path || (u.path().starts_with(&c.path) && (c.path.ends_with('/') || u.path()[c.path.len()..].starts_with('/'))))
        && (!c.secure || u.scheme() == "https" || matches!(host, "localhost" | "127.0.0.1"))
}

// ---- targets ----
#[derive(Clone)]
struct Req { rid: String, url: String, method: String, kind: &'static str, hops: Vec<(String, u16)>, loader: String, post: Option<String>, headers: Value, resp: Option<Value>, mime: String }
#[derive(Clone)]
struct Hist { id: u64, url: String, title: String }
struct TState {
    /// Some client answers sign-ins
    signs_in: bool,
    url: String, title: String, epoch: u64, loader: String,
    /// Loader of the last document whose new contexts the clients have heard of. `loader` changes before those events go out.
    told: String,
    worlds: HashMap<String, u32>, next_world: u32, live: HashSet<u32>, persistent: HashSet<u32>, /** worlds of child frames that clients know, see `BELOW`; GONE = its document is gone */ below: Vec<u32>, /// Child frames as the events told of them
    frames: HashMap<u32, FrameInfo>, /// The page is quiet: frames that load now are quiet at once
    quiet: bool,
    lifecycle: Vec<(&'static str, f64)>, loads: u64, inflight: HashSet<u64>, quiet_since: Instant,
    reqs: HashMap<u64, Req>, rids: HashMap<String, u64>, last_loader_doc: String,
    hist: Vec<Hist>, hist_at: usize, hist_next: u64, hist_jump: Option<usize>,
    viewport: Viewport, headers: Vec<(String, String)>, /// See `Page::set_emulation`
    emulate: serde_json::Map<String, Value>, no_cache: bool, /// Page.reload with ignoreCache is on its way
    fresh: bool, clear_bg: bool, blocked: Vec<String>,
}
pub struct Tgt { pub id: String, tab: String, ctx: String, opener: Option<String>, page: Page, st: Mutex<TState>, sess: Mutex<Vec<Arc<Sess>>>, workers: Mutex<Vec<Arc<workers::Wkr>>>, dead: AtomicBool,
    /// Up to which event of the page the clients know, see `caught_up`
    told_to: tokio::sync::watch::Sender<u64> }

impl Tgt {
    /// Returns once the clients were told of all that has happened: what a script did comes before its answer, as in Chrome.
    async fn caught_up(&self) {
        let end = self.page.event_position(); if *self.told_to.borrow() >= end { return; }
        let _ = tokio::time::timeout(Duration::from_secs(1), self.told_to.subscribe().wait_for(|n| *n >= end)).await;
    }
    fn epoch(&self) -> u64 { lock(&self.st).epoch }
    fn info(&self, kind: &str) -> Value {
        let st = lock(&self.st);
        let attached = lock(&self.sess).iter().any(|x| if kind == "tab" { matches!(x.kind, Kind::Tab(_)) } else { matches!(x.kind, Kind::Page(_)) });
        let mut v = json!({ "targetId": if kind == "tab" { &self.tab } else { &self.id }, "type": kind, "title": if st.title.is_empty() { &st.url } else { &st.title }, "url": st.url,
            "attached": attached, "canAccessOpener": false, "browserContextId": self.ctx });
        if let Some(o) = &self.opener { v["openerId"] = json!(o); }
        v
    }
    pub fn http_info(&self, host: &str) -> Value {
        let st = lock(&self.st);
        json!({ "description": "", "id": self.id, "title": st.title, "type": "page", "url": st.url, "webSocketDebuggerUrl": format!("ws://{host}/devtools/page/{}", self.id) })
    }
    fn frame(&self) -> Value {
        let st = lock(&self.st);
        let origin = url::Url::parse(&st.url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
        let origin = if origin == "null" { "://".to_string() } else { origin };
        json!({ "id": self.id, "loaderId": st.loader, "url": st.url, "domainAndRegistry": "", "securityOrigin": origin, "mimeType": "text/html",
            "adFrameStatus": { "adFrameType": "none" }, "secureContextType": if st.url.starts_with("https") { "Secure" } else { "InsecureScheme" }, "crossOriginIsolatedContextType": "NotIsolated", "gatedAPIFeatures": [] })
    }
    fn ctx_event(&self, world: u32) -> Value {
        let st = lock(&self.st);
        let name = st.worlds.iter().find(|(_, w)| **w == world).map(|(n, _)| n.clone()).unwrap_or_default();
        let origin = url::Url::parse(&st.url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
        json!({ "context": { "id": enc_ctx(st.epoch, world), "origin": if origin == "null" { "://" } else { &origin }, "name": name, "uniqueId": format!("{}.{world}", st.epoch),
            "auxData": { "isDefault": world == MAIN_WORLD, "type": if world == MAIN_WORLD { "default" } else { "isolated" }, "frameId": self.id } } })
    }
    /// The context of a world in a child frame
    fn below_event(&self, f: &FrameInfo, world: u32) -> Value {
        let w = f.base >> 8 | world; let mut e = self.ctx_event(world); let mut st = lock(&self.st);
        let i = st.below.iter().position(|x| *x == w).unwrap_or_else(|| { st.below.push(w); st.below.len() - 1 });
        let c = &mut e["context"]; c["id"] = json!(enc_ctx(st.epoch, BELOW + i as u32)); c["uniqueId"] = json!(format!("{}.{w}", st.epoch)); c["origin"] = json!(if f.origin == "null" { "://" } else { &f.origin }); c["auxData"]["frameId"] = json!(frame_name(self, f.id));
        e
    }
    /// Tells the clients about a context in a child frame, each once.
    fn announce(&self, f: &FrameInfo, world: u32) -> Value { let e = self.below_event(f, world); for x in lock(&self.sess).iter() { if matches!(x.kind, Kind::Page(_)) { x.context(&e); } } e }
    /// The document of a child frame is gone, and its contexts with it.
    fn forget(&self, f: &FrameInfo) {
        if f.base == 0 { return; }
        let l: Vec<(u64, String)> = { let mut st = lock(&self.st); let ep = st.epoch; st.below.iter_mut().enumerate().filter(|(_, w)| **w >> 16 == f.base >> 24).map(|(i, w)| (enc_ctx(ep, BELOW + i as u32), format!("{ep}.{}", std::mem::replace(w, GONE)))).collect() };
        for (id, unique) in l { self.emit(|x| x.runtime && x.ctxs.contains(&id), "Runtime.executionContextDestroyed", json!({ "executionContextId": id, "executionContextUniqueId": unique })); for x in lock(&self.sess).iter() { lock(&x.flags).ctxs.remove(&id); } }
    }
    fn frame_life(&self, f: &FrameInfo, names: &[&str]) { let loader = loader_of(&lock(&self.st).loader, f); for n in names { self.emit(|x| x.lifecycle, "Page.lifecycleEvent", json!({ "frameId": frame_name(self, f.id), "loaderId": loader, "name": n, "timestamp": mono() })); } }
    fn frame_event(&self, f: &FrameInfo, step: FrameStep) {
        let id = frame_name(self, f.id); let old = if step == FrameStep::Started { None } else { lock(&self.st).frames.insert(f.id, f.clone()) };
        match step {
            FrameStep::Attached => {
                for x in lock(&self.sess).iter() { if matches!(x.kind, Kind::Page(_)) && { let mut g = lock(&x.flags); g.page && g.frames.insert(f.id) } { x.event("Page.frameAttached", json!({ "frameId": id, "parentFrameId": frame_name(self, f.parent.unwrap_or(0)) })); } }
                self.frame_life(f, &["init"]);
            }
            FrameStep::Started => self.emit(|x| x.page, "Page.frameStartedLoading", json!({ "frameId": id })),
            FrameStep::Navigated => {
                if let Some(o) = old.filter(|o| o.base != f.base) { self.forget(&o); }
                self.frame_life(f, &["init"]);
                self.emit(|x| x.page, "Page.frameNavigated", json!({ "frame": child_frame(self, f), "type": "Navigation" }));
                let mut l: Vec<u32> = lock(&self.st).persistent.iter().copied().collect(); l.sort(); l.insert(0, MAIN_WORLD); for w in l { self.announce(f, w); }
                self.frame_life(f, &["commit"]);
            }
            FrameStep::Moved => self.emit(|x| x.page, "Page.navigatedWithinDocument", json!({ "frameId": id, "url": f.url, "navigationType": "other" })),
            FrameStep::DomContentLoaded => self.frame_life(f, &["DOMContentLoaded"]),
            FrameStep::Load => { self.frame_life(f, &["load"]); if lock(&self.st).quiet { self.frame_life(f, &["networkAlmostIdle", "networkIdle"]); } }
            FrameStep::Stopped => self.emit(|x| x.page, "Page.frameStoppedLoading", json!({ "frameId": id })),
        }
    }
    fn frame_gone(&self, id: u32) {
        let Some(f) = lock(&self.st).frames.remove(&id) else { return }; self.emit(|x| x.page, "Page.frameDetached", json!({ "frameId": frame_name(self, id), "reason": "remove" }));
        for x in lock(&self.sess).iter() { lock(&x.flags).frames.remove(&id); } self.forget(&f);
    }
    /// The world with this context number
    fn world_of(&self, id: u64) -> Option<u32> { let st = lock(&self.st); dec_ctx(st.epoch, id).and_then(|w| if w >= BELOW { st.below.get((w - BELOW) as usize).copied().filter(|w| *w != GONE) } else { Some(w).filter(|w| st.live.contains(w)) }) }
    /// The child frames, or none while a dialog or a long script keeps the page busy: a client that connects then must not wait for it.
    async fn below(&self) -> Vec<FrameInfo> {
        if self.page.open_dialog().is_some() { return vec![]; }
        let l = tokio::time::timeout(Duration::from_secs(1), self.page.frames()).await.ok().and_then(Result::ok).unwrap_or_default(); l.into_iter().filter(|f| f.parent.is_some()).collect()
    }
    fn emit(&self, want: impl Fn(&Flags) -> bool, method: &str, params: Value) {
        for x in lock(&self.sess).iter() { if matches!(x.kind, Kind::Page(_)) && want(&lock(&x.flags)) { x.event(method, params.clone()); } }
    }
    /// Number of the isolated world with this name. A persistent one is announced again for every new document.
    fn world_named(&self, name: &str, persistent: bool) -> u32 {
        let mut st = lock(&self.st);
        let w = match st.worlds.get(name) { Some(w) => *w, None => { let w = st.next_world; st.next_world += 1; st.worlds.insert(name.into(), w); w } };
        if persistent { st.persistent.insert(w); }
        w
    }
    fn add_world(&self, name: &str) -> u32 {
        let w = self.world_named(name, false);
        if lock(&self.st).live.insert(w) { let e = self.ctx_event(w); self.emit(|f| f.runtime, "Runtime.executionContextCreated", e); }
        w
    }
    fn life(&self, name: &'static str) {
        let (loader, ts) = { let mut st = lock(&self.st); let ts = mono(); if st.lifecycle.iter().any(|l| l.0 == name) && !matches!(name, "init" | "commit") { return; } st.lifecycle.push((name, ts)); (st.loader.clone(), ts) };
        self.emit(|f| f.lifecycle, "Page.lifecycleEvent", json!({ "frameId": self.id, "loaderId": loader, "name": name, "timestamp": ts }));
    }
    fn has_fired(&self, name: &str) -> bool { lock(&self.st).lifecycle.iter().any(|l| l.0 == name) }
    fn dom_loaded(&self) { self.life("DOMContentLoaded"); self.emit(|f| f.page, "Page.domContentEventFired", json!({ "timestamp": mono() })); }
    fn loaded(&self) { lock(&self.st).loads += 1; self.life("load"); self.emit(|f| f.page, "Page.loadEventFired", json!({ "timestamp": mono() })); }
    fn idle(&self) {
        if lock(&self.st).lifecycle.iter().any(|l| l.0 == "networkIdle") { return; }
        self.life("networkAlmostIdle"); self.life("networkIdle"); let l: Vec<FrameInfo> = { let mut st = lock(&self.st); st.quiet = true; st.frames.values().cloned().collect() }; for f in l { self.frame_life(&f, &["networkAlmostIdle", "networkIdle"]); }
        self.emit(|f| f.page, "Page.frameStoppedLoading", json!({ "frameId": self.id }));
    }
    async fn call(&self, node: NodeId, func: &str, args: Vec<Value>, by_value: bool) -> Res {
        let o = self.page.runtime(RuntimeCmd::ResolveNode { node, world: MAIN_WORLD }).await?;
        let oid = s(remote(&o), "objectId").ok_or_else(|| err("Node with given id does not belong to the document"))?.to_string();
        let r = self.page.runtime(RuntimeCmd::CallFunctionOn { function: func.into(), this: Some(oid.clone()), args, return_by_value: by_value, await_promise: false, world: MAIN_WORLD }).await;
        let _ = self.page.runtime(RuntimeCmd::ReleaseObject { object_id: oid }).await;
        let r = r?;
        if let Some(e) = r.get("exceptionDetails") { return Err(err(e.pointer("/exception/description").or(e.get("text")).and_then(Value::as_str).unwrap_or("Script error").lines().next().unwrap_or(""))); }
        Ok(r.get("result").cloned().unwrap_or(Value::Null))
    }
    async fn call_value(&self, node: NodeId, func: &str, args: Vec<Value>) -> Res { Ok(self.call(node, func, args, true).await?.get("value").cloned().unwrap_or(Value::Null)) }
    async fn node_for(&self, raw_obj: &str) -> Res<NodeId> {
        let v = self.page.runtime(RuntimeCmd::NodeForObject { object_id: raw_obj.into() }).await?;
        [Some(&v), v.get("nodeId"), v.get("node"), v.pointer("/node/nodeId"), v.pointer("/result/value"), v.get("result")].into_iter().flatten()
            .find_map(Value::as_i64).filter(|n| *n >= 0).map(|n| n as NodeId).ok_or_else(|| err("Object id doesn't reference a Node"))
    }
    async fn node_of(&self, p: &Value) -> Res<NodeId> {
        let ep = self.epoch();
        for k in ["nodeId", "backendNodeId"] { if let Some(id) = p.get(k).and_then(Value::as_u64) { return dec_node(ep, id).ok_or_else(|| err("Could not find node with given id")); } }
        match s(p, "objectId") { Some(o) => self.node_for(&dec_obj(ep, o)?).await, None => Err(bad("Either nodeId, backendNodeId or objectId must be specified")) }
    }
    /// Nodes of a page array, which is released
    async fn nodes_in(&self, arr: &Value) -> Res<Vec<NodeId>> {
        let arr = s(arr, "objectId").ok_or_else(|| err("Query failed"))?.to_string();
        let props = self.page.runtime(RuntimeCmd::GetProperties { object_id: arr.clone(), own_only: true }).await?;
        let mut ids = vec![];
        for q in props.get("result").and_then(Value::as_array).into_iter().flatten() {
            if s(q, "name").is_none_or(|n| n.parse::<u32>().is_err()) { continue; }
            if let Some(o) = q.pointer("/value/objectId").and_then(Value::as_str) { ids.push(self.node_for(o).await?); let _ = self.page.runtime(RuntimeCmd::ReleaseObject { object_id: o.into() }).await; }
        }
        let _ = self.page.runtime(RuntimeCmd::ReleaseObject { object_id: arr }).await;
        Ok(ids)
    }
    async fn update_intercept(&self) -> Res<()> {
        let mut pats: Vec<String> = lock(&self.st).blocked.iter().map(|x| blocked_pat(x)).collect();
        for x in lock(&self.sess).iter() { if let Some(f) = &lock(&x.flags).fetch { pats.extend(f.iter().map(|p| p.0.clone())); } }
        if pats.iter().any(|p| p == "*") { pats = vec!["*".into()]; }
        self.page.set_intercept(if pats.is_empty() { None } else { Some(pats) }).await?;
        let auth: Vec<String> = lock(&self.sess).iter().filter_map(|x| { let f = lock(&x.flags); f.fetch.as_ref().filter(|_| f.sign_in).map(|l| l.iter().map(|p| p.0.clone()).collect::<Vec<_>>()) }).flatten().collect();
        if !auth.is_empty() || std::mem::take(&mut lock(&self.st).signs_in) { lock(&self.st).signs_in = !auth.is_empty(); self.page.set_intercept_responses((!auth.is_empty()).then_some(auth)).await?; }
        Ok(())
    }
    /// Without a listening session nobody can answer a dialog.
    /// Drags are held back for as long as one session asks for it.
    async fn update_drags(&self) { let on = lock(&self.sess).iter().any(|x| lock(&x.flags).drag); let _ = self.page.intercept_drags(on).await; }
    fn update_dialogs(&self) { if !lock(&self.sess).iter().any(|x| lock(&x.flags).page) { self.page.hold_dialogs(false); } }
    /// The session has no more interest: what waits for it goes on.
    async fn release(&self, x: &Sess) -> Res<()> {
        let held = { let mut f = lock(&x.flags); f.fetch = None; f.sign_in = false; std::mem::take(&mut f.held) };
        self.update_intercept().await?;
        for id in held { self.page.resolve_request(id, InterceptAction::Continue { url: None, method: None, headers: None, body: None }); }
        Ok(())
    }
    async fn update_headers(&self) -> Res<()> {
        let h = { let st = lock(&self.st); let mut h = st.headers.clone();
            if st.no_cache || st.fresh { h.push(("Cache-Control".into(), "no-cache".into())); h.push(("Pragma".into(), "no-cache".into())); }
            h };
        self.page.set_extra_headers(h).await?;
        Ok(())
    }
    async fn not_fresh(&self) { let was = std::mem::take(&mut lock(&self.st).fresh); if was { let _ = self.update_headers().await; } }
    /// Refreshes the cached title; used after load.
    async fn refresh_title(&self) { if let Ok(t) = self.page.title().await { let mut st = lock(&self.st); let i = st.hist_at; if let Some(h) = st.hist.get_mut(i) { h.title = t.clone(); } st.title = t; } }
}
const TYPES: &[&str] = &["Document", "Stylesheet", "Image", "Media", "Font", "Script", "TextTrack", "XHR", "Fetch", "Prefetch", "EventSource", "WebSocket", "Manifest", "SignedExchange", "Ping", "CSPViolationReport", "Preflight", "FedCM", "Other"];
const REASONS: &[&str] = &["Failed", "Aborted", "TimedOut", "AccessDenied", "ConnectionClosed", "ConnectionReset", "ConnectionRefused", "ConnectionAborted", "ConnectionFailed", "NameNotResolved", "InternetDisconnected", "AddressUnreachable", "BlockedByClient", "BlockedByResponse"];
/// ConnectionRefused -> CONNECTION_REFUSED, as in net::ERR_CONNECTION_REFUSED
fn snake(r: &str) -> String { r.char_indices().flat_map(|(i, c)| (i > 0 && c.is_ascii_uppercase()).then_some('_').into_iter().chain([c.to_ascii_uppercase()])).collect() }
fn blocked_pat(x: &str) -> String { if x.contains('*') { x.into() } else { format!("*{x}*") } }
fn remote(v: &Value) -> &Value { v.get("object").or_else(|| v.get("result")).unwrap_or(v) }

// ---- sessions ----
#[path = "cdp_workers.rs"]
mod workers;
enum Kind { Browser, Tab(Arc<Tgt>), Page(Arc<Tgt>), Worker(Arc<Tgt>, Arc<workers::Wkr>) }
#[derive(Default)]
struct Flags { page: bool, runtime: bool, network: bool, lifecycle: bool, log: bool, dom: bool, webmcp: bool, drag: bool, fetch: Option<Vec<(String, Option<String>)>>, /// Requests that wait for this session
    held: Vec<u64>, /** Fetch.enable with handleAuthRequests */ sign_in: bool, groups: HashMap<String, Vec<String>>, /// Child frames and their contexts that this client has heard of
    frames: HashSet<u32>, ctxs: HashSet<u64>, touch: Option<(f64, f64, bool)> }
#[derive(Clone)]
struct Auto { filter: Filter, wait: bool }
pub struct Sess {
    id: String, parent: String, kind: Kind, out: UnboundedSender<String>,
    flags: Mutex<Flags>, auto_attach: Mutex<Option<Auto>>, children: Mutex<HashSet<String>>,
    waiting: AtomicBool, resume: Notify, cast: Mutex<Option<tokio::task::JoinHandle<()>>>, cast_ack: Notify,
    /// Input events are answered in the order they came in
    input: tokio::sync::Mutex<()>,
    /// Nodes this client was sent, and results of DOM.performSearch
    known: Mutex<crate::known_nodes::Known>, searches: Mutex<HashMap<String, Vec<NodeId>>>,
}
impl Sess {
    fn new(id: String, parent: String, kind: Kind, out: UnboundedSender<String>, waiting: bool) -> Arc<Self> {
        Arc::new(Sess { id, parent, kind, out, flags: Default::default(), auto_attach: Mutex::new(None), children: Default::default(), waiting: AtomicBool::new(waiting), resume: Notify::new(), cast: Mutex::new(None), cast_ack: Notify::new(), input: Default::default(), known: Default::default(), searches: Default::default() })
    }
    /// Runtime.executionContextCreated for a child frame, once for each context
    fn context(&self, e: &Value) { let id = e["context"]["id"].as_u64().unwrap_or(0); if { let mut f = lock(&self.flags); f.runtime && f.ctxs.insert(id) } { self.event("Runtime.executionContextCreated", e.clone()); } }
    fn event(&self, method: &str, params: Value) { send(&self.out, &self.id, json!({ "method": method, "params": params })); }
    fn tgt(&self) -> Option<&Arc<Tgt>> { match &self.kind { Kind::Page(t) | Kind::Tab(t) | Kind::Worker(t, _) => Some(t), Kind::Browser => None } }
}
impl Drop for Sess { fn drop(&mut self) { if let Some(h) = lock(&self.cast).take() { h.abort(); } } }
fn send(out: &UnboundedSender<String>, sid: &str, mut v: Value) { if !sid.is_empty() { v["sessionId"] = json!(sid); } let _ = out.send(v.to_string()); }

#[derive(Clone, Debug)]
pub struct Filter(Vec<(Option<String>, bool)>);
impl Filter {
    pub fn parse(v: Option<&Value>) -> Self {
        match v.and_then(Value::as_array) {
            Some(a) => Filter(a.iter().map(|e| (s(e, "type").map(str::to_string), b(e, "exclude"))).collect()),
            None => Filter(vec![(Some("browser".into()), true), (Some("tab".into()), true), (None, false)]),
        }
    }
    pub fn allows(&self, kind: &str) -> bool { self.0.iter().find(|(t, _)| t.as_deref().is_none_or(|t| t == kind)).is_some_and(|(_, ex)| !ex) }
}

// ---- server ----
pub struct Server { browser: Option<Browser>, targets: Mutex<Vec<Arc<Tgt>>>, contexts: Mutex<HashMap<String, Context>>, conns: Mutex<Vec<Weak<Conn>>>, default_ctx: String, pub browser_id: String, first: tokio::sync::Mutex<bool>, ua: Mutex<Option<String>>, /// Browser context -> the session that takes its downloads
    downloads: Mutex<HashMap<String, lp_settings::Rule>>, /// Set when Browser.close may end the server: tells how many WebDriver clients there are, given the number of DevTools clients
    closes: std::sync::OnceLock<Box<dyn Fn(usize) -> usize + Send + Sync>>, pub end: Notify }
impl Server {
    pub fn new(browser: Option<Browser>) -> Arc<Self> {
        mono();
        Arc::new(Server { browser, targets: Default::default(), contexts: Default::default(), conns: Default::default(), default_ctx: new_id(), browser_id: new_id(), first: tokio::sync::Mutex::new(false), ua: Mutex::new(None), downloads: Default::default(), closes: Default::default(), end: Notify::new() })
    }
    /// Browser.close ends the server when nobody else has a page open there.
    pub fn closes(&self, webdriver: impl Fn(usize) -> usize + Send + Sync + 'static) { let _ = self.closes.set(Box::new(webdriver)); }
    fn browser(&self) -> Res<&Browser> { self.browser.as_ref().ok_or_else(|| err("No browser")) }
    pub fn targets(&self) -> Vec<Arc<Tgt>> { lock(&self.targets).clone() }
    pub fn target(&self, id: &str) -> Option<Arc<Tgt>> { lock(&self.targets).iter().find(|t| t.id == id || t.tab == id).cloned() }
    fn conns(&self) -> Vec<Arc<Conn>> { let mut c = lock(&self.conns); c.retain(|w| w.strong_count() > 0); c.iter().filter_map(Weak::upgrade).collect() }
    fn ctx(&self, id: Option<&str>) -> Res<(String, Context)> {
        match id {
            None => Ok((self.default_ctx.clone(), self.browser()?.default_context())),
            Some(i) if i == self.default_ctx || i.is_empty() => Ok((self.default_ctx.clone(), self.browser()?.default_context())),
            Some(i) => lock(&self.contexts).get(i).map(|c| (i.to_string(), c.clone())).ok_or_else(|| err(format!("Failed to find browser context with id {i}"))),
        }
    }
    /// Like Chrome, a fresh browser has one blank page.
    pub async fn ensure_page(self: &Arc<Self>) {
        let mut done = self.first.lock().await;
        if *done { return; }
        *done = true;
        if self.targets().is_empty() { if let Err(e) = self.create_target(None, "about:blank", None, None).await { eprintln!("cannot open the first page: {}", e.message); } }
    }
    pub async fn version_info(&self) -> Value {
        let mut ua = self.browser.as_ref().and_then(|b| b.config().user_agent.clone());
        if ua.is_none() { ua = lock(&self.ua).clone(); }
        if ua.is_none() { if let Some(t) = self.targets().first() {
            // a busy page must not hold up the answer
            ua = tokio::time::timeout(Duration::from_millis(500), t.page.eval("navigator.userAgent")).await.ok().and_then(Result::ok).and_then(|v| v.as_str().map(str::to_string));
            lock(&self.ua).clone_from(&ua);
        } }
        let ua = ua.unwrap_or_else(|| "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36".into());
        let ver = ua.split("Chrome/").nth(1).and_then(|x| x.split(' ').next()).unwrap_or("143.0.0.0").to_string();
        json!({ "protocolVersion": "1.3", "product": format!("HeadlessChrome/{ver}"), "revision": concat!("rlight-", env!("CARGO_PKG_VERSION")), "userAgent": ua, "jsVersion": "15.8" })
    }
    pub async fn create_target(self: &Arc<Self>, ctx: Option<&str>, url: &str, viewport: Option<Viewport>, opener: Option<String>) -> Res<Arc<Tgt>> { self.create_target_with(ctx, url, viewport, opener, None).await }
    async fn create_target_with(self: &Arc<Self>, ctx: Option<&str>, url: &str, viewport: Option<Viewport>, opener: Option<String>, over: Option<Arc<Overrides>>) -> Res<Arc<Tgt>> {
        let (cid, c) = self.ctx(ctx)?;
        let page = c.new_dialog_page(PageOptions { viewport, init_scripts: vec![] }).await?;
        let events = page.events();
        let st = TState { signs_in: false, url: "about:blank".into(), title: String::new(), epoch: 1, loader: new_id(), told: String::new(), worlds: HashMap::new(), next_world: 1, live: HashSet::from([MAIN_WORLD]), below: vec![], frames: HashMap::new(), quiet: false, persistent: HashSet::new(),
            lifecycle: ["init", "commit", "DOMContentLoaded", "load", "networkAlmostIdle", "networkIdle"].map(|n| (n, mono())).to_vec(), loads: 1, inflight: HashSet::new(), quiet_since: Instant::now(),
            reqs: HashMap::new(), rids: HashMap::new(), last_loader_doc: String::new(), hist: vec![Hist { id: 1, url: "about:blank".into(), title: String::new() }], hist_at: 0, hist_next: 2, hist_jump: None,
            viewport: viewport.unwrap_or_default(), headers: vec![], emulate: Default::default(), no_cache: false, fresh: false, clear_bg: false, blocked: vec![] };
        let t = Arc::new(Tgt { id: new_id(), tab: new_id(), ctx: cid, opener, page, st: Mutex::new(st), sess: Mutex::new(vec![]), workers: Default::default(), dead: AtomicBool::new(false), told_to: Default::default() });
        if over.is_some() { t.page.set_overrides(over); }
        let taker = lock(&self.downloads).get(&t.ctx).cloned();
        if let Some(r) = taker { lp_settings::take_downloads(&t, r); }
        lock(&self.targets).push(t.clone());
        tokio::spawn(pump(self.clone(), t.clone(), events));
        for c in self.conns() { c.target_created(&t); }
        if !url.is_empty() && url != "about:blank" {
            let (t, url) = (t.clone(), url.to_string());
            tokio::spawn(async move {
                // a debugger that asked to wait must be able to set things up first
                let waiting: Vec<_> = lock(&t.sess).iter().filter(|x| x.waiting.load(Relaxed)).cloned().collect();
                for x in waiting { while x.waiting.load(Relaxed) && !x.out.is_closed() { let _ = tokio::time::timeout(Duration::from_millis(200), x.resume.notified()).await; } }
                let _ = navigate(&t, &url, vec![], None).await;
            });
        }
        Ok(t)
    }
    pub async fn close_target(self: &Arc<Self>, t: &Arc<Tgt>) {
        if t.dead.swap(true, Relaxed) { return; }
        self.forget(t);
        let _ = t.page.close().await;
    }
    fn forget(&self, t: &Arc<Tgt>) {
        t.dead.store(true, Relaxed);
        { let mut l = lock(&self.targets); let n = l.len(); l.retain(|x| !Arc::ptr_eq(x, t)); if l.len() == n { return; } }
        lock(&t.sess).clear();
        for c in self.conns() { c.target_gone(t); }
    }
    fn info_changed(&self, t: &Arc<Tgt>) {
        for c in self.conns() { c.discovered(["tab", "page"], |k| ("Target.targetInfoChanged", json!({ "targetInfo": t.info(k) }))); }
    }
}

async fn navigate(t: &Arc<Tgt>, url: &str, headers: Vec<(String, String)>, html: Option<String>) -> Res {
    let mut rx = t.page.events();
    let (page, u) = (t.page.clone(), url.to_string());
    let mut h = tokio::spawn(async move { page.goto(&u, NavOptions { wait_until: WaitUntil::Commit, timeout: Duration::from_secs(120), headers, html, ..Default::default() }).await });
    let mut loader = None;
    let mut open = true;
    let r = loop {
        tokio::select! {
            r = &mut h => break r,
            e = rx.recv(), if open => match e { Ok(e) => if let PageEvent::NavigationStarted { loader_id, .. } = &*e { loader.get_or_insert(*loader_id); }, Err(broadcast::error::RecvError::Closed) => open = false, _ => {} }
        }
    };
    while let Ok(e) = rx.try_recv() { if let PageEvent::NavigationStarted { loader_id, .. } = &*e { loader.get_or_insert(*loader_id); } }
    let mut v = json!({ "frameId": t.id });
    if let Some(l) = loader { v["loaderId"] = json!(loader_str(l)); }
    match r { Ok(Ok(_)) => {} Ok(Err(e)) => v["errorText"] = json!(net_error(&format!("{e:#}").replace(url, ""))), Err(_) => return Err(CdpError { code: -32603, message: "Navigation crashed".into() }) }
    Ok(v)
}
fn loader_str(l: u64) -> String { format!("{l:032X}") }

/// Translates engine events of one page for all sessions attached to it.
async fn pump(srv: Arc<Server>, t: Arc<Tgt>, mut rx: rl_engine::events::Receiver<Arc<PageEvent>>) {
    t.told_to.send_replace(rx.position());
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let quiet = { let st = lock(&t.st); st.lifecycle.iter().any(|l| l.0 == "load") && !st.lifecycle.iter().any(|l| l.0 == "networkIdle") };
        let e = tokio::select! {
            e = rx.recv() => match e { Ok(e) => e, Err(broadcast::error::RecvError::Lagged(n)) => { eprintln!("slow DevTools client: {n} page events dropped"); t.told_to.send_replace(rx.position()); continue; } Err(_) => break },
            _ = tick.tick(), if quiet => { let idle = { let st = lock(&t.st); st.inflight.is_empty() && st.quiet_since.elapsed() >= Duration::from_millis(500) }; if idle { t.idle(); } continue; }
        };
        if matches!(*e, PageEvent::Closed) { break; }
        on_event(&srv, &t, &e); t.told_to.send_replace(rx.position());
    }
    srv.forget(&t);
}

fn on_event(srv: &Arc<Server>, t: &Arc<Tgt>, e: &PageEvent) {
    let fid = &t.id;
    match e {
        PageEvent::NavigationStarted { url, loader_id } => {
            { let mut st = lock(&t.st); st.inflight.clear(); st.quiet_since = Instant::now(); }
            t.emit(|f| f.page, "Page.frameStartedNavigating", json!({ "frameId": fid, "url": url, "loaderId": loader_str(*loader_id), "navigationType": "differentDocument" }));
            t.emit(|f| f.page, "Page.frameStartedLoading", json!({ "frameId": fid }));
        }
        PageEvent::Navigated { url, loader_id } => {
            let worlds: Vec<u32> = {
                let mut st = lock(&t.st);
                st.epoch += 1; st.below.clear(); st.frames.clear(); st.quiet = false; st.url = url.clone(); st.title.clear(); st.loader = loader_str(*loader_id); st.lifecycle.clear(); st.quiet_since = Instant::now();
                let keep = st.loader.clone(); // drop bookkeeping of the old document's requests
                st.reqs.retain(|_, r| r.loader == keep); let left: HashSet<u64> = st.reqs.keys().copied().collect(); st.rids.retain(|_, i| left.contains(i));
                let mut w: Vec<u32> = st.persistent.iter().copied().collect(); w.sort(); w.insert(0, MAIN_WORLD);
                st.live = w.iter().copied().collect();
                match st.hist_jump.take() {
                    Some(i) if i < st.hist.len() => { st.hist_at = i; st.hist[i].url = url.clone(); }
                    _ => push_hist(&mut st, url),
                }
                w
            };
            t.life("init");
            t.emit(|f| f.runtime, "Runtime.executionContextsCleared", json!({}));
            t.emit(|f| f.page, "Page.frameNavigated", json!({ "frame": t.frame(), "type": "Navigation" }));
            t.emit(|f| f.dom, "DOM.documentUpdated", json!({}));
            for w in worlds { let c = t.ctx_event(w); t.emit(|f| f.runtime, "Runtime.executionContextCreated", c); }
            lock(&t.st).told = loader_str(*loader_id);
            t.life("commit");
            for x in lock(&t.sess).iter() { let mut f = lock(&x.flags); f.groups.clear(); f.frames.clear(); f.ctxs.clear(); }
            srv.info_changed(t);
        }
        PageEvent::NavigatedWithinDocument { url } => {
            { let mut st = lock(&t.st); match st.hist_jump.take() { Some(i) if i < st.hist.len() => { st.hist_at = i; st.hist[i].url = url.clone(); } _ => if st.url != *url { push_hist(&mut st, url); } } st.url = url.clone(); }
            t.emit(|f| f.page, "Page.navigatedWithinDocument", json!({ "frameId": fid, "url": url, "navigationType": "other" }));
            srv.info_changed(t);
        }
        PageEvent::Frame { frame, step } => t.frame_event(frame, *step),
        PageEvent::FrameDetached { id } => t.frame_gone(*id),
        PageEvent::DomContentLoaded => t.dom_loaded(),
        PageEvent::Load => {
            t.loaded(); lock(&t.st).quiet_since = Instant::now();
            let (t, srv) = (t.clone(), srv.clone());
            tokio::spawn(async move { t.not_fresh().await; t.refresh_title().await; srv.info_changed(&t); });
        }
        PageEvent::Settled => { if lock(&t.st).lifecycle.iter().any(|l| l.0 == "load") { t.idle(); } }
        PageEvent::ContextCreated { world } => { if lock(&t.st).live.insert(*world) { let c = t.ctx_event(*world); t.emit(|f| f.runtime, "Runtime.executionContextCreated", c); } }
        PageEvent::Request { id, loader_id, url, method, headers, body, resource_type } => {
            let kind = res_type(resource_type);
            let (r, redirect, doc_url) = {
                let mut st = lock(&t.st);
                let old = st.reqs.get(id).cloned();
                let loader = loader_str(*loader_id);
                let rid = match &old { Some(o) => o.rid.clone(), None if kind == "Document" && st.last_loader_doc != loader => { st.last_loader_doc = loader.clone(); loader.clone() } None => format!("{}.{id}", t.page.id()) };
                let r = Req { rid: rid.clone(), url: url.clone(), method: method.clone(), kind, hops: vec![], loader, post: body.clone(), headers: headers_json(headers), resp: None, mime: String::new() };
                st.reqs.insert(*id, r.clone()); st.rids.insert(rid, *id); st.inflight.insert(*id); st.quiet_since = Instant::now();
                let doc = if r.rid == r.loader { url.clone() } else { st.url.clone() };
                (r, old.and_then(|o| o.resp), doc)
            };
            let mut p = json!({ "requestId": r.rid, "loaderId": r.loader, "documentURL": doc_url, "request": req_json(&r), "timestamp": mono(), "wallTime": wall(),
                "initiator": { "type": if kind == "Document" { "other" } else { "parser" } }, "redirectHasExtraInfo": false, "type": kind, "frameId": fid, "hasUserGesture": false });
            if let Some(x) = redirect { p["redirectResponse"] = x; }
            t.emit(|f| f.network, "Network.requestWillBeSent", p);
        }
        PageEvent::RequestHeaders { .. } => {}
        PageEvent::Redirected { id, hops } => if let Some(r) = lock(&t.st).reqs.get_mut(id) { r.hops = hops.clone(); },
        PageEvent::Response { id, url, status, headers, mime, from_cache } => {
            let resp = json!({ "url": url, "status": status, "statusText": status_text(*status), "headers": headers_json(headers), "mimeType": mime, "charset": "", "connectionReused": false, "connectionId": 0,
                "fromDiskCache": from_cache, "fromServiceWorker": false, "fromPrefetchCache": false, "encodedDataLength": 0, "protocol": "http/1.1", "securityState": if url.starts_with("https") { "secure" } else { "insecure" } });
            let mut r = { let mut st = lock(&t.st); st.quiet_since = Instant::now(); match st.reqs.get_mut(id) { Some(r) => { r.resp = Some(resp.clone()); r.mime = mime.clone(); r.clone() } None => return } };
            // The engine follows redirects inside one request and tells of them with the answer.
            let hops = std::mem::take(&mut r.hops); if !hops.is_empty() { if let Some(x) = lock(&t.st).reqs.get_mut(id) { x.url = url.clone(); x.hops.clear(); } }
            for (i, (from, status)) in hops.iter().enumerate() {
                let to = hops.get(i + 1).map_or(url, |h| &h.0); r.url = to.clone();
                let hop = json!({ "url": from, "status": status, "statusText": status_text(*status), "headers": { "location": to }, "mimeType": "", "charset": "", "connectionReused": false, "connectionId": 0, "fromDiskCache": false, "fromServiceWorker": false, "encodedDataLength": 0, "protocol": "http/1.1", "securityState": "neutral" });
                t.emit(|f| f.network, "Network.requestWillBeSent", json!({ "requestId": r.rid, "loaderId": r.loader, "documentURL": to, "request": req_json(&r), "timestamp": mono(), "wallTime": wall(), "initiator": { "type": "other" }, "redirectHasExtraInfo": false, "redirectResponse": hop, "type": r.kind, "frameId": fid, "hasUserGesture": false }));
            }
            // the redirect hop is reported with the next requestWillBeSent
            if (300..400).contains(status) && *status != 304 && headers.iter().any(|h| h.0.eq_ignore_ascii_case("location")) { return; }
            t.emit(|f| f.network, "Network.responseReceived", json!({ "requestId": r.rid, "loaderId": r.loader, "timestamp": mono(), "type": r.kind, "response": resp, "hasExtraInfo": false, "frameId": fid }));
        }
        PageEvent::RequestFinished { id, bytes } => {
            let r = { let mut st = lock(&t.st); st.inflight.remove(id); st.quiet_since = Instant::now(); match st.reqs.get(id) { Some(r) => r.clone(), None => return } };
            if *bytes > 0 { t.emit(|f| f.network, "Network.dataReceived", json!({ "requestId": r.rid, "timestamp": mono(), "dataLength": bytes, "encodedDataLength": bytes })); }
            t.emit(|f| f.network, "Network.loadingFinished", json!({ "requestId": r.rid, "timestamp": mono(), "encodedDataLength": bytes }));
        }
        PageEvent::RequestFailed { id, error, canceled } => {
            let r = { let mut st = lock(&t.st); st.inflight.remove(id); st.quiet_since = Instant::now(); match st.reqs.get(id) { Some(r) => r.clone(), None => return } };
            let text = if *canceled { "net::ERR_ABORTED".to_string() } else { net_error(error) };
            t.emit(|f| f.network, "Network.loadingFailed", json!({ "requestId": r.rid, "timestamp": mono(), "type": r.kind, "errorText": text, "canceled": canceled }));
            t.emit(|f| f.log, "Log.entryAdded", json!({ "entry": { "source": "network", "level": "error", "text": format!("Failed to load resource: {text}"), "timestamp": wall() * 1000.0, "url": r.url, "networkRequestId": r.rid } }));
        }
        PageEvent::RequestPaused { id, url, method, headers, body, resource_type } => {
            let kind = res_type(resource_type);
            if lock(&t.st).blocked.iter().any(|p| glob(&blocked_pat(p), url)) { t.page.resolve_request(*id, InterceptAction::Fail { reason: snake("BlockedByClient") }); return; }
            let rid = lock(&t.st).reqs.get(id).map(|r| r.rid.clone());
            let r = Req { rid: String::new(), url: url.clone(), method: method.clone(), kind, hops: vec![], loader: String::new(), post: body.clone(), headers: headers_json(headers), resp: None, mime: String::new() };
            let to = lock(&t.sess).iter().find(|x| { let mut f = lock(&x.flags); let yes = f.fetch.as_ref().is_some_and(|f| f.iter().any(|(p, k)| glob(p, url) && k.as_deref().is_none_or(|k| k == kind))); if yes { f.held.push(*id); } yes }).cloned();
            match to {
                Some(x) => { let mut p = json!({ "requestId": format!("interception-job-{id}.0"), "request": req_json(&r), "frameId": fid, "resourceType": kind }); if let Some(n) = rid { p["networkId"] = json!(n); } x.event("Fetch.requestPaused", p) }
                None => { t.page.resolve_request(*id, InterceptAction::Continue { url: None, method: None, headers: None, body: None }); }
            }
        }
        PageEvent::ResponsePaused { id, url, headers, auth, .. } => {
            let r = lock(&t.st).reqs.get(id).cloned();
            let to = lock(&t.sess).iter().find(|x| { let mut f = lock(&x.flags); let yes = *auth && f.sign_in && f.fetch.as_ref().is_some_and(|f| f.iter().any(|(p, k)| glob(p, url) && r.as_ref().is_none_or(|r| k.as_deref().is_none_or(|k| k == r.kind)))); if yes { f.held.push(*id); } yes }).cloned();
            match (to, r) {
                (Some(x), Some(r)) if *auth => {
                    let l = crate::auth::challenges(headers);
                    let (scheme, realm) = l.iter().find(|c| c.0.eq_ignore_ascii_case("basic")).or(l.first()).cloned().unwrap_or_default();
                    let origin = url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
                    x.event("Fetch.authRequired", json!({ "requestId": format!("interception-job-{id}.{}", if crate::auth::basic(&l) { "basic" } else { "other" }), "request": req_json(&r), "frameId": fid, "resourceType": r.kind,
                        "authChallenge": { "source": "Server", "origin": origin, "scheme": scheme.to_ascii_lowercase(), "realm": realm } }));
                }
                _ => { t.page.resolve_request(*id, InterceptAction::Continue { url: None, method: None, headers: None, body: None }); }
            }
        }
        // what the browser itself says, such as a violated policy, has a text and no arguments
        PageEvent::Console { level, text, args, .. } if args.is_empty() && !text.is_empty() => { let url = lock(&t.st).url.clone(); t.emit(|f| f.log, "Log.entryAdded", json!({ "entry": { "source": "security", "level": level, "text": text, "timestamp": wall() * 1000.0, "url": url } })) }
        PageEvent::Console { level, text, args, world } => {
            let ep = t.epoch();
            let list: Vec<Value> = if args.is_empty() { vec![json!({ "type": "string", "value": text })] } else { args.iter().map(|a| to_remote(ep, a)).collect() };
            let kind = match level.as_str() { "warn" => "warning", "group" => "startGroup", "groupCollapsed" => "startGroupCollapsed", "groupEnd" => "endGroup", x => x };
            t.emit(|f| f.runtime, "Runtime.consoleAPICalled", json!({ "type": kind, "args": list, "executionContextId": enc_ctx(ep, *world), "timestamp": wall() * 1000.0, "stackTrace": { "callFrames": [] } }));
        }
        PageEvent::Exception { text, stack, world } => {
            let class = text.trim_start_matches("Uncaught ").split(':').next().filter(|x| x.ends_with("Error")).unwrap_or("Error");
            let (desc, frames) = error_text(text, stack.as_deref());
            let d = json!({ "exceptionId": 1, "stackTrace": { "callFrames": frames }, "text": "Uncaught", "lineNumber": 0, "columnNumber": 0, "executionContextId": enc_ctx(t.epoch(), *world),
                "exception": { "type": "object", "subtype": "error", "className": class, "description": desc } });
            t.emit(|f| f.runtime, "Runtime.exceptionThrown", json!({ "timestamp": wall() * 1000.0, "exceptionDetails": d }));
        }
        PageEvent::BindingCalled { name, payload, world } => t.emit(|f| f.runtime, "Runtime.bindingCalled", json!({ "name": name, "payload": payload, "executionContextId": enc_ctx(t.epoch(), *world) })),
        PageEvent::Dialog { kind, message, default } => {
            let url = lock(&t.st).url.clone();
            t.emit(|f| f.page, "Page.javascriptDialogOpening", json!({ "url": url, "frameId": fid, "message": message, "type": kind, "hasBrowserHandler": false, "defaultPrompt": default }));
        }
        PageEvent::DialogClosed { accepted, text, .. } => t.emit(|f| f.page, "Page.javascriptDialogClosed", json!({ "frameId": fid, "result": accepted, "userInput": text.as_deref().unwrap_or("") })),
        PageEvent::DragIntercepted { data } => t.emit(|f| f.drag, "Input.dragIntercepted", json!({ "data": data })),
        PageEvent::Popup { url } => {
            let (srv, t, url) = (srv.clone(), t.clone(), url.clone());
            t.emit(|f| f.page, "Page.windowOpen", json!({ "url": url, "windowName": "", "windowFeatures": [], "userGesture": false }));
            tokio::spawn(async move { let over = t.page.overrides().await.ok().flatten(); if let Err(e) = srv.create_target_with(Some(&t.ctx), &url, None, Some(t.id.clone()), over).await { eprintln!("popup failed: {}", e.message); } });
        }
        PageEvent::WorkerStarted { id, url, name } => workers::started(srv, t, *id, url, name),
        PageEvent::WorkerStopped { id } => workers::stopped(srv, t, *id),
        PageEvent::ToolsAdded { .. } | PageEvent::ToolsRemoved { .. } | PageEvent::ToolInvoked { .. } | PageEvent::ToolResponded { .. } => webmcp::event(t, e),
        PageEvent::Closed => {}
    }
}
fn push_hist(st: &mut TState, url: &str) {
    st.hist.truncate(st.hist_at + 1);
    let id = st.hist_next; st.hist_next += 1;
    st.hist.push(Hist { id, url: url.into(), title: String::new() });
    if st.hist.len() > 50 { st.hist.remove(0); }
    st.hist_at = st.hist.len() - 1;
}
fn req_json(r: &Req) -> Value {
    let (u, frag) = r.url.split_once('#').map_or((r.url.as_str(), None), |(u, f)| (u, Some(f)));
    let mut v = json!({ "url": u, "method": r.method, "headers": r.headers, "mixedContentType": "none", "initialPriority": if r.kind == "Document" { "VeryHigh" } else { "High" }, "referrerPolicy": "strict-origin-when-cross-origin", "isSameSite": true });
    if let Some(f) = frag { v["urlFragment"] = json!(format!("#{f}")); }
    if let Some(p) = &r.post { v["postData"] = json!(p); v["hasPostData"] = json!(true); v["postDataEntries"] = json!([{ "bytes": B64.encode(p) }]); }
    v
}
/// Console arguments: already a RemoteObject, or plain JSON.
fn to_remote(ep: u64, a: &Value) -> Value {
    let remote = s(a, "type").is_some_and(|t| matches!(t, "object" | "function" | "undefined" | "string" | "number" | "boolean" | "symbol" | "bigint"));
    if remote {
        let mut v = a.clone(); enc_obj(ep, &mut v);
        if v.get("objectId").is_none() && v.get("value").is_none() && s(a, "type") != Some("undefined") && s(a, "unserializableValue").is_none() { if let Some(d) = a.get("description") { v["value"] = d.clone(); } }
        return v;
    }
    match a {
        Value::String(_) => json!({ "type": "string", "value": a }), Value::Bool(_) => json!({ "type": "boolean", "value": a }),
        Value::Number(n) => json!({ "type": "number", "value": a, "description": n.to_string() }), Value::Null => json!({ "type": "object", "subtype": "null", "value": null }),
        Value::Array(x) => json!({ "type": "object", "subtype": "array", "className": "Array", "description": format!("Array({})", x.len()), "value": a }),
        Value::Object(_) => json!({ "type": "object", "className": "Object", "description": "Object", "value": a }),
    }
}

// ---- connection ----
struct Stream { data: Vec<u8>, at: usize, text: bool }
pub struct Conn { srv: Arc<Server>, out: UnboundedSender<String>, root: Arc<Sess>, sess: Mutex<HashMap<String, Arc<Sess>>>, /// Sessions that asked for target events
    discover: Mutex<Vec<(Arc<Sess>, Filter)>>, streams: Mutex<HashMap<String, Stream>>, own_ctx: Mutex<Vec<String>>, conf: Mutex<lp_settings::Conf> }

impl Conn {
    /// `page` set: the root session talks to that page directly (/devtools/page/<id>).
    pub fn open(srv: Arc<Server>, page: Option<Arc<Tgt>>) -> (Arc<Self>, UnboundedReceiver<String>) {
        let (tx, rx) = unbounded_channel();
        let root = Sess::new(String::new(), String::new(), page.clone().map_or(Kind::Browser, Kind::Page), tx.clone(), false);
        if let Some(t) = &page { lock(&t.sess).push(root.clone()); }
        let c = Arc::new(Conn { srv: srv.clone(), out: tx, root, sess: Default::default(), discover: Default::default(), streams: Default::default(), own_ctx: Default::default(), conf: Default::default() });
        lock(&srv.conns).push(Arc::downgrade(&c));
        (c, rx)
    }
    pub async fn close(self: &Arc<Self>) {
        self.reset_overrides();
        let mut all: Vec<_> = lock(&self.sess).drain().map(|x| x.1).collect();
        all.push(self.root.clone());
        for x in all { self.drop_sess(&x).await; }
        let own = std::mem::take(&mut *lock(&self.own_ctx));
        for c in own { self.dispose_ctx(&c).await; }
        // the next client may be another program, with other habits
        if !self.srv.conns().iter().any(|c| !Arc::ptr_eq(c, self)) { if let Ok(b) = self.srv.browser() { b.default_context().answers_dialogs(false); } }
    }
    async fn drop_sess(&self, x: &Arc<Sess>) {
        x.waiting.store(false, Relaxed); x.resume.notify_waiters(); workers::parent_gone(self, x);
        if let Some(h) = lock(&x.cast).take() { h.abort(); }
        self.srv.drop_downloads(x);
        lock(&self.discover).retain(|(y, _)| !Arc::ptr_eq(x, y));
        if let Some(t) = x.tgt() {
            lock(&t.sess).retain(|y| !Arc::ptr_eq(x, y));
            t.update_dialogs(); if std::mem::take(&mut lock(&x.flags).drag) && !t.dead.load(Relaxed) { t.update_drags().await; }
            let on = lock(&x.flags).fetch.is_some(); if on && !t.dead.load(Relaxed) { let _ = t.release(x).await; }
        }
    }
    async fn dispose_ctx(&self, id: &str) {
        let mine: Vec<_> = self.srv.targets().into_iter().filter(|t| t.ctx == id).collect(); for t in &mine { t.page.leave(); }
        for t in mine { self.srv.close_target(&t).await; }
        lock(&self.srv.contexts).remove(id);
        lock(&self.srv.downloads).remove(id);
    }
    /// The reply is sent from here. The command's first step runs before this returns, so commands
    /// reach the page in the order they came; slow ones finish in the background.
    pub async fn on_message(self: &Arc<Self>, text: &str) {
        let v: Value = match serde_json::from_str(text) { Ok(v @ Value::Object(_)) => v, _ => { send(&self.out, "", json!({ "error": { "code": -32700, "message": "JSON: could not parse message" } })); return; } };
        let Some(id) = v.get("id").and_then(Value::as_i64) else { send(&self.out, "", json!({ "error": { "code": -32600, "message": "Message must have integer 'id' property" } })); return; };
        let sid = s(&v, "sessionId").unwrap_or("").to_string();
        let Some(method) = s(&v, "method").map(str::to_string) else { send(&self.out, &sid, json!({ "id": id, "error": { "code": -32600, "message": "Message must have string 'method' property" } })); return; };
        let params = v.get("params").cloned().unwrap_or_else(|| json!({}));
        if !(params.is_object() || params.is_null()) { send(&self.out, &sid, json!({ "id": id, "error": { "code": -32600, "message": "Message may have object 'params' property" } })); return; }
        let sess = if sid.is_empty() { Some(self.root.clone()) } else { lock(&self.sess).get(&sid).cloned() };
        let Some(sess) = sess else { send(&self.out, &sid, json!({ "id": id, "error": { "code": -32001, "message": "Session with given id not found." } })); return; };
        let c = self.clone();
        let mut fut = Box::pin(async move {
            let _turn = if method.starts_with("Input.") { Some(sess.input.lock().await) } else { None };
            let r = AssertUnwindSafe(c.dispatch(&sess, &method, &params)).catch_unwind().await.unwrap_or_else(|_| Err(CdpError { code: -32603, message: format!("Internal error in {method}") }));
            send(&c.out, &sid, match &r { Ok(v) => json!({ "id": id, "result": v }), Err(e) => json!({ "id": id, "error": { "code": e.code, "message": e.message } }) });
            if method == "Browser.close" && r.is_ok() && c.srv.closes.get().is_some() { let _ = c.out.send(String::new()); }
            webmcp::answered(&sess, &method, &r).await;
        });
        if futures::poll!(&mut fut).is_pending() { tokio::spawn(fut); }
    }

    /// Sends a target event to every session that asked for them, for the kinds it wants.
    fn discovered(&self, kinds: [&str; 2], e: impl Fn(&str) -> (&'static str, Value)) {
        for (x, f) in lock(&self.discover).iter() { for k in kinds { if f.allows(k) { let (m, p) = e(k); x.event(m, p); } } }
    }
    fn target_created(self: &Arc<Self>, t: &Arc<Tgt>) {
        self.discovered(["tab", "page"], |k| ("Target.targetCreated", json!({ "targetInfo": t.info(k) })));
        let mut all = vec![self.root.clone()]; all.extend(lock(&self.sess).values().filter(|x| matches!(x.kind, Kind::Browser)).cloned());
        for x in all { if matches!(x.kind, Kind::Browser) { self.auto(&x, t); } }
    }
    fn auto(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>) {
        let Some(a) = lock(&x.auto_attach).clone() else { return };
        let kinds: &[&str] = if matches!(x.kind, Kind::Tab(_)) { &["page"] } else { &["tab", "page"] };
        for k in kinds { if a.filter.allows(k) && lock(&x.children).insert(format!("{k}{}", t.id)) { self.attach(x, t, k, a.wait); } }
    }
    fn attach(self: &Arc<Self>, parent: &Arc<Sess>, t: &Arc<Tgt>, kind: &str, wait: bool) -> String {
        let id = new_id();
        let x = Sess::new(id.clone(), parent.id.clone(), if kind == "tab" { Kind::Tab(t.clone()) } else { Kind::Page(t.clone()) }, self.out.clone(), wait);
        lock(&self.sess).insert(id.clone(), x.clone());
        lock(&t.sess).push(x);
        { let c = lock(&self.conf); if c.over.is_some() { t.page.set_overrides(c.over.clone()); } }
        parent.event("Target.attachedToTarget", json!({ "sessionId": id, "targetInfo": t.info(kind), "waitingForDebugger": wait }));
        self.srv.info_changed(t);
        id
    }
    fn target_gone(self: &Arc<Self>, t: &Arc<Tgt>) {
        workers::page_gone(self, t);
        let gone: Vec<_> = { let mut m = lock(&self.sess); let ids: Vec<String> = m.iter().filter(|(_, x)| x.tgt().is_some_and(|y| Arc::ptr_eq(y, t))).map(|x| x.0.clone()).collect(); ids.iter().filter_map(|i| m.remove(i)).collect() };
        // pages before tabs, so a parent session still exists when its child goes
        for want_tab in [false, true] { for x in gone.iter().filter(|x| matches!(x.kind, Kind::Tab(_)) == want_tab) {
            x.waiting.store(false, Relaxed); x.resume.notify_waiters();
            send(&self.out, &x.parent, json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": x.id, "targetId": if want_tab { &t.tab } else { &t.id } } }));
        } }
        if matches!(&self.root.kind, Kind::Page(y) if Arc::ptr_eq(y, t)) { self.root.event("Inspector.detached", json!({ "reason": "target_closed" })); }
        lock(&self.discover).retain(|(x, _)| !gone.iter().any(|g| Arc::ptr_eq(g, x)));
        self.discovered(["page", "tab"], |k| ("Target.targetDestroyed", json!({ "targetId": if k == "tab" { &t.tab } else { &t.id } })));
    }

    pub async fn dispatch(self: &Arc<Self>, x: &Arc<Sess>, m: &str, p: &Value) -> Res {
        let (domain, _) = m.split_once('.').ok_or_else(|| no_method(m))?; crate::params::check(m, p).map_err(bad)?;
        match domain {
            "Browser" | "Target" | "Storage" | "IO" | "Schema" | "SystemInfo" => return self.browser_cmd(x, m, p).await,
            "LP" => if let Some(r) = self.conf_cmd(x, m, p).await { return r; },
            _ => {}
        }
        let t = match &x.kind {
            Kind::Page(t) => t.clone(),
            Kind::Worker(t, w) => return workers::cmd(x, t, w, m, p).await,
            Kind::Tab(_) if m == "Runtime.runIfWaitingForDebugger" => { x.waiting.store(false, Relaxed); x.resume.notify_waiters(); return Ok(json!({})); }
            Kind::Browser if m == "Security.setIgnoreCertificateErrors" => return self.ignore_certs(p),
            // puppeteer sets network conditions on every session it finds
            _ => return Err(no_method(m)),
        };
        let epoch = t.epoch();
        let r = match domain {
            "Page" => self.page_cmd(x, &t, m, p).await,
            "Runtime" => self.runtime_cmd(x, &t, m, p).await,
            "DOM" => self.dom_cmd(x, &t, m, p).await,
            "Network" | "Fetch" => self.net_cmd(x, &t, m, p).await,
            "Input" => input_cmd(x, &t, m, p).await,
            "Emulation" => emulation_cmd(&t, m, p).await,
            "LP" => lp::cmd(&self.srv, &t, m, p).await,
            "WebMCP" => webmcp::cmd(x, &t, m, p).await,
            _ => self.other_cmd(x, &t, m, p).await,
        };
        if matches!(domain, "Runtime" | "Input" | "DOM") && !t.dead.load(Relaxed) { t.caught_up().await; }
        match r { Err(e) if e.code == -32000 && t.dead.load(Relaxed) => Err(err("Target closed")), Err(e) if e.code == -32000 && domain == "Runtime" && t.epoch() != epoch => Err(err("Execution context was destroyed.")), r => r }
    }
    fn ignore_certs(&self, p: &Value) -> Res {
        if !b(p, "ignore") || self.srv.browser()?.config().insecure_tls { Ok(json!({})) } else { Err(err("Ignoring certificate errors is not supported at run time; start the server with TLS checks off")) }
    }

    async fn browser_cmd(self: &Arc<Self>, x: &Arc<Sess>, m: &str, p: &Value) -> Res {
        let srv = &self.srv;
        if let ("Target.getTargetInfo", None, Kind::Worker(t, w)) = (m, s(p, "targetId"), &x.kind) { return Ok(json!({ "targetInfo": w.info(t) })); }
        let find = |id: &str| srv.target(id).ok_or_else(|| err("No target with given id found"));
        Ok(match m {
            "Browser.getVersion" => srv.version_info().await,
            "Browser.close" => {
                // Chrome belongs to one program and ends; a server in which others have pages open goes on
                let all = srv.conns(); let busy = all.iter().any(|c| !Arc::ptr_eq(c, self) && (!lock(&c.sess).is_empty() || c.root.tgt().is_some()));
                if srv.closes.get().is_some_and(|webdriver| busy || webdriver(all.len()) > 0) { return Err(err("Other clients have pages open, so the browser stays open. Close your own pages, or disconnect")); }
                let all = srv.targets(); for t in &all { t.page.leave(); }
                for t in all { srv.close_target(&t).await; }
                json!({})
            }
            "Browser.getWindowForTarget" | "Browser.getWindowBounds" => {
                if m == "Browser.getWindowBounds" && p["windowId"] != 1 { return Err(err("Browser window not found")); }
                let t = match s(p, "targetId") { Some(i) => Some(find(i)?), None => x.tgt().cloned() };
                let v = t.map(|t| lock(&t.st).viewport).unwrap_or_default();
                json!({ "windowId": 1, "bounds": { "left": 0, "top": 0, "width": v.width, "height": v.height, "windowState": "normal" } })
            }
            "Browser.setWindowBounds" => {
                if p["windowId"] != 1 { return Err(err("Browser window not found")); }
                if let (Some(t), Some(w), Some(h)) = (x.tgt(), p.pointer("/bounds/width").and_then(Value::as_u64), p.pointer("/bounds/height").and_then(Value::as_u64)) { let mut v = lock(&t.st).viewport; v.width = w as u32; v.height = h as u32; set_viewport(t, v).await?; }
                json!({})
            }
            "Browser.setDownloadBehavior" => { let id = s(p, "browserContextId").or(x.tgt().map(|t| t.ctx.as_str())); let id = srv.ctx(id)?.0; srv.set_downloads(x, id, p, true)?; json!({}) }
            "Browser.grantPermissions" | "Browser.setPermission" => return Err(unsup("Changing permissions")),
            "Browser.resetPermissions" => json!({}),
            "Target.getTargets" => {
                let f = Filter::parse(p.get("filter"));
                json!({ "targetInfos": srv.targets().iter().flat_map(|t| ["tab", "page"].into_iter().filter(|k| f.allows(k)).map(|k| t.info(k)).collect::<Vec<_>>()).collect::<Vec<_>>() })
            }
            "Target.getTargetInfo" => {
                let (t, tab) = match s(p, "targetId") {
                    Some(i) if i == srv.browser_id => (None, false), Some(i) => { let t = find(i)?; let tab = t.tab == i; (Some(t), tab) }
                    None => (x.tgt().cloned(), matches!(x.kind, Kind::Tab(_))),
                };
                json!({ "targetInfo": match t { Some(t) => t.info(if tab { "tab" } else { "page" }), None => self.browser_info() } })
            }
            "Target.setDiscoverTargets" => {
                lock(&self.discover).retain(|(y, _)| !Arc::ptr_eq(x, y));
                if !b(p, "discover") { return Ok(json!({})); }
                let fil = Filter::parse(p.get("filter"));
                lock(&self.discover).push((x.clone(), fil.clone()));
                if fil.allows("browser") { x.event("Target.targetCreated", json!({ "targetInfo": self.browser_info() })); }
                for t in srv.targets() { for k in ["tab", "page"] { if fil.allows(k) { x.event("Target.targetCreated", json!({ "targetInfo": t.info(k) })); } } }
                json!({})
            }
            "Target.setAutoAttach" => {
                if !b(p, "autoAttach") { *lock(&x.auto_attach) = None; return Ok(json!({})); }
                if p.get("flatten").is_some() && !b(p, "flatten") { return Err(err("Only flat protocol is supported: set flatten to true")); }
                *lock(&x.auto_attach) = Some(Auto { filter: Filter::parse(p.get("filter")), wait: b(p, "waitForDebuggerOnStart") });
                match &x.kind {
                    // existing targets are already running, so nothing waits
                    Kind::Browser => for t in srv.targets() { let a = lock(&x.auto_attach).clone(); if let Some(a) = a { for k in ["tab", "page"] { if a.filter.allows(k) && lock(&x.children).insert(format!("{k}{}", t.id)) { self.attach(x, &t, k, false); } } } },
                    Kind::Tab(t) => self.auto(x, t),
                    Kind::Page(t) => workers::attach_running(self, x, t), // iframes run inside the page target
                    Kind::Worker(..) => {}
                }
                json!({})
            }
            "Target.attachToTarget" => {
                let id = need(p, "targetId")?;
                if !b(p, "flatten") { return Err(err("Only flat protocol is supported: set flatten to true")); }
                let t = find(id)?;
                json!({ "sessionId": self.attach(x, &t, if t.tab == id { "tab" } else { "page" }, false) })
            }
            "Target.attachToBrowserTarget" => {
                let id = new_id();
                lock(&self.sess).insert(id.clone(), Sess::new(id.clone(), x.id.clone(), Kind::Browser, self.out.clone(), false));
                x.event("Target.attachedToTarget", json!({ "sessionId": id, "targetInfo": self.browser_info(), "waitingForDebugger": false }));
                json!({ "sessionId": id })
            }
            "Target.detachFromTarget" => {
                let y = match s(p, "sessionId") { Some(i) => lock(&self.sess).remove(i), None => { let i = need(p, "targetId")?; let mut m = lock(&self.sess); let k = m.iter().find(|(_, y)| y.tgt().is_some_and(|t| t.id == i || t.tab == i)).map(|e| e.0.clone()); k.and_then(|k| m.remove(&k)) } };
                let y = y.ok_or_else(|| err("No session with given id"))?;
                self.drop_sess(&y).await;
                send(&self.out, &y.parent, json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": y.id, "targetId": match &y.kind { Kind::Worker(_, w) => Some(w.id.clone()), _ => y.tgt().map(|t| t.id.clone()) } } }));
                json!({})
            }
            "Target.createTarget" => {
                let v = match (p.get("width").and_then(Value::as_u64), p.get("height").and_then(Value::as_u64)) { (Some(w), Some(h)) if w > 0 && h > 0 => Some(Viewport { width: w as u32, height: h as u32, ..Default::default() }), _ => None };
                let over = lock(&self.conf).over.clone();
                let t = srv.create_target_with(s(p, "browserContextId"), s(p, "url").unwrap_or("about:blank"), v, None, over).await?;
                json!({ "targetId": if b(p, "forTab") { &t.tab } else { &t.id } })
            }
            "Target.closeTarget" => { let t = find(need(p, "targetId")?)?; srv.close_target(&t).await; json!({ "success": true }) }
            "Target.activateTarget" => { find(need(p, "targetId")?)?; json!({}) }
            "Target.createBrowserContext" => {
                let c = srv.browser()?.new_context(ContextOptions { proxy: s(p, "proxyServer").filter(|x| !x.is_empty()).map(str::to_string), ..Default::default() })?;
                let id = new_id();
                lock(&srv.contexts).insert(id.clone(), c);
                if b(p, "disposeOnDetach") { lock(&self.own_ctx).push(id.clone()); }
                json!({ "browserContextId": id })
            }
            "Target.disposeBrowserContext" => { let i = need(p, "browserContextId")?; if !lock(&srv.contexts).contains_key(i) { return Err(err(format!("Failed to find context with id {i}"))); } self.dispose_ctx(i).await; json!({}) }
            "Target.getBrowserContexts" => json!({ "browserContextIds": lock(&srv.contexts).keys().cloned().collect::<Vec<_>>(), "defaultBrowserContextId": srv.default_ctx }),
            "Storage.getCookies" | "Storage.setCookies" | "Storage.clearCookies" => {
                let id = s(p, "browserContextId").map(str::to_string).or_else(|| x.tgt().map(|t| t.ctx.clone()));
                let (_, c) = srv.ctx(id.as_deref())?;
                match m { "Storage.getCookies" => json!({ "cookies": c.cookies().iter().map(cookie_json).collect::<Vec<_>>() }), "Storage.clearCookies" => { c.clear_cookies(); json!({}) } _ => { set_cookies(&c, p, "")?; json!({}) } }
            }
            "Storage.getStorageKeyForFrame" | "Storage.getStorageKey" => { let t = x.tgt().ok_or_else(|| no_method(m))?; let mut u = lock(&t.st).url.clone();
                if let Some(id) = s(p, "frameId").filter(|i| *i != t.id) { let f = t.below().await.into_iter().find(|f| frame_name(t, f.id) == id).ok_or_else(|| bad("Frame tree node for given frame not found"))?; u = f.origin; }
                json!({ "storageKey": format!("{}/", url::Url::parse(&u).map(|u| u.origin().ascii_serialization()).unwrap_or_default()) }) }
            "Storage.clearDataForOrigin" => {
                let t = x.tgt().ok_or_else(|| no_method(m))?; let o = need(p, "origin")?; let types = s(p, "storageTypes").unwrap_or("all");
                let u = url::Url::parse(o).map_err(|_| bad("Invalid origin"))?; let has = |k: &str| types.split(',').any(|y| y.trim() == k || y.trim() == "all");
                if !["all", "cookies", "local_storage", "indexeddb", "cache_storage", "service_workers", "file_systems", "shader_cache", "websql", "interest_groups", "shared_storage", "storage_buckets", "other"].iter().any(|k| has(k)) { return Err(bad("No valid storage type specified")); }
                if has("cookies") { let c = t.page.context(); for k in c.cookies() { if u.host_str().is_some_and(|h| h == k.domain.trim_start_matches('.')) { c.delete_cookie(&k.name, Some(&k.domain), Some(&k.path)); } } }
                if has("local_storage") {
                    t.page.context().set_local_storage(&u.origin().ascii_serialization(), vec![]);
                }
                // both live as long as their page
                for o in srv.targets().iter().filter(|o| o.ctx == t.ctx && url::Url::parse(&lock(&o.st).url).is_ok_and(|q| q.origin() == u.origin())) {
                    if has("indexeddb") { o.page.eval(CLEAR_DB).await?; }
                    if has("cache_storage") { o.page.eval(CLEAR_CACHES).await?; }
                }
                json!({})
            }
            "IO.read" => {
                let h = need(p, "handle")?; let mut m = lock(&self.streams); let st = m.get_mut(h).ok_or_else(|| err("Invalid stream handle"))?;
                if let Some(o) = p.get("offset").and_then(Value::as_u64) { st.at = (o as usize).min(st.data.len()); }
                let mut end = (st.at + p.get("size").and_then(Value::as_u64).filter(|n| *n > 0).unwrap_or(1 << 20) as usize).min(st.data.len());
                let part = if st.text { while end < st.data.len() && st.data[end] & 0xC0 == 0x80 { end += 1; } json!(String::from_utf8_lossy(&st.data[st.at..end])) } else { json!(B64.encode(&st.data[st.at..end])) };
                let eof = st.at == end || end == st.data.len(); st.at = end;
                json!({ "data": part, "eof": eof, "base64Encoded": !st.text })
            }
            "IO.close" => { lock(&self.streams).remove(need(p, "handle")?).ok_or_else(|| err("Invalid stream handle"))?; json!({}) }
            "Schema.getDomains" => json!({ "domains": (["Accessibility", "Browser", "CSS", "DOM", "Emulation", "Fetch", "IO", "Input", "Log", "Network", "Page", "Performance", "Runtime", "Security", "Storage", "Target", "WebMCP"].iter().map(|n| json!({ "name": n, "version": "1.3" })).collect::<Vec<_>>()) }),
            _ => return Err(no_method(m)),
        })
    }
    fn browser_info(&self) -> Value { json!({ "targetId": self.srv.browser_id, "type": "browser", "title": "", "url": "", "attached": true, "canAccessOpener": false }) }
    fn stream(&self, data: Vec<u8>, text: bool) -> String { let id = new_id(); lock(&self.streams).insert(id.clone(), Stream { data, at: 0, text }); id }

    async fn page_cmd(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
        let ok = json!({});
        Ok(match m {
            "Page.enable" => { lock(&x.flags).page = true; t.page.hold_dialogs(true); ok }
            "Page.disable" => { { let mut f = lock(&x.flags); f.page = false; f.lifecycle = false; } t.update_dialogs(); ok }
            "Page.setLifecycleEventsEnabled" => {
                let on = b(p, "enabled");
                let past = { let st = lock(&t.st); lock(&x.flags).lifecycle = on; (st.loader.clone(), st.lifecycle.clone()) };
                if on { for (n, ts) in past.1 { x.event("Page.lifecycleEvent", json!({ "frameId": t.id, "loaderId": past.0, "name": n, "timestamp": ts })); }
                    for f in t.below().await { for n in ["init", "DOMContentLoaded", "load", "networkAlmostIdle", "networkIdle"] { x.event("Page.lifecycleEvent", json!({ "frameId": frame_name(t, f.id), "loaderId": loader_of(&past.0, &f), "name": n, "timestamp": mono() })); } } }
                ok
            }
            "Page.getFrameTree" => { for f in t.below().await { lock(&x.flags).frames.insert(f.id); } json!({ "frameTree": frame_tree(t).await? }) }
            "Page.getResourceTree" => { let r: Vec<_> = lock(&t.st).reqs.values().filter(|r| r.kind != "Document").map(|r| json!({ "url": r.url, "type": r.kind, "mimeType": r.mime })).collect(); let mut f = frame_tree(t).await?; f["resources"] = json!(r); json!({ "frameTree": f }) }
            "Page.navigate" => {
                if let Some(fr) = s(p, "frameId") { if fr != t.id { return Err(err("No frame for given id found")); } }
                let u = need(p, "url")?;
                if url::Url::parse(u).is_err() { return Err(err("Cannot navigate to invalid URL")); }
                let h = s(p, "referrer").filter(|r| !r.is_empty()).map(|r| vec![("Referer".to_string(), r.to_string())]).unwrap_or_default();
                // Another place in the same document: no new page
                if let Some((doc, _)) = u.split_once('#') {
                    let here = { let st = lock(&t.st); st.loads > 0 && st.url.split('#').next() == Some(doc) && st.url != "about:blank" };
                    if here { t.page.eval(&format!("location.href={}", json!(u))).await?; return Ok(json!({ "frameId": t.id })); }
                }
                return navigate(t, u, h, None).await;
            }
            "Page.reload" => {
                { let mut st = lock(&t.st); st.hist_jump = Some(st.hist_at); }
                if let Some(src) = s(p, "scriptToEvaluateOnLoad").filter(|x| !x.is_empty()) { let _ = src; return Err(unsup("scriptToEvaluateOnLoad")); }
                if b(p, "ignoreCache") { lock(&t.st).fresh = true; t.update_headers().await?; }
                let t = t.clone(); let mut h = Box::pin(async move { let r = t.page.reload(NavOptions { wait_until: WaitUntil::Commit, ..Default::default() }).await; if r.is_err() { t.not_fresh().await; } });
                if futures::poll!(&mut h).is_pending() { tokio::spawn(h); }
                ok
            }
            "Page.stopLoading" => { t.page.stop_loading().await?; ok }
            "Page.getNavigationHistory" => { let st = lock(&t.st); json!({ "currentIndex": st.hist_at, "entries": st.hist.iter().map(|h| json!({ "id": h.id, "url": h.url, "userTypedURL": h.url, "title": h.title, "transitionType": "typed" })).collect::<Vec<_>>() }) }
            "Page.navigateToHistoryEntry" => {
                let id = p.get("entryId").and_then(Value::as_u64).ok_or_else(|| bad("entryId expected"))?;
                let (to, at) = { let mut st = lock(&t.st); let to = st.hist.iter().position(|h| h.id == id).ok_or_else(|| err("No entry with passed id"))?; st.hist_jump = Some(to); (to, st.hist_at) };
                let pg = t.page.clone(); let t2 = t.clone();
                tokio::spawn(async move {
                    let o = || NavOptions { wait_until: WaitUntil::Commit, ..Default::default() };
                    if to.abs_diff(at) == 1 { let _ = if to < at { pg.go_back(o()).await } else { pg.go_forward(o()).await }; }
                    else { let d = to as i64 - at as i64; let _ = pg.eval(&format!("history.go({d})")).await; }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let mut st = lock(&t2.st); if st.hist_jump == Some(to) { st.hist_jump = None; if st.hist.get(to).is_some_and(|h| h.url == st.url) { st.hist_at = to; } }
                });
                ok
            }
            "Page.addScriptToEvaluateOnNewDocument" | "Page.addScriptToEvaluateOnLoad" => {
                let src = s(p, "source").or_else(|| s(p, "scriptSource")).ok_or_else(|| bad("source: string value expected"))?;
                let w = match s(p, "worldName").filter(|w| !w.is_empty()) { Some(n) => t.world_named(n, true), None => MAIN_WORLD };
                let id = t.page.add_init_script(src, w).await?;
                if b(p, "runImmediately") { t.page.runtime(RuntimeCmd::Evaluate { expression: src.into(), return_by_value: true, await_promise: false, world: w }).await?; }
                json!({ "identifier": id.to_string() })
            }
            "Page.removeScriptToEvaluateOnNewDocument" | "Page.removeScriptToEvaluateOnLoad" => { let none = || err("Script not found"); if !t.page.remove_init_script(need(p, "identifier")?.parse().map_err(|_| none())?).await? { return Err(none()); } ok }
            "Page.createIsolatedWorld" => {
                let n = s(p, "worldName").unwrap_or("");
                if let Some(id) = s(p, "frameId").filter(|i| *i != t.id) {
                    let l = t.below().await; let f = l.iter().find(|f| frame_name(t, f.id) == id).ok_or_else(|| err("No frame for given id found"))?;
                    let id = t.announce(f, t.world_named(n, false))["context"]["id"].clone();
                    return Ok(json!({ "executionContextId": id }));
                }
                let w = t.add_world(n);
                json!({ "executionContextId": enc_ctx(t.epoch(), w) })
            }
            "Page.setDocumentContent" => {
                if s(p, "frameId") != Some(&t.id) { return Err(if t.below().await.iter().any(|f| Some(&*frame_name(t, f.id)) == s(p, "frameId")) { unsup("Page.setDocumentContent in a child frame") } else { err("No frame for given id found") }); }
                let u = lock(&t.st).url.clone(); let r = navigate(t, &u, vec![], Some(need(p, "html")?.into())).await?; if let Some(e) = s(&r, "errorText") { return Err(err(e)); }
                // The client uses the new document right after the answer: its context events must be out before
                if let Some(l) = s(&r, "loaderId") { for _ in 0..500 { if lock(&t.st).told.as_str() >= l { break; } tokio::time::sleep(Duration::from_millis(1)).await; } }
                ok
            }
            "Page.captureScreenshot" => {
                let fmt = s(p, "format").unwrap_or("png");
                let img = shot(&self.srv, t, p, fmt).await?; json!({ "data": B64.encode(img) })
            }
            "Page.printToPDF" => {
                let d = pdf(&self.srv, t, p).await?;
                if s(p, "transferMode") == Some("ReturnAsStream") { json!({ "data": "", "stream": self.stream(d, false) }) } else { json!({ "data": B64.encode(d) }) }
            }
            "Page.startScreencast" => {
                let (t, y, p, srv) = (t.clone(), Arc::downgrade(x), p.clone(), self.srv.clone());
                let fmt = s(&p, "format").unwrap_or("png").to_string();
                shot(&self.srv, &t, &p, &fmt).await?; // report a missing renderer now, not silently later
                let h = tokio::spawn(async move {
                    let mut last = 0u64; let mut n = 0u64; let every = p.get("everyNthFrame").and_then(Value::as_u64).unwrap_or(1).max(1);
                    loop {
                        let Ok(v) = t.page.with_view(|v| (v.doc.version, v.scroll)).await else { return };
                        let key = v.0.wrapping_mul(31) ^ v.1.1.to_bits() ^ (t.epoch() << 40);
                        if key != last || n == 0 {
                            last = key;
                            let Ok(img) = shot(&srv, &t, &p, &fmt).await else { return };
                            let Some(x) = y.upgrade() else { return }; n += 1;
                            let vp = lock(&t.st).viewport;
                            x.event("Page.screencastFrame", json!({ "data": B64.encode(img), "sessionId": n, "metadata": { "offsetTop": 0, "pageScaleFactor": 1, "deviceWidth": vp.width, "deviceHeight": vp.height, "scrollOffsetX": v.1.0, "scrollOffsetY": v.1.1, "timestamp": wall() } }));
                            x.cast_ack.notified().await;
                        }
                        tokio::time::sleep(Duration::from_millis(50 * every)).await;
                    }
                });
                if let Some(o) = lock(&x.cast).replace(h) { o.abort(); }
                ok
            }
            "Page.screencastFrameAck" => { x.cast_ack.notify_one(); ok }
            "Page.stopScreencast" => { if let Some(h) = lock(&x.cast).take() { h.abort(); } ok }
            "Page.getLayoutMetrics" => {
                let v = t.page.eval("(()=>{const d=document.documentElement||{},b=document.body||{};return [innerWidth,innerHeight,scrollX,scrollY,Math.max(d.scrollWidth||0,b.scrollWidth||0,innerWidth),Math.max(d.scrollHeight||0,b.scrollHeight||0,innerHeight)]})()").await?;
                let g = |i: usize| v.get(i).and_then(Value::as_f64).unwrap_or(0.0);
                let i = |n: usize| g(n) as i64; // integers in the protocol; strict clients refuse "1.0"
                let lv = json!({ "pageX": i(2), "pageY": i(3), "clientWidth": i(0), "clientHeight": i(1) });
                let vv = json!({ "offsetX": 0, "offsetY": 0, "pageX": g(2), "pageY": g(3), "clientWidth": g(0), "clientHeight": g(1), "scale": 1, "zoom": 1 });
                let cs = json!({ "x": 0, "y": 0, "width": g(4), "height": g(5) });
                json!({ "layoutViewport": lv, "visualViewport": vv, "contentSize": cs, "cssLayoutViewport": lv, "cssVisualViewport": vv, "cssContentSize": cs })
            }
            // Page.javascriptDialogClosed follows from the engine's event
            "Page.handleJavaScriptDialog" => { if t.page.answer_dialog(b(p, "accept"), s(p, "promptText").map(str::to_string)) { ok } else { return Err(bad("No dialog is showing")); } }
            // Runs beforeunload first. When that opens a dialog the reply does not wait for its end.
            "Page.close" => {
                let (srv, t2) = (self.srv.clone(), t.clone()); let mut h = tokio::spawn(async move { if t2.page.try_close().await.unwrap_or(true) { srv.close_target(&t2).await; } });
                tokio::select! { _ = &mut h => {} _ = t.page.dialog_opened() => {} } ok
            }
            "Page.bringToFront" => ok,
            "Page.setBypassCSP" => { t.page.bypass_csp(b(p, "enabled")).await?; ok }
            "Page.setInterceptFileChooserDialog" => { if b(p, "enabled") { return Err(unsup("The file chooser")); } ok }
            "Page.setDownloadBehavior" => { self.srv.set_downloads(x, t.ctx.clone(), p, false)?; ok }
            "Page.setFontFamilies" | "Page.setFontSizes" => return Err(unsup(m)),
            _ => return Err(no_method(m)),
        })
    }

    async fn runtime_cmd(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
        let ep = t.epoch();
        let world = |key: &str| -> Res<Option<u32>> {
            let gone = || err("Cannot find context with specified id");
            if let Some(u) = s(p, "uniqueContextId") { let (e, w) = u.split_once('.').ok_or_else(gone)?; return if e.parse() == Ok(ep) { Ok(Some(w.parse().map_err(|_| gone())?)) } else { Err(gone()) }; }
            match p.get(key).and_then(Value::as_u64) { None => Ok(None), Some(i) => t.world_of(i).map(Some).ok_or_else(gone) }
        };
        let finish = |mut v: Value| { wrap_result(ep, &mut v); if let (Some(g), Some(o)) = (s(p, "objectGroup"), v.pointer("/result/objectId").and_then(Value::as_str)) { lock(&x.flags).groups.entry(g.into()).or_default().push(o.into()); } v };
        Ok(match m {
            "Runtime.enable" => {
                let live: Vec<u32> = { let st = lock(&t.st); let mut f = lock(&x.flags); if f.runtime { return Ok(json!({})); } f.runtime = true; let mut l: Vec<u32> = st.live.iter().copied().collect(); l.sort(); l };
                for w in live { x.event("Runtime.executionContextCreated", t.ctx_event(w)); }
                for f in t.below().await { x.context(&t.below_event(&f, MAIN_WORLD)); }
                json!({})
            }
            "Runtime.disable" => { let mut f = lock(&x.flags); f.runtime = false; f.ctxs.clear(); json!({}) }
            "Runtime.runIfWaitingForDebugger" => { x.waiting.store(false, Relaxed); x.resume.notify_waiters(); json!({}) }
            "Runtime.evaluate" | "Runtime.callFunctionOn" if b(p, "throwOnSideEffect") => return Err(unsup("throwOnSideEffect")),
            "Runtime.evaluate" => {
                if b(p, "userGesture") { t.page.user_gesture(); }
                let c = RuntimeCmd::Evaluate { expression: need(p, "expression")?.into(), return_by_value: b(p, "returnByValue"), await_promise: b(p, "awaitPromise"), world: world("contextId")?.unwrap_or(MAIN_WORLD) };
                let c = if p.get("allowUnsafeEvalBlockedByCSP") == Some(&json!(false)) { RuntimeCmd::KeepCsp(Box::new(c)) } else { c };
                let run = t.page.runtime(c);
                finish(match p.get("timeout").and_then(Value::as_f64) { Some(ms) => tokio::time::timeout(header_check::limit(ms), run).await.map_err(|_| CdpError { code: -32603, message: "Execution timed out".into() })??, None => run.await? })
            }
            "Runtime.callFunctionOn" => {
                if b(p, "userGesture") { t.page.user_gesture(); }
                let this = s(p, "objectId").map(|o| dec_obj(ep, o)).transpose()?;
                let w = match world("executionContextId")? { Some(w) => w, None => this.as_deref().and_then(|o| o.split('.').next()?.parse().ok()).ok_or_else(|| err("Either objectId or executionContextId or uniqueContextId must be specified"))? };
                let mut args = p.get("arguments").and_then(Value::as_array).cloned().unwrap_or_default();
                for a in &mut args { if let Some(o) = s(a, "objectId") { let o = dec_obj(ep, o)?; a["objectId"] = json!(o); } }
                let func = need(p, "functionDeclaration")?;
                let writes = func.contains("document.open()") && func.contains("document.close()");
                let loads = lock(&t.st).loads;
                let r = finish(t.page.runtime(RuntimeCmd::CallFunctionOn { function: func.into(), this, args, return_by_value: b(p, "returnByValue"), await_promise: b(p, "awaitPromise"), world: w }).await?);
                if writes && r.get("exceptionDetails").is_none() { rewritten(t.clone(), loads); }
                r
            }
            "Runtime.getProperties" => {
                let o = dec_obj(ep, need(p, "objectId")?)?;
                let mut r = finish(t.page.runtime(RuntimeCmd::GetProperties { object_id: o, own_only: b(p, "ownProperties") }).await?);
                if b(p, "accessorPropertiesOnly") { r = accessors(&r); }
                r
            }
            "Runtime.releaseObject" => {
                // an object of a document that is gone was freed with it
                if need(p, "objectId")?.split('.').filter(|n| n.parse::<u64>().is_ok()).count() < 2 { return Err(err("Invalid remote object id")); }
                if let Ok(o) = dec_obj(ep, need(p, "objectId")?) { t.page.runtime(RuntimeCmd::ReleaseObject { object_id: o }).await?; } json!({}) }
            "Runtime.releaseObjectGroup" => {
                let l = lock(&x.flags).groups.remove(need(p, "objectGroup")?).unwrap_or_default();
                for o in l { if let Ok(o) = dec_obj(ep, &o) { t.page.runtime(RuntimeCmd::ReleaseObject { object_id: o }).await?; } }
                json!({})
            }
            "Runtime.addBinding" => {
                let name = need(p, "name")?;
                // No context given: every world gets the function
                let w = match s(p, "executionContextName").filter(|n| !n.is_empty()) { Some(n) => Some(t.world_named(n, false)), None => world("executionContextId")? };
                t.page.add_binding(name, w).await?; json!({})
            }
            "Runtime.removeBinding" => { t.page.remove_binding(need(p, "name")?).await?; json!({}) }
            "Runtime.discardConsoleEntries" => json!({}),
            "Runtime.getIsolateId" => json!({ "id": format!("{:x}", t.page.id()) }),
            "Runtime.compileScript" | "Runtime.runScript" | "Runtime.queryObjects" | "Runtime.setAsyncCallStackDepth" => return Err(unsup(m)),
            _ => return Err(no_method(m)),
        })
    }

    async fn dom_cmd(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
        let ep = t.epoch(); let ok = json!({});
        let depth = |d: i64| p.get("depth").and_then(Value::as_i64).unwrap_or(d);
        let fid = t.id.clone(); let pierce = b(p, "pierce");
        Ok(match m {
            "DOM.enable" => { lock(&x.flags).dom = true; ok }
            "DOM.disable" => { lock(&x.flags).dom = false; ok }
            "DOM.getDocument" => { let d = depth(2); lock(&x.flags).dom = true; let u = lock(&t.st).url.clone(); let x = x.clone(); let mut r = t.page.with_view(move |v| { let r = tree_json(v.doc, DOC, ep, d, pierce, &u, &fid)?; lock(&x.known).reset(&r); Ok::<_, CdpError>(r) }).await??; if pierce && d < 0 { add_frames(t, ep, &mut r).await?; } json!({ "root": r }) }
            "DOM.getFlattenedDocument" => { let u = lock(&t.st).url.clone(); let v = t.page.with_view(move |v| { std::iter::once(DOC).chain(v.doc.descendants(DOC)).map(|n| { let mut j = node_json(v.doc, n, ep, 0, false, &u, &fid); if let Some(o) = j.as_object_mut() { o.remove("children"); } j }).collect::<Vec<_>>() }).await?; json!({ "nodes": v }) }
            "DOM.describeNode" => { let n = t.node_of(p).await?; let d = depth(1); let u = lock(&t.st).url.clone(); let mut j = t.page.with_node(n, move |v, n| { let u = if base_of(n) == 0 { u } else { v.url.clone() }; tree_json(v.doc, n, ep, d, pierce, &u, &fid) }).await??; shift(&mut j, base_of(n));
                if matches!(s(&j, "nodeName"), Some("IFRAME" | "FRAME")) { let l = t.page.frames().await?; let around = l.iter().find(|f| f.base == base_of(n)).map(|f| f.id); if let Some(f) = l.iter().find(|f| f.parent.is_some() && f.parent == around && f.node == Some(n - base_of(n))) { j["frameId"] = json!(frame_name(t, f.id)); } }
                if pierce && d < 0 { add_frames(t, ep, &mut j).await?; } json!({ "node": j }) }
            "DOM.requestChildNodes" => {
                let n = t.node_of(p).await?; let d = depth(1); let u = lock(&t.st).url.clone();
                show(x, t, ep, vec![n]).await?;
                let x = x.clone();
                t.page.with_node(n, move |v, m| {
                    let mut kids = tree_json(v.doc, m, ep, if d == 0 { 1 } else { d }, pierce, &u, &fid)?.get("children").cloned().unwrap_or(json!([]));
                    shift(&mut kids, base_of(n)); lock(&x.known).replace(enc_node(ep, n), &kids);
                    x.event("DOM.setChildNodes", json!({ "parentId": enc_node(ep, n), "nodes": kids }));
                    Ok::<_, CdpError>(())
                }).await??;
                ok
            }
            "DOM.resolveNode" => {
                let n = t.node_of(p).await?;
                let w = match p.get("executionContextId").and_then(Value::as_u64) { Some(i) => t.world_of(i).ok_or_else(|| err("Cannot find context with specified id"))?, None => MAIN_WORLD };
                let v = t.page.runtime(RuntimeCmd::ResolveNode { node: n, world: w }).await?;
                let mut o = remote(&v).clone(); enc_obj(ep, &mut o); json!({ "object": o })
            }
            "DOM.requestNode" | "DOM.pushNodesByBackendIdsToFrontend" => {
                if let Some(l) = p.get("backendNodeIds") { show(x, t, ep, l.as_array().into_iter().flatten().filter_map(|i| dec_node(ep, i.as_u64()?)).collect()).await?; return Ok(json!({ "nodeIds": l })); }
                let n = t.node_of(p).await?; show(x, t, ep, vec![n]).await?; json!({ "nodeId": enc_node(ep, n) })
            }
            "DOM.querySelector" => {
                let n = t.node_of(p).await?; let sel = need(p, "selector")?;
                let r = t.call(n, "function(s){return this.querySelector(s)}", vec![json!({ "value": sel })], false).await.map_err(query_error)?;
                match s(&r, "objectId") { Some(o) => { let n = t.node_for(o).await?; let _ = t.page.runtime(RuntimeCmd::ReleaseObject { object_id: o.into() }).await; show(x, t, ep, vec![n]).await?; json!({ "nodeId": enc_node(ep, n) }) } None => json!({ "nodeId": 0 }) }
            }
            "DOM.querySelectorAll" => {
                let n = t.node_of(p).await?; let sel = need(p, "selector")?;
                let r = t.call(n, "function(s){return Array.from(this.querySelectorAll(s))}", vec![json!({ "value": sel })], false).await.map_err(query_error)?;
                let ids = t.nodes_in(&r).await?; show(x, t, ep, ids.clone()).await?;
                json!({ "nodeIds": ids.into_iter().map(|n| enc_node(ep, n)).collect::<Vec<_>>() })
            }
            "DOM.performSearch" => {
                let r = t.call(DOC, SEARCH, vec![json!({ "value": need(p, "query")? })], false).await?;
                let ids = t.nodes_in(&r).await?; let id = new_id(); let n = ids.len();
                let mut l = lock(&x.searches); if l.len() >= 100 { l.clear(); } // a client that never discards its results
                l.insert(id.clone(), ids); json!({ "searchId": id, "resultCount": n })
            }
            "DOM.getSearchResults" => {
                let (from, to) = (f(p, "fromIndex") as usize, f(p, "toIndex") as usize);
                let ids = lock(&x.searches).get(need(p, "searchId")?).ok_or_else(|| err("No search session with given id found"))?.get(from..to).filter(|l| !l.is_empty()).ok_or_else(|| err("Invalid search result range"))?.to_vec();
                show(x, t, ep, ids.clone()).await?;
                json!({ "nodeIds": ids.into_iter().map(|n| enc_node(ep, n)).collect::<Vec<_>>() })
            }
            "DOM.discardSearchResults" => { lock(&x.searches).remove(need(p, "searchId")?); ok
            }
            "DOM.getOuterHTML" => { let n = t.node_of(p).await?; json!({ "outerHTML": t.call_value(n, "function(){const f=n=>n.outerHTML!==undefined?n.outerHTML:n.nodeType===9||n.nodeType===11?Array.from(n.childNodes,f).join(''):n.nodeType===10?'<!DOCTYPE '+n.name+'>':n.nodeType===8?'<!--'+n.data+'-->':n.nodeValue||'';return f(this)}", vec![]).await? }) }
            "DOM.setOuterHTML" => { let n = t.node_of(p).await?; t.call(n, "function(h){this.outerHTML=h}", vec![json!({ "value": need(p, "outerHTML")? })], true).await?; ok }
            "DOM.setAttributeValue" => { let n = t.node_of(p).await?; let k = need(p, "name")?; t.call(n, "function(k,v){this.setAttribute(k,v)}", vec![json!({ "value": k }), json!({ "value": need(p, "value")? })], true).await.map_err(|e| if e.message.contains("DOMException") { err(format!("InvalidCharacterError '{k}' is not a valid attribute name.")) } else { e })?; show(x, t, ep, vec![n]).await?; ok }
            "DOM.removeAttribute" => { let n = t.node_of(p).await?; t.call(n, "function(k){this.removeAttribute(k)}", vec![json!({ "value": need(p, "name")? })], true).await?; show(x, t, ep, vec![n]).await?; ok }
            "DOM.setNodeValue" => { let n = t.node_of(p).await?; if t.call_value(n, "function(v){const k=[3,4,7,8].includes(this.nodeType);if(k)this.nodeValue=v;return k}", vec![json!({ "value": need(p, "value")? })]).await? != json!(true) { return Err(err("Can only set value of text nodes or processing instructions")); } ok }
            "DOM.removeNode" => { let n = t.node_of(p).await?; t.call(n, "function(){this.remove()}", vec![], true).await?; ok }
            "DOM.getAttributes" => { let n = t.node_of(p).await?; json!({ "attributes": t.page.with_node(n, |v, n| attrs_json(v.doc, n)).await? }) }
            "DOM.focus" => { let n = t.node_of(p).await?; if t.call_value(n, FOCUS, vec![]).await? != json!(true) { return Err(err("Element is not focusable")); } ok }
            "DOM.scrollIntoViewIfNeeded" => { let n = t.node_of(p).await?; match t.call_value(n, "function(){const e=this.nodeType===1?this:this.parentElement;if(!e||!e.isConnected)return false;if(!e.checkVisibility())return 0;e.scrollIntoViewIfNeeded(true);return true}", vec![]).await? { Value::Bool(true) => {} Value::Bool(false) => return Err(err("Node is detached from document")), _ => return Err(err("Node does not have a layout object")) } if base_of(n) != 0 { t.page.window_of(n, true).await?; } ok }
            "DOM.getContentQuads" => {
                let n = t.node_of(p).await?;
                let v = t.call_value(n, "function(){const e=this.nodeType===1?this:this.parentElement;if(!e)return [];const c=e.ownerDocument.defaultView.getComputedStyle(e),g=k=>parseFloat(c.getPropertyValue(k))||0;
                    const [t,r,b,l]=['top','right','bottom','left'].map(s=>g('border-'+s+'-width')+g('padding-'+s));
                    return Array.from(e.getClientRects()).filter(a=>a.width||a.height).map(a=>{
                        const x=a.left+l,y=a.top+t,X=Math.max(x,a.right-r),Y=Math.max(y,a.bottom-b);
                        return [x,y,X,y,X,Y,x,Y]})}", vec![]).await?;
                if v.as_array().is_none_or(Vec::is_empty) { return Err(err("Could not compute content quads.")); }
                let at = if base_of(n) == 0 { [0.0; 2] } else { t.page.window_of(n, false).await?.into() };
                json!({ "quads": v.as_array().into_iter().flatten().map(|q| q.as_array().into_iter().flatten().enumerate().map(|(i, c)| c.as_f64().unwrap_or(0.0) + at[i % 2]).collect::<Vec<_>>()).collect::<Vec<_>>() })
            }
            "DOM.getBoxModel" => {
                let n = t.node_of(p).await?;
                let v = t.call_value(n, "function(){if(this.nodeType!==1)return null;const r=this.getBoundingClientRect();if(!r.width&&!r.height)return null;const c=this.ownerDocument.defaultView.getComputedStyle(this),g=k=>parseFloat(c.getPropertyValue(k))||0,S=['top','right','bottom','left'];return [r.left,r.top,r.right,r.bottom,...S.map(s=>g('border-'+s+'-width')),...S.map(s=>g('padding-'+s)),...S.map(s=>g('margin-'+s))]}", vec![]).await?;
                let a: Vec<f64> = v.as_array().map(|a| a.iter().map(|n| n.as_f64().unwrap_or(0.0)).collect()).unwrap_or_default();
                if a.len() < 16 { return Err(err("Could not compute box model.")); }
                let q = |l: f64, tp: f64, r: f64, bt: f64| json!([l, tp, r, tp, r, bt, l, bt]);
                let (x, y) = if base_of(n) == 0 { (0.0, 0.0) } else { t.page.window_of(n, false).await? };
                let (l, tp, r, bt) = (a[0] + x, a[1] + y, a[2] + x, a[3] + y); let (bo, pa, ma) = (&a[4..8], &a[8..12], &a[12..16]);
                json!({ "model": { "border": q(l, tp, r, bt), "margin": q(l - ma[3], tp - ma[0], r + ma[1], bt + ma[2]), "padding": q(l + bo[3], tp + bo[0], r - bo[1], bt - bo[2]),
                    "content": q(l + bo[3] + pa[3], tp + bo[0] + pa[0], r - bo[1] - pa[1], bt - bo[2] - pa[2]), "width": (r - l).round() as i64, "height": (bt - tp).round() as i64 } })
            }
            "DOM.getNodeForLocation" => {
                { let v = lock(&t.st).viewport; if f(p, "x") < 0.0 || f(p, "y") < 0.0 || f(p, "x") >= v.width as f64 || f(p, "y") >= v.height as f64 { return Err(err("No node found at given location")); } }
                let n = t.page.node_at(f(p, "x"), f(p, "y")).await?.ok_or_else(|| err("No node found at given location"))?;
                let frame = if base_of(n) == 0 { 0 } else { t.page.frames().await?.iter().find(|f| f.base == base_of(n)).map_or(0, |f| f.id) };
                show(x, t, ep, vec![n]).await?; let n = enc_node(ep, n); json!({ "backendNodeId": n, "nodeId": n, "frameId": frame_name(t, frame) })
            }
            "DOM.getFrameOwner" => {
                let (id, l) = (need(p, "frameId")?, t.page.frames().await?); let f = l.iter().find(|f| f.parent.is_some() && frame_name(t, f.id) == id).ok_or_else(|| err("Frame with the given id was not found."))?;
                let base = l.iter().find(|x| Some(x.id) == f.parent).map_or(0, |x| x.base); let n = enc_node(ep, base + f.node.unwrap_or(0)); json!({ "backendNodeId": n, "nodeId": n })
            }
            "DOM.setFileInputFiles" => {
                let n = t.node_of(p).await?;
                let files = p.get("files").and_then(Value::as_array).ok_or_else(|| bad("files"))?.iter().filter_map(|f| f.as_str().map(str::to_string)).collect::<Vec<_>>();
                crate::files::choose(self.srv.browser()?, &t.page, n, &files).await.map_err(|e| match e { crate::files::Refused::Off(m) | crate::files::Refused::Bad(m) => err(&m) })?; ok
            }
            _ => return Err(no_method(m)),
        })
    }

    async fn net_cmd(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
        let ok = json!({}); let url = || lock(&t.st).url.clone();
        // Only a request that waits for this session can be answered, and only once
        let answer = |id: u64, a: InterceptAction| -> Res { let mut f = lock(&x.flags); let was = f.held.len(); f.held.retain(|h| *h != id); let had = f.held.len() < was; drop(f); if had && t.page.resolve_request(id, a) { Ok(json!({})) } else { Err(bad("Invalid InterceptionId.")) } };
        let paused = |k: &str| -> Res<u64> { if lock(&x.flags).fetch.is_none() { return Err(err("Fetch domain is not enabled")); } need(p, k)?.strip_prefix("interception-job-").and_then(|r| r.split('.').next()).and_then(|r| r.parse().ok()).ok_or_else(|| bad("Invalid InterceptionId.")) };
        let unb64 = |k: &str| -> Res<Option<Vec<u8>>> { s(p, k).map(|d| B64.decode(d).map_err(|_| bad(format!("{k}: invalid base64")))).transpose() };
        Ok(match m {
            "Network.enable" => { lock(&x.flags).network = true; ok }
            "Network.disable" => { lock(&x.flags).network = false; ok }
            "Network.setExtraHTTPHeaders" => { let h = headers_obj(p.get("headers"))?; lock(&t.st).headers = h; t.update_headers().await?; ok }
            "Network.setUserAgentOverride" => { set_ua(t, p).await?; ok }
            "Network.setCacheDisabled" => { lock(&t.st).no_cache = b(p, "cacheDisabled") && !lock(&self.conf).keep_cache; t.update_headers().await?; ok }
            "Network.setBypassServiceWorker" => ok, // service workers never handle requests here
            "Network.setBlockedURLs" => {
                let l = p.get("urls").and_then(Value::as_array).map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect::<Vec<_>>())
                    .or_else(|| p.get("urlPatterns").and_then(Value::as_array).map(|a| a.iter().filter(|u| u.get("block").and_then(Value::as_bool).unwrap_or(true)).filter_map(|u| s(u, "urlPattern").map(str::to_string)).collect())).unwrap_or_default();
                lock(&t.st).blocked = l; t.update_intercept().await?; ok
            }
            "Network.emulateNetworkConditions" | "Network.emulateNetworkConditionsByRule" => {
                let none = |v: &Value| !b(v, "offline") && f(v, "latency") <= 0.0 && f(v, "downloadThroughput") <= 0.0 && f(v, "uploadThroughput") <= 0.0;
                if !none(p) || p.get("matchedNetworkConditions").and_then(Value::as_array).is_some_and(|a| !a.iter().all(none)) { return Err(unsup("Network throttling and offline mode")); } ok
            }
            "Network.getResponseBody" => {
                let rid = need(p, "requestId")?;
                let (id, mime) = { let st = lock(&t.st); let id = *st.rids.get(rid).ok_or_else(|| err("No resource with given identifier found"))?; (id, st.reqs.get(&id).map(|r| r.mime.clone()).unwrap_or_default()) };
                let d = t.page.response_body(id).await?; let texty = mime.starts_with("text/") || ["json", "javascript", "xml", "ecmascript"].iter().any(|k| mime.contains(k));
                match std::str::from_utf8(&d) { Ok(z) if texty || d.is_empty() => json!({ "body": z, "base64Encoded": false }), _ => json!({ "body": B64.encode(&d), "base64Encoded": true }) }
            }
            "Network.getRequestPostData" => { let st = lock(&t.st); json!({ "postData": st.rids.get(need(p, "requestId")?).and_then(|i| st.reqs.get(i)).and_then(|r| r.post.clone()).ok_or_else(|| err("No post data available for the request"))? }) }
            "Network.getCookies" => {
                let urls: Vec<url::Url> = match p.get("urls").and_then(Value::as_array) { Some(a) => a.iter().filter_map(|u| url::Url::parse(u.as_str()?).ok()).collect(), None => url::Url::parse(&url()).into_iter().collect() };
                json!({ "cookies": t.page.context().cookies().iter().filter(|c| urls.iter().any(|u| cookie_matches(c, u))).map(cookie_json).collect::<Vec<_>>() })
            }
            "Network.getAllCookies" => json!({ "cookies": t.page.context().cookies().iter().map(cookie_json).collect::<Vec<_>>() }),
            "Network.setCookie" => { if s(p, "url").is_none_or(str::is_empty) && s(p, "domain").is_none_or(str::is_empty) { return Err(bad("At least one of the url or domain needs to be specified")); } t.page.context().set_cookie(parse_cookie(p, &url())?).map_err(no_cookie)?; json!({ "success": true }) }
            "Network.setCookies" => { set_cookies(t.page.context(), p, &url())?; ok }
            "Network.deleteCookies" => {
                let n = need(p, "name")?; let host = s(p, "url").and_then(|u| url::Url::parse(u).ok()).and_then(|u| u.host_str().map(str::to_string));
                let d = s(p, "domain").map(str::to_string).or(host).or_else(|| url::Url::parse(&url()).ok().and_then(|u| u.host_str().map(str::to_string)));
                t.page.context().delete_cookie(n, d.as_deref(), s(p, "path")); ok
            }
            "Network.clearBrowserCookies" => { t.page.context().clear_cookies(); ok }
            "Network.canClearBrowserCookies" => json!({ "result": true }),
            "Network.canClearBrowserCache" => json!({ "result": false }),
            "Network.clearBrowserCache" => return Err(unsup("Clearing the HTTP cache")),
            "Fetch.enable" => {
                if p.get("patterns").is_some_and(|l| !l.is_array()) { return Err(bad("Invalid parameters: patterns: array expected")); }
                let l = match p.get("patterns").and_then(Value::as_array).filter(|a| !a.is_empty()) {
                    None => vec![("*".to_string(), None)],
                    Some(a) => {
                        for q in a {
                            if let Some(k) = q.get("requestStage").filter(|k| !matches!(k.as_str(), Some("Request" | "Response"))) { return Err(bad(format!("Unsupported request stage {k}"))); }
                            if let Some(k) = q.get("resourceType").filter(|k| k.as_str().is_none_or(|k| !TYPES.contains(&k))) { return Err(bad(format!("Unknown resource type in fetch filter: {k}"))); }
                            if q.get("urlPattern").is_some_and(|u| !u.is_string()) { return Err(bad("Invalid parameters: urlPattern: string value expected")); }
                        }
                        if a.iter().any(|q| s(q, "requestStage") == Some("Response")) { return Err(unsup("Pausing at the response stage")); } a.iter().map(|q| (s(q, "urlPattern").unwrap_or("*").to_string(), s(q, "resourceType").map(str::to_string))).collect() }
                };
                { let mut f = lock(&x.flags); f.fetch = Some(l); f.sign_in = b(p, "handleAuthRequests"); } t.update_intercept().await?; ok
            }
            "Fetch.disable" => { t.release(x).await?; ok }
            "Fetch.continueRequest" => {
                if b(p, "interceptResponse") { return Err(unsup("Pausing at the response stage")); }
                let id = paused("requestId")?; answer(id, InterceptAction::Continue { url: s(p, "url").map(str::to_string), method: s(p, "method").map(str::to_string), headers: headers_list(p.get("headers"))?, body: unb64("postData")? })?
            }
            "Fetch.fulfillRequest" => {
                let mut h = headers_list(p.get("responseHeaders"))?.unwrap_or_default();
                if let Some(raw) = unb64("binaryResponseHeaders")? { h.extend(raw.split(|c| *c == 0).filter_map(|l| String::from_utf8_lossy(l).split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))); if let Some(x) = h.iter().find(|x| !header_check::token(&x.0) || !header_check::header_value(&x.1)) { return Err(bad(format!("Invalid header: {}", x.0))); } }
                let status = p.get("responseCode").and_then(Value::as_u64).filter(|c| (100..600).contains(c)).ok_or_else(|| bad("Invalid http status code or phrase"))? as u16;
                let id = paused("requestId")?; answer(id, InterceptAction::Fulfill { status, status_text: s(p, "responsePhrase").unwrap_or("").into(), headers: h, body: unb64("body")?.unwrap_or_default() })?
            }
            "Fetch.failRequest" => { let id = paused("requestId")?; let r = need(p, "errorReason")?; if !REASONS.contains(&r) { return Err(bad("Unknown errorReason")); } answer(id, InterceptAction::Fail { reason: snake(r) })? }
            "Fetch.continueResponse" | "Fetch.getResponseBody" | "Fetch.takeResponseBodyAsStream" => return Err(err("Can only get response body on requests captured after headers received; pausing at the response stage is not supported")),
            "Fetch.continueWithAuth" => {
                let (id, c) = (paused("requestId")?, &p["authChallengeResponse"]);
                let go = InterceptAction::Continue { url: None, method: None, headers: None, body: None };
                let a = match s(c, "response") {
                    Some("Default" | "CancelAuth") => go,
                    Some("ProvideCredentials") => {
                        if s(p, "requestId").is_some_and(|r| r.ends_with(".other")) { return Err(unsup("Signing in with anything but HTTP Basic")); }
                        InterceptAction::Auth { user: s(c, "username").unwrap_or("").into(), password: s(c, "password").unwrap_or("").into() }
                    }
                    _ => return Err(bad("Unrecognized authChallengeResponse")),
                };
                if s(p, "requestId").is_some_and(|r| r.ends_with(".0")) { return Err(bad("authChallengeResponse not expected.")); }
                answer(id, a)?
            }
            _ => return Err(no_method(m)),
        })
    }

    async fn other_cmd(self: &Arc<Self>, x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
        let ok = json!({}); let ep = t.epoch();
        Ok(match m {
            "Log.enable" => { lock(&x.flags).log = true; ok }
            "Log.disable" => { lock(&x.flags).log = false; ok }
            "Log.clear" => ok,
            // Domains that have nothing to report in this engine; being on or off makes no difference.
            "Performance.enable" | "Performance.disable" | "Security.enable" | "Security.disable" | "CSS.enable" | "CSS.disable" | "Accessibility.enable" | "Accessibility.disable" | "Inspector.enable" | "Inspector.disable"
            | "ServiceWorker.enable" | "ServiceWorker.disable" | "Overlay.disable" | "Audits.enable" | "Audits.disable" | "Log.startViolationsReport" | "Log.stopViolationsReport" => ok,
            "Security.setIgnoreCertificateErrors" => return self.ignore_certs(p),
            "Performance.setTimeDomain" => { if !matches!(need(p, "timeDomain")?, "timeTicks" | "threadTicks") { return Err(err("Invalid time domain specification.")); } ok }
            "Performance.getMetrics" => {
                let n = t.page.with_view(|v| v.doc.nodes.len()).await?;
                let mem = t.page.eval("performance.memory?[performance.memory.usedJSHeapSize,performance.memory.totalJSHeapSize]:null").await.unwrap_or(Value::Null);
                let mut l = vec![("Timestamp", json!(mono())), ("Documents", json!(1)), ("Frames", json!(1)), ("Nodes", json!(n))];
                if let Some(a) = mem.as_array() { l.push(("JSHeapUsedSize", a[0].clone())); l.push(("JSHeapTotalSize", a[1].clone())); }
                json!({ "metrics": l.into_iter().map(|(n, v)| json!({ "name": n, "value": v })).collect::<Vec<_>>() })
            }
            "Accessibility.getFullAXTree" => json!({ "nodes": t.page.with_view(move |v| ax_tree(v.doc, ep)).await? }),
            "Accessibility.getRootAXNode" => { let l = t.page.with_view(move |v| ax_tree(v.doc, ep)).await?; json!({ "node": l.first() }) }
            "Accessibility.getPartialAXTree" => { let id = enc_node(ep, t.node_of(p).await?); let l = t.page.with_view(move |v| ax_tree(v.doc, ep)).await?; json!({ "nodes": l.into_iter().filter(|n| n["backendDOMNodeId"] == json!(id)).collect::<Vec<_>>() }) }
            "Accessibility.queryAXTree" => {
                let root = t.node_of(p).await?; let (name, role) = (s(p, "accessibleName").map(str::to_string), s(p, "role").map(str::to_string));
                let l = t.page.with_view(move |v| { let l = ax_tree(v.doc, ep); l.into_iter().filter(|n| n["ignored"] == json!(false) && n["backendDOMNodeId"].as_u64().and_then(|i| dec_node(ep, i)).is_some_and(|i| v.doc.contains(root, i))
                    && name.as_ref().is_none_or(|x| n.pointer("/name/value").and_then(Value::as_str) == Some(x)) && role.as_ref().is_none_or(|x| n.pointer("/role/value").and_then(Value::as_str) == Some(x))).collect::<Vec<_>>() }).await?;
                json!({ "nodes": l })
            }
            "CSS.getComputedStyleForNode" => { let n = t.node_of(p).await?; json!({ "computedStyle": t.call_value(n, "function(){const c=getComputedStyle(this);return Array.from({length:c.length},(_,i)=>({name:c[i],value:c.getPropertyValue(c[i])}))}", vec![]).await? }) }
            "CSS.getInlineStylesForNode" => { let n = t.node_of(p).await?; let v = t.call_value(n, "function(){const c=this.style;return {cssText:c.cssText,shorthandEntries:[],cssProperties:Array.from({length:c.length},(_,i)=>({name:c[i],value:c.getPropertyValue(c[i])}))}}", vec![]).await?; json!({ "inlineStyle": v }) }
            _ => return Err(no_method(m)),
        })
    }
}

/// document.open/write/close replaces the content without a navigation, but clients wait for new load events.
fn rewritten(t: Arc<Tgt>, loads: u64) {
    tokio::spawn(async move {
        let _ = t.page.wait_for_function("document.readyState==='complete'", Duration::from_secs(30)).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        { let mut st = lock(&t.st); if st.loads != loads { return; } st.lifecycle.retain(|l| matches!(l.0, "init" | "commit")); st.quiet_since = Instant::now(); }
        t.dom_loaded(); t.loaded();
    });
}
fn set_cookies(c: &Context, p: &Value, url: &str) -> Res<()> {
    let l = p.get("cookies").and_then(Value::as_array).ok_or_else(|| bad("cookies: array expected"))?.iter().map(|k| parse_cookie(k, url).map_err(|e| if e.message.starts_with("Sanitizing") { bad("Invalid cookie fields") } else { e })).collect::<Res<Vec<_>>>()?;
    for k in l { c.set_cookie(k).map_err(no_cookie)?; }
    Ok(())
}
/// A selector that cannot be read: the text of Chrome
fn query_error(e: CdpError) -> CdpError { if e.message.contains("DOMException") || e.message.contains("SyntaxError") { err("DOM Error while querying") } else { e } }
/// Of the answer of getProperties only what has a getter or a setter.
pub(crate) fn accessors(r: &Value) -> Value {
    json!({ "result": r["result"].as_array().into_iter().flatten().filter(|x| ["get", "set"].iter().any(|k| x.get(*k).is_some_and(|g| s(g, "type") == Some("function")))).collect::<Vec<_>>() })
}
/// Changes what the page is told about the device; null takes a value back.
async fn emulate(t: &Tgt, l: Value) -> Res<()> {
    let all = { let mut st = lock(&t.st); for (k, v) in l.as_object().into_iter().flatten() { if v.is_null() { st.emulate.remove(k); } else { st.emulate.insert(k.clone(), v.clone()); } } Value::Object(st.emulate.clone()) };
    Ok(t.page.set_emulation(all).await?)
}
async fn set_viewport(t: &Tgt, v: Viewport) -> Res<()> { t.page.set_viewport(v).await?; lock(&t.st).viewport = v; Ok(()) }
async fn set_ua(t: &Tgt, p: &Value) -> Res<()> {
    let ua = need(p, "userAgent")?; if let Some(l) = s(p, "acceptLanguage") { rl_engine::check_header("accept-language", l).map_err(|e| bad(e.to_string()))? } t.page.set_user_agent(ua).await?; // empty = back to the browser's own
    if let Some(l) = s(p, "acceptLanguage") { t.page.set_languages(Some(l).filter(|l| !l.is_empty())).await?; }
    let platform = s(p, "platform").filter(|n| !n.is_empty()).filter(|_| !ua.is_empty()); let had = lock(&t.st).emulate.contains_key("platform");
    if platform.is_some() || had { emulate(t, json!({ "platform": platform })).await?; }
    Ok(())
}
async fn emulation_cmd(t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
    match m {
        "Emulation.setDeviceMetricsOverride" => {
            if ["width", "height"].iter().any(|k| !(0.0..=1e7).contains(&f(p, k))) { return Err(bad("Width and height values must be positive, not greater than 10000000")); }
            let (w, h) = (f(p, "screenWidth"), f(p, "screenHeight")); let mobile = b(p, "mobile"); let o = &p["screenOrientation"];
            let screen = if w > 0.0 && h > 0.0 { json!([w, h]) } else if mobile && f(p, "width") > 0.0 && f(p, "height") > 0.0 { json!([f(p, "width"), f(p, "height")]) } else { Value::Null };
            let side = match s(o, "type") { None => Value::Null, Some(k) => { let k = ["portraitPrimary", "portraitSecondary", "landscapePrimary", "landscapeSecondary"].iter().find(|x| **x == k).ok_or_else(|| bad("Invalid screen orientation type value"))?; json!([k.replace('P', "-p").replace('S', "-s"), f(o, "angle")]) } };
            emulate(t, json!({ "screen": screen, "orientation": side })).await?;
            let d = Viewport::default(); let or = |v: f64, d: u32| if v > 0.0 { v as u32 } else { d }; let z = f(p, "deviceScaleFactor");
            set_viewport(t, Viewport { width: or(f(p, "width"), d.width), height: or(f(p, "height"), d.height), device_scale_factor: if z > 0.0 { z as f32 } else { 1.0 }, mobile }).await?;
        }
        "Emulation.clearDeviceMetricsOverride" => { emulate(t, json!({ "screen": null, "orientation": null })).await?; set_viewport(t, Viewport::default()).await? }
        "Emulation.resetPageScaleFactor" => {} // the page is never zoomed here
        "Emulation.setVisibleSize" => { let mut v = lock(&t.st).viewport; v.width = f(p, "width").max(1.0) as u32; v.height = f(p, "height").max(1.0) as u32; set_viewport(t, v).await? }
        "Emulation.setUserAgentOverride" => set_ua(t, p).await?,
        "Emulation.setFocusEmulationEnabled" => {} // pages always have focus here
        "Emulation.setTouchEmulationEnabled" => {
            let n = p.get("maxTouchPoints").and_then(Value::as_u64).unwrap_or(1); if !(1..=16).contains(&n) { return Err(bad("Touch points must be between 1 and 16")); }
            emulate(t, json!({ "touch": if b(p, "enabled") { json!(n) } else { Value::Null } })).await?;
        }
        "Emulation.setEmulatedMedia" => {
            let mut m = rl_engine::MediaPrefs { print: match s(p, "media").unwrap_or("") { "" | "screen" => false, "print" => true, _ => return Err(unsup("This media type")) }, ..Default::default() };
            for x in p.get("features").and_then(Value::as_array).into_iter().flatten() {
                match (s(x, "name").unwrap_or(""), s(x, "value").unwrap_or("")) {
                    (_, "" | "no-preference" | "none") | ("prefers-color-scheme", "light") => {}
                    ("prefers-color-scheme", "dark") => m.dark = true, ("prefers-reduced-motion", "reduce") => m.reduced_motion = true,
                    (n, v) => return Err(unsup(&format!("Emulating {n}: {v}"))),
                }
            }
            t.page.set_media(m).await?;
        }
        // both for this page alone; an empty name ends the override
        "Emulation.setTimezoneOverride" => t.page.set_timezone(Some(need(p, "timezoneId")?).filter(|z| !z.is_empty())).await.map_err(|e| bad(e.to_string()))?,
        "Emulation.setLocaleOverride" => t.page.set_locale(s(p, "locale").filter(|l| !l.is_empty())).await.map_err(|e| bad(e.to_string()))?,
        "Emulation.setScriptExecutionDisabled" => if b(p, "value") { return Err(unsup("Disabling scripts")); },
        "Emulation.setCPUThrottlingRate" => if f(p, "rate") > 1.0 { return Err(unsup("CPU throttling")); },
        "Emulation.setDefaultBackgroundColorOverride" => match p.get("color") {
            None => lock(&t.st).clear_bg = false,
            Some(c) if c.get("a").and_then(Value::as_f64) == Some(0.0) => lock(&t.st).clear_bg = true,
            Some(_) => return Err(unsup("A page background other than transparent")),
        },
        "Emulation.setEmulatedVisionDeficiency" => if !matches!(s(p, "type").unwrap_or("none"), "none") { return Err(unsup("Vision deficiency emulation")); },
        "Emulation.clearGeolocationOverride" | "Emulation.clearIdleOverride" => {}
        "Emulation.setGeolocationOverride" => return Err(unsup("Geolocation")),
        "Emulation.setEmitTouchEventsForMouse" => if b(p, "enabled") { return Err(unsup("Touch events for mouse input")); },
        "Emulation.canEmulate" => return Ok(json!({ "result": true })),
        _ => return Err(no_method(m)),
    }
    Ok(json!({}))
}
/// Puts the focus on an element and says whether it took it; a page that moves it on at once does not count as a refusal.
const FOCUS: &str = "function(){if(!this.focus||!this.checkVisibility({visibilityProperty:true}))return false;const at=()=>this.getRootNode().activeElement===this;if(at())return true;let hit=false;const f=()=>{hit=true};this.addEventListener('focus',f,true);try{this.focus()}finally{this.removeEventListener('focus',f,true)}return hit||at()}";
/// Databases and caches of the open page
const CLEAR_DB: &str = "(async()=>{for(const d of await indexedDB.databases())await new Promise((ok,no)=>{const r=indexedDB.deleteDatabase(d.name);r.onsuccess=ok;r.onerror=()=>no(r.error);r.onblocked=()=>no(new Error('the page has the database '+d.name+' open'))});return 1})()";
const CLEAR_CACHES: &str = "(async()=>{for(const k of await caches.keys())await caches.delete(k);return 1})()";
const TOUCH: &str = "(function(type,pts){const x=pts[0]||globalThis.__none||[0,0],el=document.elementFromPoint(x[0],x[1])||document.body;if(!el)return;const l=pts.map((q,i)=>({identifier:i,target:el,clientX:q[0],clientY:q[1],pageX:q[0]+scrollX,pageY:q[1]+scrollY,screenX:q[0],screenY:q[1],radiusX:1,radiusY:1,force:1,rotationAngle:0}));const e=new Event(type,{bubbles:true,cancelable:type!=='touchcancel',composed:true}),up=type==='touchend'||type==='touchcancel';for(const [k,v] of [['touches',up?[]:l],['targetTouches',up?[]:l],['changedTouches',l]])Object.defineProperty(e,k,{value:v});return el.dispatchEvent(e)})";
async fn mouse(t: &Tgt, k: &str, x: f64, y: f64, bt: i32) -> Res<()> { Ok(t.page.dispatch_mouse(k, x, y, bt).await?) }
async fn input_cmd(x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
    match m {
        "Input.dispatchMouseEvent" => {
            let bt = match s(p, "button") { None | Some("none" | "left") => 0, Some("middle") => 1, Some("right") => 2, Some("back") => 3, Some("forward") => 4, _ => return Err(bad("Invalid mouse button")) };
            let k = match need(p, "type")? { "mousePressed" => "mousedown", "mouseReleased" => "mouseup", "mouseMoved" => "mousemove", "mouseWheel" => "wheel", o => return Err(bad(format!("Unknown mouse event type {o}"))) };
            if k == "wheel" && !(p["deltaX"].is_number() && p["deltaY"].is_number()) { return Err(bad("'deltaX' and 'deltaY' are expected for mouseWheel event")); }
            t.page.dispatch_click(k, f(p, "x"), f(p, "y"), bt, f(p, "clickCount") as u32, Some(f(p, "modifiers") as u32)).await?;
            if k == "wheel" { t.page.scroll(None, f(p, "deltaX"), f(p, "deltaY")).await?; }
        }
        "Input.dispatchKeyEvent" => {
            let k = match need(p, "type")? { "keyDown" | "rawKeyDown" => "keydown", "keyUp" => "keyup", "char" => "char", o => return Err(bad(format!("Unknown key event type {o}"))) };
            t.page.key_event(k, s(p, "key").unwrap_or(""), s(p, "code").unwrap_or(""), s(p, "text").filter(|x| !x.is_empty()), p.get("modifiers").and_then(Value::as_u64).unwrap_or(0) as u32, b(p, "autoRepeat")).await?;
        }
        "Input.insertText" => { t.page.dispatch_key("insertText", "", "", Some(need(p, "text")?), 0).await?; }
        "Input.dispatchTouchEvent" | "Input.synthesizeTapGesture" => {
            let tap = m.ends_with("Gesture");
            let pts: Vec<(f64, f64)> = if tap { vec![(f(p, "x"), f(p, "y"))] } else { p.get("touchPoints").and_then(Value::as_array).map(|a| a.iter().map(|q| (f(q, "x"), f(q, "y"))).collect()).unwrap_or_default() };
            let fire = |k: &'static str, l: Vec<(f64, f64)>| async move { Ok::<bool, CdpError>(t.page.eval(&format!("{TOUCH}({},{})", json!(k), json!(l))).await? != json!(false)) };
            let kinds: &[&str] = if tap { &["touchStart", "touchEnd"] } else { &[need(p, "type")?] };
            if !tap && pts.is_empty() && matches!(kinds[0], "touchStart" | "touchMove") { return Err(bad("TouchStart and TouchMove must have at least one touch point.")); }
            for _ in 0..if tap { p.get("tapCount").and_then(Value::as_u64).unwrap_or(1).clamp(1, 20) } else { 1 } { for k in kinds {
                match *k {
                    "touchStart" => { let go = fire("touchstart", pts.clone()).await?; if let Some(q) = pts.first() { lock(&x.flags).touch = Some((q.0, q.1, go)); } }
                    "touchMove" => { fire("touchmove", pts.clone()).await?; if let Some(q) = pts.first() { lock(&x.flags).touch = Some((q.0, q.1, false)); } }
                    "touchEnd" => { let Some((a, c, go)) = lock(&x.flags).touch.take() else { return Err(err("Must send a TouchStart first to start a new touch.")) }; if fire("touchend", vec![(a, c)]).await? && go { mouse(t, "mousemove", a, c, 0).await?; mouse(t, "mousedown", a, c, 0).await?; mouse(t, "mouseup", a, c, 0).await?; } }
                    "touchCancel" => { let l = lock(&x.flags).touch.take(); if let Some((a, c, _)) = l { fire("touchcancel", vec![(a, c)]).await?; } }
                    o => return Err(bad(format!("Unknown touch event type {o}"))),
                }
            } }
        }
        "Input.setIgnoreInputEvents" => if b(p, "ignore") { return Err(unsup("Ignoring input events")); },
        "Input.setInterceptDrags" => { lock(&x.flags).drag = b(p, "enabled"); t.update_drags().await; }
        "Input.dispatchDragEvent" => {
            let k = need(p, "type")?; if !["dragEnter", "dragOver", "drop", "dragCancel"].contains(&k) { return Err(bad(format!("Unknown drag event type {k}"))); }
            if p["data"]["files"].as_array().is_some_and(|l| !l.is_empty()) { return Err(unsup("Dragging files")); }
            t.page.drag_event(k, f(p, "x"), f(p, "y"), &p["data"], p.get("modifiers").and_then(Value::as_u64).unwrap_or(0) as u32).await?;
        }
        _ => return Err(no_method(m)),
    }
    Ok(json!({}))
}

// ---- rendering ----
async fn shot(srv: &Server, t: &Tgt, p: &Value, fmt: &str) -> Res<Vec<u8>> {
    let format = match fmt { "png" => rl_layout::ImageFormat::Png, "jpeg" => rl_layout::ImageFormat::Jpeg { quality: p.get("quality").and_then(Value::as_u64).unwrap_or(80).min(100) as u8 }, o => return Err(unsup(&format!("Image format {o}"))) };
    let beyond = b(p, "captureBeyondViewport");
    let clip = p.get("clip").filter(|c| c.is_object());
    let vp = lock(&t.st).viewport;
    // max sizes of a screencast shrink the picture
    let shrink = [("maxWidth", vp.width), ("maxHeight", vp.height)].iter().filter_map(|(k, v)| p.get(*k).and_then(Value::as_f64).map(|m| m / *v as f64)).fold(1.0f64, f64::min);
    let o = rl_layout::ScreenshotOptions {
        full_page: beyond && clip.is_none(), format, omit_background: lock(&t.st).clear_bg,
        clip: clip.map(|c| rl_layout::Clip { x: f(c, "x") as f32, y: f(c, "y") as f32, width: f(c, "width") as f32, height: f(c, "height") as f32 }),
        scale: match clip.map(|c| f(c, "scale")).filter(|z| *z > 0.0 && *z != 1.0) { Some(z) => Some(z as f32 * vp.device_scale_factor), None if shrink < 1.0 => Some(shrink as f32), None => None },
        ..Default::default()
    };
    Ok(rl_layout::screenshot(&t.page, srv.browser()?, o).await?)
}
async fn pdf(srv: &Server, t: &Tgt, p: &Value) -> Res<Vec<u8>> {
    if b(p, "displayHeaderFooter") { return Err(unsup("PDF headers and footers")); }
    let ranges = s(p, "pageRanges").unwrap_or("").split(',').filter(|r| !r.trim().is_empty()).map(|r| rl_layout::page_range(r).ok_or_else(|| err("Page range syntax error"))).collect::<Res<Vec<_>>>()?;
    let g = |k: &str, d: f32| p.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32); let m = 0.4;
    let o = rl_layout::PdfOptions { reader_mode: false, node: None, strip: vec![], paper_width: g("paperWidth", 8.5), paper_height: g("paperHeight", 11.0), margins: [g("marginTop", m), g("marginRight", m), g("marginBottom", m), g("marginLeft", m)],
        landscape: b(p, "landscape"), scale: g("scale", 1.0), print_background: b(p, "printBackground"), ranges };
    Ok(rl_layout::pdf(&t.page, srv.browser()?, o).await?)
}

// ---- DOM as JSON ----
/// Plain text, XPath or CSS: every node one of them finds, text first, as Chrome does.
const SEARCH: &str = include_str!("search.js");
/// Turns the node ids of a frame document into the ones clients use.
pub fn shift(v: &mut Value, base: NodeId) {
    if base == 0 { return; }
    match v {
        Value::Object(o) => for (k, x) in o { if matches!(k.as_str(), "nodeId" | "backendNodeId" | "parentId") { if let Some(n) = x.as_u64() { *x = json!(n + base as u64); } } else { shift(x, base); } },
        Value::Array(l) => for x in l { shift(x, base); },
        _ => {}
    }
}
/// The part of a node id that names its frame, 0 for the main frame
pub fn base_of(n: NodeId) -> NodeId { n & 0xff00_0000 }
fn frame_name(t: &Tgt, uid: u32) -> String { if uid == 0 { t.id.clone() } else { format!("{}-{uid}", t.id) } }
/// The main frame with the child frames below it, as `Page.getFrameTree` gives them.
async fn frame_tree(t: &Tgt) -> Res<Value> {
    let l = t.below().await; let mut below: HashMap<u32, Vec<Value>> = HashMap::new(); let main = t.frame();
    // parents come first in the list, so the last frames are ready first
    for f in l.iter().rev() {
        let p = f.parent.unwrap_or(0);
        let mut v = json!({ "frame": child_frame(t, f) }); if let Some(mut c) = below.remove(&f.id) { c.reverse(); v["childFrames"] = json!(c); }
        below.entry(p).or_default().push(v);
    }
    let mut v = json!({ "frame": main }); if let Some(mut c) = below.remove(&0) { c.reverse(); v["childFrames"] = json!(c); }
    Ok(v)
}
/// Every document of a child frame has its own loader.
fn loader_of(main: &str, f: &FrameInfo) -> String { format!("{main}.{}.{}", f.id, f.base >> 24) }
fn child_frame(t: &Tgt, f: &FrameInfo) -> Value {
        let mut v = t.frame(); let p = f.parent.unwrap_or(0);
        { let secure = if f.url.starts_with("https") { "Secure" } else { "InsecureScheme" }; let origin = if f.origin == "null" { "://" } else { &f.origin };
            for (k, x) in [("id", json!(frame_name(t, f.id))), ("parentId", json!(frame_name(t, p))), ("name", json!(f.name)), ("url", json!(f.url)), ("securityOrigin", json!(origin)), ("secureContextType", json!(secure)), ("loaderId", json!(loader_of(s(&v, "loaderId").unwrap_or(""), f)))] { v[k] = x; } }
        v
}
/// Puts the documents of child frames below their iframe elements, for `pierce`.
async fn add_frames(t: &Tgt, ep: u64, root: &mut Value) -> Res<()> {
    fn find(v: &mut Value, id: u64) -> Option<&mut Value> {
        if v["nodeId"] == json!(id) { return Some(v); }
        let Value::Object(o) = v else { return None };
        o.iter_mut().filter(|(k, _)| matches!(k.as_str(), "children" | "shadowRoots" | "contentDocument")).flat_map(|(_, x)| match x { Value::Array(l) => l.iter_mut().collect::<Vec<_>>(), x => vec![x] }).find_map(|x| find(x, id))
    }
    let l = t.page.frames().await?; let mut deep = 0;
    for f in &l {
        let (Some(node), Some(p)) = (f.node, f.parent.and_then(|p| l.iter().find(|x| x.id == p))) else { continue };
        let Some(at) = find(root, enc_node(ep, p.base + node)) else { continue };
        let (url, id) = (f.url.clone(), frame_name(t, f.id)); let id2 = id.clone();
        let (mut d, n) = t.page.with_frame_view(f.id, move |v| Ok::<_, CdpError>((tree_json(v.doc, DOC, ep, -1, true, &url, &id2)?, levels(v.doc, DOC)))).await??;
        // Frames sit inside each other, so together they must not be deeper either
        deep += n; if deep > DEEPEST { return Err(err(too_deep(deep))); }
        shift(&mut d, f.base); at["frameId"] = json!(id); at["contentDocument"] = d;
    }
    Ok(())
}
/// Tells a client about nodes before it gets their ids.
async fn show(x: &Arc<Sess>, t: &Arc<Tgt>, ep: u64, nodes: Vec<NodeId>) -> Res<()> {
    let nodes: Vec<NodeId> = nodes.into_iter().filter(|n| base_of(*n) == 0).collect(); // nodes of frames come with contentDocument
    if nodes.is_empty() || !lock(&x.flags).dom { return Ok(()); }
    let (x, t2) = (x.clone(), t.clone());
    t.page.with_view(move |v| {
        if t2.epoch() != ep { return; }
        let (d, url) = (&*v.doc, lock(&t2.st).url.clone());
        let view = crate::known_nodes::View { doc: d, id: &|n| enc_node(ep, n), json: &|n| node_json(d, n, ep, 0, false, &url, &t2.id) };
        for (m, p) in lock(&x.known).sync(&view, &nodes) { x.event(m, p); }
    }).await?;
    Ok(())
}
fn attrs_json(d: &Document, n: NodeId) -> Vec<String> { d.attrs(n).iter().flat_map(|a| [match &a.name.prefix { Some(p) if !p.is_empty() => format!("{p}:{}", a.name.local), _ => a.name.local.to_string() }, a.value.to_string()]).collect() }
/// Levels of nodes in one answer. The JSON of an answer is written, read and dropped level by level, and a page chooses how many it has.
pub const DEEPEST: usize = 600;
pub fn too_deep(n: usize) -> String { format!("The nodes are {n} levels deep, and one answer holds at most {DEEPEST}; ask for fewer levels at a time") }
/// How deep the tree below a node is, shadow trees too.
pub fn levels(d: &Document, n: NodeId) -> usize {
    let (mut most, mut stack) = (0, vec![(n, 1)]);
    while let Some((n, at)) = stack.pop() {
        if n as usize >= d.nodes.len() { continue; }
        most = most.max(at); stack.extend(d.children(n).map(|c| (c, at + 1)));
        if let NodeData::Element { shadow, .. } = &d.node(n).data { if *shadow != NIL { stack.push((*shadow, at + 1)); } }
    }
    most
}
/// `node_json` for a depth that a client chose
fn tree_json(d: &Document, n: NodeId, ep: u64, depth: i64, pierce: bool, url: &str, frame: &str) -> Res {
    if !(0..=DEEPEST as i64 / 2).contains(&depth) { let l = levels(d, n); if l > DEEPEST { return Err(err(too_deep(l))); } }
    Ok(node_json(d, n, ep, depth, pierce, url, frame))
}
/// Calls itself for every level: `tree_json` is the way in for depths that others choose.
fn node_json(d: &Document, n: NodeId, ep: u64, depth: i64, pierce: bool, url: &str, frame: &str) -> Value {
    if n as usize >= d.nodes.len() { return Value::Null; }
    let id = enc_node(ep, n); let node = d.node(n);
    let mut v = json!({ "nodeId": id, "backendNodeId": id, "localName": "", "nodeValue": "" });
    if node.parent != NIL { v["parentId"] = json!(enc_node(ep, node.parent)); }
    let (ty, name) = match &node.data {
        NodeData::Document => { v["documentURL"] = json!(url); v["baseURL"] = json!(url); v["xmlVersion"] = json!(""); v["frameId"] = json!(frame); v["compatibilityMode"] = json!(match d.quirks { rl_dom::Quirks::No => "NoQuirksMode", rl_dom::Quirks::Limited => "LimitedQuirksMode", rl_dom::Quirks::Full => "QuirksMode" }); (9, "#document".into()) }
        NodeData::Doctype { name, public_id, system_id } => { v["publicId"] = json!(public_id); v["systemId"] = json!(system_id); (10, name.clone()) }
        NodeData::Element { name, template, shadow, .. } => {
            v["localName"] = json!(&*name.local); v["attributes"] = json!(attrs_json(d, n));
            if &*name.local == "html" { v["frameId"] = json!(frame); }
            if *shadow != NIL { v["shadowRoots"] = json!([node_json(d, *shadow, ep, if pierce { depth } else { 0 }, pierce, url, frame)]); }
            if *template != NIL { v["templateContent"] = node_json(d, *template, ep, 0, false, url, frame); }
            (1, if &*name.ns == "http://www.w3.org/1999/xhtml" { name.local.to_ascii_uppercase().to_string() } else { name.local.to_string() })
        }
        NodeData::Text(t) => { v["nodeValue"] = json!(t); (3, "#text".into()) }
        NodeData::Comment(t) => { v["nodeValue"] = json!(t); (8, "#comment".into()) }
        NodeData::Pi { target, data } => { v["nodeValue"] = json!(data); (7, target.clone()) }
        NodeData::Fragment => (11, "#document-fragment".into()),
        NodeData::ShadowRoot { open, .. } => { v["shadowRootType"] = json!(if *open { "open" } else { "closed" }); (11, "#document-fragment".into()) }
    };
    v["nodeType"] = json!(ty); v["nodeName"] = json!(name);
    if matches!(ty, 1 | 9 | 11) {
        // like Chrome, whitespace-only text is left out
        let kids = crate::known_nodes::shown(d, n);
        v["childNodeCount"] = json!(kids.len());
        if depth != 0 { v["children"] = kids.iter().map(|c| node_json(d, *c, ep, if depth < 0 { depth } else { depth - 1 }, pierce, url, frame)).collect(); }
        // A text that is the only child always comes with its parent
        else if let [k] = kids[..] { if d.is_text(k) { v["children"] = json!([node_json(d, k, ep, 0, false, url, frame)]); } }
    }
    v
}

// ---- accessibility ----
pub(crate) fn ax_role(d: &Document, n: NodeId) -> String {
    if let Some(r) = d.attr(n, "role").and_then(|r| r.split_ascii_whitespace().next()) { return r.to_ascii_lowercase(); }
    (match d.tag(n) {
        "a" | "area" if d.attr(n, "href").is_some() => "link", "button" | "summary" => "button", "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading", "img" => if d.attr(n, "alt") == Some("") { "none" } else { "image" },
        "input" => match d.attr(n, "type").unwrap_or("text").to_ascii_lowercase().as_str() { "checkbox" => "checkbox", "radio" => "radio", "button" | "submit" | "reset" | "image" => "button", "range" => "slider", "number" => "spinbutton", "search" => "searchbox", "hidden" => "none", _ => "textbox" },
        "textarea" => "textbox", "select" => if d.attr(n, "multiple").is_some() { "listbox" } else { "combobox" }, "option" => "option", "ul" | "ol" | "menu" => "list", "li" => "listitem", "nav" => "navigation", "main" => "main", "aside" => "complementary",
        "header" => "banner", "footer" => "contentinfo", "section" => if d.attr(n, "aria-label").is_some() { "region" } else { "generic" }, "article" => "article", "form" => "form", "table" => "table", "tr" => "row", "td" => "cell", "th" => "columnheader", "p" => "paragraph",
        "dialog" => "dialog", "fieldset" | "details" => "group", "progress" => "progressbar", "hr" => "separator", "label" => "LabelText", "iframe" => "Iframe", "blockquote" => "blockquote", "code" => "code", "strong" => "strong", "em" => "emphasis", "figure" => "figure", _ => "generic",
    }).into()
}
pub(crate) fn squash(t: &str) -> String { t.split_whitespace().collect::<Vec<_>>().join(" ") }
pub(crate) fn ax_name(d: &Document, n: NodeId, role: &str) -> String {
    let by_id = |id: &str| d.descendants(DOC).find(|&e| d.attr(e, "id") == Some(id));
    if let Some(l) = d.attr(n, "aria-labelledby") { let t = l.split_ascii_whitespace().filter_map(by_id).map(|e| squash(&d.text_content(e))).collect::<Vec<_>>().join(" "); if !t.is_empty() { return t; } }
    if let Some(l) = d.attr(n, "aria-label").map(squash).filter(|l| !l.is_empty()) { return l; }
    match d.tag(n) {
        "img" | "area" => if let Some(a) = d.attr(n, "alt") { return squash(a); },
        "input" | "textarea" | "select" => {
            if role == "button" { if let Some(v) = d.attr(n, "value").or_else(|| d.attr(n, "alt")) { return squash(v); } return match d.attr(n, "type") { Some("submit") => "Submit".into(), Some("reset") => "Reset".into(), _ => String::new() }; }
            let lab = d.attr(n, "id").and_then(|id| d.descendants(DOC).find(|&e| d.tag(e) == "label" && d.attr(e, "for") == Some(id))).or_else(|| { let mut q = d.node(n).parent; while q != NIL { if d.tag(q) == "label" { return Some(q); } q = d.node(q).parent; } None });
            if let Some(l) = lab { let t = squash(&d.text_content(l)); if !t.is_empty() { return t; } }
            if let Some(x) = d.attr(n, "title").or_else(|| d.attr(n, "placeholder")) { return squash(x); }
            return String::new();
        }
        _ => {}
    }
    if matches!(role, "link" | "button" | "heading" | "option" | "cell" | "columnheader" | "tab" | "menuitem" | "checkbox" | "radio" | "switch" | "treeitem") {
        let mut t = String::new();
        for c in d.descendants(n) { match &d.node(c).data { NodeData::Text(x) if !matches!(d.tag(d.node(c).parent), "script" | "style") => { t.push_str(x); } NodeData::Element { .. } if d.tag(c) == "img" => { t.push(' '); t.push_str(d.attr(c, "alt").unwrap_or("")); t.push(' '); } _ => {} } }
        let t = squash(&t); if !t.is_empty() { return t; }
    }
    d.attr(n, "title").map(squash).unwrap_or_default()
}
fn ax_tree(d: &Document, ep: u64) -> Vec<Value> {
    let mut out = vec![];
    fn kids(d: &Document, n: NodeId) -> Vec<NodeId> {
        d.children(n).filter(|&c| match &d.node(c).data {
            NodeData::Text(t) => !t.trim().is_empty(),
            NodeData::Element { .. } => !matches!(d.tag(c), "script" | "style" | "head" | "template" | "noscript" | "meta" | "link") && d.attr(c, "hidden").is_none() && d.attr(c, "aria-hidden") != Some("true") && d.attr(c, "type") != Some("hidden")
                && !d.attr(c, "style").is_some_and(|x| { let x = x.replace(' ', ""); x.contains("display:none") || x.contains("visibility:hidden") }),
            _ => false,
        }).collect()
    }
    let mut stack = vec![(DOC, NIL)];
    while let Some((n, parent)) = stack.pop() {
        let id = enc_node(ep, n); let list = kids(d, n); let mut props = vec![];
        let (role, name) = match &d.node(n).data {
            NodeData::Document => ("RootWebArea".to_string(), d.title()),
            NodeData::Text(t) => ("StaticText".into(), squash(t)),
            _ => { let r = ax_role(d, n); let nm = ax_name(d, n, &r); (r, nm) }
        };
        let mut prop = |k: &str, ty: &str, v: Value| props.push(json!({ "name": k, "value": { "type": ty, "value": v } }));
        if n == DOC { prop("focusable", "booleanOrUndefined", json!(true)); }
        if role == "heading" { let l = d.attr(n, "aria-level").and_then(|x| x.parse().ok()).or_else(|| d.tag(n).strip_prefix('h').and_then(|x| x.parse::<u32>().ok())); if let Some(l) = l { prop("level", "integer", json!(l)); } }
        if matches!(role.as_str(), "checkbox" | "radio" | "switch") { let c = d.attr(n, "aria-checked").map(str::to_string).unwrap_or_else(|| d.attr(n, "checked").is_some().to_string()); prop("checked", "tristate", json!(c)); }
        for (a, k) in [("disabled", "disabled"), ("required", "required"), ("readonly", "readonly")] { if d.is_element(n) && (d.attr(n, a).is_some() || d.attr(n, &format!("aria-{a}")) == Some("true")) { prop(k, "boolean", json!(true)); } }
        if let Some(e) = d.attr(n, "aria-expanded") { prop("expanded", "booleanOrUndefined", json!(e == "true")); }
        if matches!(role.as_str(), "link" | "button" | "textbox" | "searchbox" | "checkbox" | "radio" | "combobox") && d.attr(n, "disabled").is_none() { prop("focusable", "booleanOrUndefined", json!(true)); }
        let ignored = matches!(role.as_str(), "none" | "presentation") || (role == "generic" && name.is_empty());
        let mut v = json!({ "nodeId": id.to_string(), "backendDOMNodeId": id, "ignored": ignored, "role": { "type": "role", "value": role }, "name": { "type": "computedString", "value": name }, "properties": props,
            "childIds": list.iter().map(|c| enc_node(ep, *c).to_string()).collect::<Vec<_>>() });
        if parent != NIL { v["parentId"] = json!(enc_node(ep, parent).to_string()); }
        if matches!(v.pointer("/role/value").and_then(Value::as_str), Some("textbox" | "searchbox" | "spinbutton" | "slider")) { if let Some(x) = d.attr(n, "value") { v["value"] = json!({ "type": "string", "value": x }); } }
        out.push(v);
        for c in list.into_iter().rev() { stack.push((c, n)); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn ask(c: &Arc<Conn>, rx: &mut UnboundedReceiver<String>, msg: Value) -> Value { c.on_message(&msg.to_string()).await; serde_json::from_str(&rx.recv().await.unwrap()).unwrap() }
    #[tokio::test]
    async fn dispatcher_without_engine() {
        let (c, mut rx) = Conn::open(Server::new(None), None);
        let v = ask(&c, &mut rx, json!({ "id": 1, "method": "Browser.getVersion" })).await;
        assert_eq!(v["id"], 1); assert_eq!(v["result"]["protocolVersion"], "1.3");
        for m in ["Nope.nothing", "Browser.nothing", "Page.enable", "nodot"] { assert_eq!(ask(&c, &mut rx, json!({ "id": 2, "method": m })).await["error"]["code"], -32601, "{m}"); }
        assert_eq!(ask(&c, &mut rx, json!({ "id": 3, "method": "Page.enable", "sessionId": "x" })).await["error"]["code"], -32001);
        assert_eq!(ask(&c, &mut rx, json!({ "method": "Browser.getVersion" })).await["error"]["code"], -32600);
        assert_eq!(ask(&c, &mut rx, json!({ "id": 4, "method": "Target.getBrowserContexts" })).await["result"]["browserContextIds"], json!([]));
        let e = ask(&c, &mut rx, json!({ "id": 5, "method": "Target.attachToBrowserTarget" })).await;
        assert_eq!(e["method"], "Target.attachedToTarget");
        let r: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        let v = ask(&c, &mut rx, json!({ "id": 6, "method": "Target.getTargets", "sessionId": r["result"]["sessionId"] })).await;
        assert_eq!(v["sessionId"], r["result"]["sessionId"]); assert_eq!(v["result"]["targetInfos"], json!([]));
        c.on_message("{bad").await; assert!(rx.recv().await.unwrap().contains("-32700"));
    }
    #[test]
    fn target_filters() {
        let f = Filter::parse(None); assert!(f.allows("page") && !f.allows("tab") && !f.allows("browser"));
        let f = Filter::parse(Some(&json!([{ "type": "page", "exclude": true }, {}]))); assert!(!f.allows("page") && f.allows("tab"));
    }
    #[test]
    fn globs() { assert!(glob("*", "")); assert!(glob("*.png", "http://a/b.png")); assert!(glob("http://a/?.js", "http://a/x.js")); assert!(glob("*a*b", "xaab")); assert!(!glob("*.png", "a.png?x")); assert!(!glob("", "a")); }
    #[test]
    fn ids_of_an_old_document_are_rejected() {
        assert_eq!(dec_node(1, enc_node(1, 7)), Some(7)); assert_eq!(dec_node(2, enc_node(1, 7)), None); assert_eq!(dec_node(3, enc_node(3, 0)), Some(0)); assert_eq!(dec_node(1, 0), None);
        assert_eq!(dec_ctx(2, enc_ctx(2, 0)), Some(0)); assert_eq!(dec_ctx(3, enc_ctx(2, 5)), None);
        let mut v = json!({ "result": { "type": "object", "objectId": "0.4" } }); wrap_result(3, &mut v);
        assert_eq!(v["result"]["objectId"], "3.0.4"); assert_eq!(dec_obj(3, "3.0.4").unwrap(), "0.4"); assert!(dec_obj(4, "3.0.4").is_err());
    }
    #[test]
    fn cookies() {
        let c = parse_cookie(&json!({ "name": "a", "value": "b", "url": "https://x.example.com/p" }), "").unwrap();
        assert_eq!((c.domain.as_str(), c.path.as_str(), c.secure), ("x.example.com", "/", true));
        let c = Cookie { domain: ".example.com".into(), path: "/a".into(), ..Default::default() };
        let m = |u: &str| cookie_matches(&c, &url::Url::parse(u).unwrap());
        assert!(m("http://www.example.com/a/b") && !m("http://www.example.com/ab") && !m("http://badexample.com/a"));
        assert!(parse_cookie(&json!({ "name": "a", "value": "b" }), "about:blank").is_err());
    }
    #[test]
    fn dom_and_ax_json() {
        let mut d = Document::new();
        let h = d.create_element("html"); d.append(DOC, h); let b = d.create_element("body"); d.append(h, b);
        let a = d.create_element("a"); d.set_attr(a, "href", "/x"); d.append(b, a); let t = d.create_text("Go  on"); d.append(a, t);
        let v = node_json(&d, DOC, 1, -1, false, "http://a/", "F");
        assert_eq!(v.pointer("/children/0/children/0/children/0/nodeName").unwrap(), "A"); assert_eq!(v.pointer("/children/0/children/0/children/0/attributes").unwrap(), &json!(["href", "/x"]));
        assert!(node_json(&d, DOC, 1, 1, false, "", "").pointer("/children/0/children").is_none());
        let ax = ax_tree(&d, 1); let l = ax.iter().find(|n| n["role"]["value"] == "link").unwrap(); assert_eq!(l["name"]["value"], "Go on"); assert_eq!(l["childIds"].as_array().unwrap().len(), 1);
    }
}
