//! WebMCP: tools that pages register for agents. The list lives here, the functions live in 29-webmcp.js.
//! Names, descriptions and results are written by web pages: whoever shows them to a model has to say so.
use crate::{api::{PageEvent, PageTool, ToolOutcome, ToolStatus, WaitUntil}, frames, ops::{self, Cur}, page::{Frame, PageInner}};
use anyhow::{anyhow, bail};
use serde_json::{Map, Value};
use std::{cell::{Cell, RefCell}, rc::{Rc, Weak}, time::Duration};
use tokio::sync::oneshot;

const MAX_TOOLS: usize = 500;
/// Name, texts and schemas of one tool
const MAX_DEF: usize = 256 << 10;
const MAX_INPUT: usize = 16 << 20;
const MAX_RESULT: usize = 16 << 20;
const MAX_CALLS: usize = 1000;

pub struct Tool { info: PageTool, exposed: Vec<String> }
enum From { Client(Option<oneshot::Sender<ToolOutcome>>), Page(Weak<Frame>) }
struct Call { id: u64, tool: u64, name: String, frame: Weak<Frame>, input: String, from: From, started: bool }
/// Per page
#[derive(Default)]
pub struct Calls { open: RefCell<Vec<Call>>, listening: Cell<bool>, changed: RefCell<Vec<(String, Vec<String>)>> }

fn good_name(n: &str) -> bool { (1..=128).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) }
/// Origin of a secure page, or None.
fn secure_origin(o: &str) -> Option<String> {
    let u = url::Url::parse(o).ok()?; let h = u.host_str()?;
    let local = h == "localhost" || h.ends_with(".localhost") || h == "[::1]" || h.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback());
    (u.scheme() == "https" || u.scheme() == "http" && local).then(|| u.origin().ascii_serialization())
}
fn sees(who: &Frame, owner: &Frame, t: &Tool) -> bool { frames::origin_key(who) == frames::origin_key(owner) || t.exposed.contains(&who.origin()) }

// ---------- called by the page ----------
/// The answer is a value, or "ErrorName: text" for the page to throw.
pub fn op<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, kind: &str, a: [v8::Local<'s, v8::Value>; 4]) -> Option<v8::Local<'s, v8::Value>> {
    let text = |s: &v8::PinScope, i: usize| crate::ops::text(s, a[i]); let num = |s: &v8::PinScope, i: usize| a[i].number_value(s).unwrap_or(0.0) as u64;
    let r = match kind {
        "add" => add(c, &text(s, 0), &text(s, 1), &text(s, 2), ops::list_arg(s, a[3])),
        "remove" => { let id = num(s, 0); remove(c, id); return None }
        "list" => { let l = list(c, &ops::list_arg(s, a[0])); return Some(ops::js_str(s, &l)) }
        "call" => { let (id, input) = (num(s, 0), text(s, 1)); call(c, id, input) }
        "cancel" => { cancel(&c.page, num(s, 0)); return None }
        "done" => { let error = (!a[1].is_null()).then(|| text(s, 1)); done(c, num(s, 0), error, text(s, 2)); return None }
        "listen" => { c.page.tools.listening.set(true); return None }
        k => Err(format!("NotSupportedError: tool {k}")),
    };
    Some(match r { Ok(id) => v8::Number::new(s, id as f64).into(), Err(e) => ops::js_str(s, &e) })
}
fn add(c: &Cur, def: &str, input: &str, output: &str, exposed: Vec<String>) -> Result<u64, String> {
    let f = &c.frame; let fail = |k: &str, m: &str| Err(format!("{k}: Failed to execute 'registerTool' on 'ModelContext': {m}"));
    if !f.alive.get() { return fail("InvalidStateError", "The document is not active.") }
    if !frames::allows(f, "tools") { return fail("NotAllowedError", "Access to the feature \"tools\" is disallowed by permissions policy.") }
    if def.len() + input.len() + output.len() > MAX_DEF { return fail("QuotaExceededError", "The tool is larger than 256 KB.") }
    let Ok(mut d) = serde_json::from_str::<Map<String, Value>>(def) else { return fail("DataError", "The tool cannot be read.") };
    let mut text = |k: &str| match d.remove(k) { Some(Value::String(t)) => Some(t), _ => None };
    let (name, title, description) = (text("name").unwrap_or_default(), text("title"), text("description").unwrap_or_default());
    if !good_name(&name) { return fail("InvalidStateError", "The name must have 1 to 128 ASCII letters, digits, '_', '-' or '.'.") }
    if description.is_empty() { return fail("InvalidStateError", "The description must not be empty.") }
    if f.tools.borrow().iter().any(|t| t.info.name == name) { return fail("InvalidStateError", "A tool with this name is already registered.") }
    let mut allowed = vec![];
    for o in exposed { match secure_origin(&o) { Some(o) => allowed.push(o), None => return fail("SecurityError", "exposedTo holds an address that is not a secure origin.") } }
    let mut count = 0; frames::walk(&f.root(), &mut |x| count += x.tools.borrow().len());
    if count >= MAX_TOOLS { return fail("QuotaExceededError", "The page has too many tools.") }
    let schema = |t: &str| if t.is_empty() { Ok(None) } else { serde_json::from_str::<Value>(t).map(Some) };
    let (Ok(input_schema), Ok(output_schema)) = (schema(input), schema(output)) else { return fail("DataError", "The schema cannot be read.") };
    let id = c.page.shared.next_id();
    let info = PageTool { id, name, title, description, input_schema, output_schema, annotations: d.remove("annotations").filter(Value::is_object), frame: f.tree.uid, origin: f.origin(), url: f.url.borrow().to_string() };
    c.page.emit(|| PageEvent::ToolsAdded { tools: vec![info.clone()] });
    let t = Tool { info, exposed: allowed }; changed(&c.page, f, std::slice::from_ref(&t)); f.tools.borrow_mut().push(t);
    Ok(id)
}
fn remove(c: &Cur, id: u64) {
    let t = { let mut l = c.frame.tools.borrow_mut(); let Some(i) = l.iter().position(|t| t.info.id == id) else { return }; l.remove(i) };
    changed(&c.page, &c.frame, std::slice::from_ref(&t)); c.page.emit(|| PageEvent::ToolsRemoved { tools: vec![t.info] });
}
fn list(c: &Cur, from: &[String]) -> String {
    let from: Vec<String> = from.iter().filter_map(|o| secure_origin(o)).collect(); let me = frames::origin_key(&c.frame); let mut l = vec![];
    frames::walk(&c.frame.root(), &mut |f| for t in f.tools.borrow().iter() {
        if frames::origin_key(f) == me || from.contains(&t.info.origin) && sees(&c.frame, f, t) { l.push(t.info.clone()) }
    });
    l.sort_by(|a, b| a.name.cmp(&b.name));
    serde_json::to_string(&l).unwrap_or_else(|_| "[]".into())
}
fn call(c: &Cur, id: u64, input: String) -> Result<u64, String> {
    let mut found = None;
    frames::walk(&c.frame.root(), &mut |f| if let Some(t) = f.tools.borrow().iter().find(|t| t.info.id == id && sees(&c.frame, f, t)) { found = Some((f.clone(), t.info.name.clone())) });
    let Some((f, name)) = found else { return Err("NotFoundError: The tool is not registered.".into()) };
    let call = open(&c.page, &f, id, name, input, From::Page(Rc::downgrade(&c.frame))).map_err(|e| format!("OperationError: {e}"))?;
    let (p, busy) = (c.page.clone(), c.frame.busy());
    tokio::task::spawn_local(async move { let _b = busy; tokio::task::yield_now().await; run(&p, call) });
    Ok(call)
}
fn done(c: &Cur, call: u64, error: Option<String>, text: String) {
    if !c.page.tools.open.borrow().iter().any(|x| x.id == call && x.frame.upgrade().is_some_and(|f| Rc::ptr_eq(&f, &c.frame))) { return }
    let bad = |m: String| ToolOutcome { status: ToolStatus::Error, output: None, error: Some(m), gone: false };
    let r = match error {
        Some(_) => bad(crate::api::cut_text(&text, 10_000)),
        None if text.len() > MAX_RESULT => bad("the result of the tool is larger than 16 MB".into()),
        None => match serde_json::from_str(&text) { Ok(v) => ToolOutcome { status: ToolStatus::Completed, output: Some(v), error: None, gone: false }, Err(e) => bad(format!("the result of the tool cannot be read: {e}")) },
    };
    finish(&c.page, call, r);
}

// ---------- calls ----------
fn open(p: &PageInner, f: &Rc<Frame>, tool: u64, name: String, input: String, from: From) -> anyhow::Result<u64> {
    if input.len() > MAX_INPUT { bail!("the arguments are larger than 16 MB") }
    let mut l = p.tools.open.borrow_mut(); if l.len() >= MAX_CALLS { bail!("too many calls of page tools are open") }
    let id = p.shared.next_id(); l.push(Call { id, tool, name, frame: Rc::downgrade(f), input, from, started: false }); Ok(id)
}
fn run(p: &Rc<PageInner>, id: u64) {
    let (f, tool, name, input) = { let mut l = p.tools.open.borrow_mut(); let Some(c) = l.iter_mut().find(|c| c.id == id && !c.started) else { return }; c.started = true; (c.frame.upgrade(), c.tool, c.name.clone(), std::mem::take(&mut c.input)) };
    let frame = f.as_ref().map_or(0, |f| f.tree.uid);
    p.emit(|| PageEvent::ToolInvoked { call: id, tool, name, frame, input: input.clone() });
    let r = f.ok_or_else(|| "the page went away".to_string()).and_then(|f| f.js(0, |s, h| { let a = [v8::Number::new(s, tool as f64).into(), v8::Number::new(s, id as f64).into(), ops::js_str(s, &input)]; crate::page::call_hook(s, h, "toolRun", &a, p).is_some() }).map_err(|e| e.to_string()));
    let fail = match r { Ok(true) => return, Ok(false) => "the tool was stopped".to_string(), Err(e) => e };
    finish(p, id, ToolOutcome { status: ToolStatus::Error, output: None, error: Some(fail), gone: false });
}
/// The caller does not wait any longer. False when the call is over already.
fn cancel(p: &Rc<PageInner>, id: u64) -> bool {
    let Some(f) = p.tools.open.borrow().iter().find(|c| c.id == id).map(|c| c.frame.clone()) else { return false };
    finish(p, id, ToolOutcome { status: ToolStatus::Canceled, output: None, error: Some("the call was canceled".into()), gone: false });
    if let Some(f) = f.upgrade() { tell(&f, "toolAbort", id, None) } true
}
fn finish(p: &Rc<PageInner>, id: u64, r: ToolOutcome) {
    let c = { let mut l = p.tools.open.borrow_mut(); let Some(i) = l.iter().position(|c| c.id == id) else { return }; l.remove(i) };
    p.emit(|| PageEvent::ToolResponded { call: id, outcome: r.clone() });
    match c.from {
        From::Client(tx) => { if let Some(tx) = tx { let _ = tx.send(r); } }
        From::Page(f) => if let Some(f) = f.upgrade().filter(|f| f.alive.get()) {
            // like in browsers, the caller does not learn what the tool threw
            let (error, text) = match (r.status, r.output) { (ToolStatus::Completed, v) => (None, v.unwrap_or_default().to_string()), (ToolStatus::Canceled, _) => (Some("AbortError"), "The tool went away.".to_string()), _ => (Some("OperationError"), "The tool failed.".to_string()) };
            tell(&f, "toolBack", id, Some((error, text)))
        }
    }
}
/// Calls a hook in a task of its own: another script may be running now.
fn tell(f: &Rc<Frame>, hook: &'static str, id: u64, more: Option<(Option<&'static str>, String)>) {
    let (f, busy) = (f.clone(), f.busy());
    tokio::task::spawn_local(async move { let _b = busy; f.hook(hook, |s| { let mut a = vec![v8::Number::new(s, id as f64).into()]; if let Some((e, t)) = &more { a.push(match e { Some(e) => ops::js_str(s, e), None => v8::null(s).into() }); a.push(ops::js_str(s, t)) } a }) });
}
/// Tell the frames that can see these tools; many changes at once make one event.
fn changed(p: &Rc<PageInner>, f: &Frame, l: &[Tool]) {
    if !p.tools.listening.get() || l.is_empty() { return }
    let first = p.tools.changed.borrow().is_empty(); let key = frames::origin_key(f);
    p.tools.changed.borrow_mut().extend(l.iter().map(|t| (key.clone(), t.exposed.clone()))); if !first { return }
    let p = p.clone();
    tokio::task::spawn_local(async move { tokio::task::yield_now().await; let l = p.tools.changed.take(); let mut to = vec![];
        frames::walk(&p.cur_frame(), &mut |f| { let (k, o) = (frames::origin_key(f), f.origin()); if l.iter().any(|(key, e)| *key == k || e.contains(&o)) { to.push(f.clone()) } });
        for f in to { f.hook("toolChange", |_| vec![]) } });
}
/// The frame ends: its tools go, and calls of them get an answer.
pub fn frame_gone(f: &Frame) {
    let l = f.tools.take(); let Some(p) = f.weak_page().upgrade() else { return };
    let calls: Vec<u64> = p.tools.open.borrow().iter().filter(|c| std::ptr::eq(c.frame.as_ptr(), f)).map(|c| c.id).collect();
    for id in calls { finish(&p, id, ToolOutcome { status: ToolStatus::Canceled, output: None, error: Some("the page went away before the tool gave a result".into()), gone: true }) }
    if l.is_empty() { return }
    if !p.closed.get() { changed(&p, f, &l) } p.emit(|| PageEvent::ToolsRemoved { tools: l.into_iter().map(|t| t.info).collect() });
}

// ---------- asked for by the client ----------
pub fn all(p: &Rc<PageInner>) -> Vec<PageTool> { let mut l = vec![]; frames::walk(&p.cur_frame(), &mut |f| l.extend(f.tools.borrow().iter().map(|t| t.info.clone()))); l }
/// By id, or by name: the main frame first, then the only frame that has it.
fn find(p: &Rc<PageInner>, id: Option<u64>, name: &str) -> anyhow::Result<PageTool> {
    let l: Vec<PageTool> = all(p).into_iter().filter(|t| id.map_or(t.name == name, |id| t.id == id)).collect();
    if l.len() > 1 && l[0].frame != 0 { bail!("{} frames of the page have a tool named {name}", l.len()) }
    l.into_iter().next().ok_or_else(|| match id { Some(i) => anyhow!("the page has no tool with id {i}"), None => anyhow!("the page has no tool named {:?}", crate::api::cut_text(name, 200)) })
}
fn prepare(p: &Rc<PageInner>, id: Option<u64>, name: &str, input: Value, tx: Option<oneshot::Sender<ToolOutcome>>) -> anyhow::Result<u64> {
    if !input.is_object() { bail!("the arguments of a page tool must be an object") }
    let t = find(p, id, name)?; let f = frames::by_uid(&p.cur_frame(), t.frame).ok_or_else(|| anyhow!("the frame of the tool is gone"))?;
    open(p, &f, t.id, t.name, input.to_string(), From::Client(tx))
}
impl crate::Page {
    /// Tools the page and its frames have registered (WebMCP), main frame first.
    pub async fn tools(&self) -> anyhow::Result<Vec<PageTool>> { self.run(|p| async move { Ok(all(&p)) }).await }
    /// Runs a tool of the page and waits for its result, and for the new page when the tool opens one. After `timeout` the tool is told to stop.
    pub async fn call_tool(&self, name: &str, input: Value, timeout: Duration) -> anyhow::Result<ToolOutcome> {
        let name = name.to_string();
        self.run(move |p| async move {
            let (tx, rx) = oneshot::channel(); let id = prepare(&p, None, &name, input, Some(tx))?; p.js_until.set(None); let before = p.nav.get(); run(&p, id);
            match tokio::time::timeout(timeout, rx).await {
                Ok(r) => {
                    let r = r.map_err(|_| anyhow!("page is closed"))?; tokio::task::yield_now().await;
                    if p.nav.get() != before && !p.closed.get() { let _ = p.wait_shown(WaitUntil::Settled, Duration::from_secs(30), None, crate::page::Shown::Look).await; }
                    Ok(r)
                }
                Err(_) => { cancel(&p, id); Err(anyhow!("the page tool {name} did not finish within {} ms", timeout.as_millis())) }
            }
        }).await
    }
    /// Checks a call and gives its number. `run_tool` starts it; the result comes as an event.
    pub async fn prepare_tool(&self, id: Option<u64>, name: &str, input: Value) -> anyhow::Result<u64> { let n = name.to_string(); self.run(move |p| async move { prepare(&p, id, &n, input, None) }).await }
    pub async fn run_tool(&self, call: u64) -> anyhow::Result<()> { self.run(move |p| async move { p.js_until.set(None); run(&p, call); Ok(()) }).await }
    /// False when the call is over or was never made.
    pub async fn cancel_tool(&self, call: u64) -> anyhow::Result<bool> { self.run(move |p| async move { Ok(cancel(&p, call)) }).await }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        for n in ["a", "get.user_1-x", &"n".repeat(128)] { assert!(good_name(n), "{n}") }
        for n in ["", "a b", "é", "a/b", "a\n", &"n".repeat(129)] { assert!(!good_name(n), "{n}") }
    }
    #[test]
    fn origins() {
        assert_eq!(secure_origin("https://a.com/x?y").as_deref(), Some("https://a.com"));
        assert_eq!(secure_origin("http://127.0.0.1:80/").as_deref(), Some("http://127.0.0.1"));
        for o in ["http://a.com", "http://localhost.a.com", "data:text/html,x", "a.com", "http://127.0.0.1.a.com", ""] { assert_eq!(secure_origin(o), None, "{o}") }
    }
}
