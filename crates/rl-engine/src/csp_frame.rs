//! What a frame does with its Content-Security-Policy (csp.rs): asks it before scripts, styles and requests, and tells the page
//! and the console what was refused. A frame without a policy returns at the first line of every function here.
use crate::{api::{MAIN_WORLD, PageEvent}, csp::{self, Csp, Hit, Trust, Use, stops}, frames, ops::{self, Cur}, page::{self, Frame, PageInner}};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{cell::{Cell, RefCell}, rc::Rc, sync::{Arc, Mutex}};
use rl_net::{Request, ResourceKind};
use url::Url;

#[derive(Default)]
pub struct State {
    policy: RefCell<Option<Arc<Csp>>>,
    /// The last child of the head that was looked at for a meta element, and the first node that was not looked at for handlers and files
    metas: Cell<NodeId>, nodes: Cell<usize>, done: RefCell<FxHashSet<NodeId>>,
    /// What the page has heard of already: element and attribute, or 0 and an address
    told: RefCell<FxHashSet<(NodeId, String)>>,
    /// Nonce and origin of scripts that were let in, for their imports and redirects, by address or `inline:<node>`
    trust: RefCell<FxHashMap<String, Trust>>,
    /// Turning text into code: 0 = the policy decides, 1 = once without a question, 2 = free while a client's own code runs
    free: Cell<u8>,
    /// Styles that count as empty, and the contents of templates, where nothing runs
    empty: RefCell<FxHashSet<NodeId>>, inert: RefCell<FxHashSet<NodeId>>,
    /// Reports on their way or sent
    sent: RefCell<FxHashSet<String>>,
    /// Address, line and column of the script that asks right now
    at: RefCell<Option<(String, usize, usize)>>,
}
impl State {
    pub fn get(&self) -> Option<Arc<Csp>> { self.policy.borrow().clone() }
    fn inert(&self, d: &Document, mut n: NodeId) -> bool { let l = self.inert.borrow(); if l.is_empty() { return false } while n != NIL { if l.contains(&n) { return true } n = d.node(n).parent } false }
    /// Nodes of a document that is not shown were made: nothing in it runs or loads.
    pub fn skip(&self, end: usize) { self.nodes.set(end) }
    /// Who asks? Our own scripts do not count.
    pub fn asked_by(&self, s: &mut v8::PinScope) {
        if !self.is_some() { return } let Some(t) = v8::StackTrace::current_stack_trace(s, 12) else { return };
        *self.at.borrow_mut() = (0..t.get_frame_count()).filter_map(|i| { let f = t.get_frame(s, i)?; let n = f.get_script_name(s)?.to_rust_string_lossy(s); (n.starts_with("http") || n.starts_with("data:") || n.starts_with("blob:")).then(|| (if n.starts_with("http") { n } else { n[..4].into() }, f.get_line_number(), f.get_column())) }).next();
    }
    pub fn answered(&self) { self.at.borrow_mut().take(); }
    pub fn is_some(&self) -> bool { self.policy.borrow().is_some() }
    pub fn trust(&self, key: &str) -> Trust { let t = self.trust.borrow().get(key).cloned(); t.or_else(|| Some(self.get()?.running())).unwrap_or_default() }
    /// Code of a client runs now. In Chrome it may use eval, whatever the page says, also inside of what it calls.
    pub fn open(&self, all: bool) -> Open<'_> { Open(self, self.free.replace(if all { 2 } else { 1 })) }
}
pub struct Open<'a>(&'a State, u8);
impl Drop for Open<'_> { fn drop(&mut self) { self.0.free.set(self.1) } }

/// Reports of one document at most: a page can break its own policy without an end.
const REPORTS: usize = 100;

/// Asks the policy again at every redirect, which only the network code sees.
#[derive(Debug)]
pub struct Hops { csp: Arc<Csp>, kind: Use, trust: Trust, refused: Mutex<Option<Url>> }
impl rl_net::Hops for Hops { fn allows(&self, u: &Url) -> bool { let ok = !stops(&self.csp.url(self.kind, u, &self.trust, true)); if !ok { *self.refused.lock().unwrap() = Some(u.clone()) } ok } }

const HANDLERS: &str = " abort auxclick beforeinput blur cancel canplay change click close contextmenu copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop ended error focus focusin focusout input invalid keydown keypress keyup load loadeddata loadedmetadata mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup mousewheel paste pause play playing pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress reset resize scroll select submit timeupdate toggle touchcancel touchend touchmove touchstart transitionend animationend unload beforeunload hashchange message pagehide pageshow popstate storage wheel ";
fn is_handler(k: &str) -> bool { k.strip_prefix("on").is_some_and(|n| !n.is_empty() && !n.contains(' ') && HANDLERS.contains(&format!(" {n} "))) }
fn head(d: &Document) -> NodeId { d.children(DOC).find(|n| d.tag(*n) == "html").and_then(|h| d.children(h).find(|n| d.tag(*n) == "head")).unwrap_or(NIL) }
fn is_policy(d: &Document, n: NodeId) -> bool { d.tag(n) == "meta" && d.attr(n, "http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy")) }
/// How a violation names an address: other schemes by their name alone.
fn blocked(u: &Url) -> String { if matches!(u.scheme(), "http" | "https" | "ws" | "wss") { let mut u = u.clone(); u.set_fragment(None); let _ = u.set_username(""); let _ = u.set_password(None); u.to_string() } else { u.scheme().into() } }

/// The policies of an answer, unless a client switched them off.
pub fn of(page: &PageInner, h: &[(String, String)], url: &Url) -> Option<Arc<Csp>> { if page.bypass_csp.get() { None } else { Csp::from_headers(h, url).map(Arc::new) } }

impl Frame {
    /// Another policy counts from now on. An existing script world hears of it through `csp_world`.
    pub fn set_csp(&self, c: Option<Arc<Csp>>) { *self.csp.policy.borrow_mut() = c }
    /// Text becomes code only after a question to `code_from_text`, when a policy says something about it.
    pub fn csp_world(&self, ctx: v8::Local<v8::Context>) { if self.csp.get().is_some_and(|c| !c.eval().is_empty()) { ctx.set_allow_generation_from_strings(false) } }
    /// Is an address allowed? Tells the page when not. `node` is the element the event goes to.
    pub fn csp_url(self: &Rc<Self>, k: Use, u: &Url, t: &Trust, node: Option<NodeId>) -> bool {
        let Some(c) = self.csp.get() else { return true }; let l = c.url(k, u, t, false); if l.is_empty() { return true }
        if k == Use::Img && !self.csp.told.borrow_mut().insert((0, u.to_string())) { return !stops(&l) }
        self.csp_refused(k, &l, u, node); !stops(&l)
    }
    fn csp_refused(self: &Rc<Self>, k: Use, l: &[Hit], u: &Url, node: Option<NodeId>) {
        let to = blocked(u); let what = match k { Use::ScriptElem => format!("Loading the script '{to}'"), Use::StyleElem => format!("Loading the stylesheet '{to}'"), Use::Img => format!("Loading the image '{to}'"), Use::Media => format!("Loading media from '{to}'"), Use::Connect => format!("Connecting to '{to}'"),
            Use::Worker => format!("Creating a worker from '{to}'"), Use::Frame => format!("Framing '{to}'"), Use::Object => format!("Loading plugin data from '{to}'"), Use::FormAction => format!("Sending form data to '{to}'"), Use::BaseUri => format!("Setting the document's base URI to '{to}'"), _ => format!("Loading '{to}'") };
        // where a frame went is a secret of its site
        let to = if k == Use::Frame && u.has_host() && u.origin().ascii_serialization() != self.origin() { u.origin().ascii_serialization() } else { to };
        self.csp_tell(k, l, &to, node, "", |h| csp::said(k, &what, h));
    }
    fn csp_tell(self: &Rc<Self>, k: Use, l: &[Hit], blocked: &str, node: Option<NodeId>, sample: &str, text: impl Fn(&Hit) -> String) {
        let page = self.page(); let (file, line, column) = self.csp.at.take().unwrap_or_default(); let url = { let mut u = self.url.borrow().clone(); u.set_fragment(None); u.to_string() }; let worker = page.worker.get().is_some();
        for h in l {
            if !worker { page.emit(|| PageEvent::Console { level: if h.report { "info" } else { "error" }.into(), text: text(h), args: vec![], world: MAIN_WORLD }) }
            let v = serde_json::json!({ "documentURI": url, "blockedURI": blocked, "violatedDirective": k.name(), "effectiveDirective": k.name(), "originalPolicy": h.policy, "disposition": if h.report { "report" } else { "enforce" }, "sourceFile": if file.is_empty() { &url } else { &file }, "lineNumber": line, "columnNumber": column,
                "statusCode": if page.worker.get().is_none() && self.tree.is_root() { page.last.borrow().status } else { 200 }, "sample": if h.sample { sample.chars().take(40).collect::<String>() } else { String::new() } });
            if !h.to.is_empty() { self.csp_report(h, &v, !file.is_empty()) } let v = v.to_string();
            let (f, b) = (self.clone(), self.busy()); let n = node.map_or(-1, |n| n as i32);
            // like in browsers the page hears of it later, not in the middle of its script
            tokio::task::spawn_local(async move { let _b = b; tokio::task::yield_now().await; f.hook("violation", |s| vec![v8::Integer::new(s, n).into(), ops::js_str(s, &v)]) });
        }
    }
    /// Sends a violation to the addresses in `report-uri`, each only once. The page does not wait for it.
    fn csp_report(self: &Rc<Self>, h: &Hit, v: &serde_json::Value, known: bool) {
        let mut r = serde_json::json!({ "document-uri": v["documentURI"], "referrer": *self.referrer.borrow(), "violated-directive": v["violatedDirective"], "effective-directive": v["effectiveDirective"], "original-policy": h.policy, "disposition": v["disposition"], "blocked-uri": v["blockedURI"], "status-code": v["statusCode"], "script-sample": v["sample"] });
        if known { r["source-file"] = v["sourceFile"].clone(); r["line-number"] = v["lineNumber"].clone(); r["column-number"] = v["columnNumber"].clone(); }
        let body = serde_json::json!({ "csp-report": r }).to_string(); let own = self.owner_url();
        for to in &h.to {
            let Ok(u) = own.join(to) else { continue }; if !matches!(u.scheme(), "http" | "https") { continue }
            let mut sent = self.csp.sent.borrow_mut(); if sent.len() >= REPORTS || !sent.insert(format!("{u} {body}")) { continue } drop(sent);
            let mut q = Request::get(u); q.method = "POST".into(); q.kind = ResourceKind::Ping; q.body = Some(body.clone().into()); q.headers = vec![("content-type".into(), "application/csp-report".into()), ("origin".into(), self.origin())];
            let page = self.page(); if q.url.origin() == own.origin() { q.jar = Some(page.ctx.jar.clone()) } q.page_url = Some(own.clone()); q.referrer = Some(own.to_string());
            let loader = self.loader; tokio::task::spawn_local(async move { let _ = page.request(None, q, "CSPViolationReport", loader).await; });
        }
    }
    /// The question that goes along with a request, for its redirects.
    pub fn csp_hops(&self, k: Use, t: &Trust) -> Option<Arc<Hops>> { let c = self.csp.get()?; if !c.rules(k) { return None } Some(Arc::new(Hops { csp: c, kind: k, trust: t.clone(), refused: Mutex::default() })) }
    /// A request failed: was it a redirect that the policy forbids? `u` is where the request went first.
    pub fn csp_hop_failed(self: &Rc<Self>, h: Option<Arc<Hops>>, u: &Url) { let Some(h) = h else { return }; let to = h.refused.lock().unwrap().take(); if let Some(to) = to { let l = h.csp.url(h.kind, &to, &h.trust, true); self.csp_refused(h.kind, &l, if h.kind == Use::Frame { &to } else { u }, None) } }
    fn trust_of(&self, n: NodeId, parser: bool) -> Trust { let d = self.dom.borrow(); let a = |k| d.attr(n, k).unwrap_or("").to_string(); 
        // an attribute with a tag in it: text of others was put in front of this element, and its nonce would make that a script
        let torn = parser && d.attrs(n).iter().any(|x| [&*x.name.local, &*x.value].iter().any(|t| page::find(t.as_bytes(), b"<script").is_some() || page::find(t.as_bytes(), b"<style").is_some()));
        Trust { nonce: if torn { String::new() } else { a("nonce") }, integrity: a("integrity"), parser } }
    /// May this script element run? `src`: its address, None for a script in the page. A file that may not is an `error` for its element.
    pub fn csp_script(self: &Rc<Self>, n: NodeId, src: Option<&str>, parser: bool) -> bool {
        let Some(c) = self.csp.get() else { return true }; let t = self.trust_of(n, parser);
        let (ok, key) = match src {
            Some(s) => { let Ok(u) = Url::parse(s) else { return true }; let ok = self.csp_url(Use::ScriptElem, &u, &t, Some(n)); if !ok { self.csp_error(n) } (ok, s.to_string()) }
            None => {
                let text = self.dom.borrow().text_content(n); let l = c.inline(Use::ScriptElem, &text, &t, false);
                if !l.is_empty() { self.csp_tell(Use::ScriptElem, &l, "inline", Some(n), &text, |h| csp::said_inline(Use::ScriptElem, "Executing inline script", Some(&text), h)) } (!stops(&l), format!("inline:{n}"))
            }
        };
        self.csp.answered(); if ok { self.csp.trust.borrow_mut().insert(key, t); } ok
    }
    /// The element hears that its file is not used.
    pub fn csp_error(self: &Rc<Self>, n: NodeId) { if !self.has_js() { return } let (f, b) = (self.clone(), self.busy()); tokio::task::spawn_local(async move { let _b = b; tokio::task::yield_now().await; f.hook("fire", |s| vec![v8::Integer::new(s, n as i32).into(), ops::js_str(s, "error"), v8::Object::new(s).into()]) }); }
    /// The same for a script that is only fetched in advance: no word about it, the parser will ask again.
    pub fn csp_preload(&self, u: &Url, nonce: &str, integrity: &str) -> bool {
        let Some(c) = self.csp.get() else { return true }; let t = Trust { nonce: nonce.into(), integrity: integrity.into(), parser: true };
        let ok = !stops(&c.url(Use::ScriptElem, u, &t, false)); if ok { self.csp.trust.borrow_mut().entry(u.to_string()).or_insert(t); } ok
    }
    /// A chunk of the page holds a policy that the parser has not reached yet, so nothing may be fetched in advance.
    pub fn csp_ahead(&self, chunk: &str) -> bool { let d = self.dom.borrow(); if d.children(DOC).any(|h| d.children(h).any(|b| d.tag(b) == "body")) { return false } drop(d); page::find(chunk.as_bytes(), b"-security-policy").is_some() }
    /// Do other origins or files follow when this script imports something?
    pub fn csp_import(self: &Rc<Self>, world: u32, key: &str, u: &str) -> bool { if world != MAIN_WORLD || !self.csp.is_some() { return true } let Ok(x) = Url::parse(u) else { return true }; let t = self.csp.trust(key);
        // data and styles have directives of their own; the kind is told by the name, because V8 hands it over only for some imports
        let kind = match x.path().rsplit_once('.').map(|p| p.1) { Some("json" | "txt") => Use::Connect, Some("css") => Use::StyleElem, _ => Use::ScriptElem }; let ok = self.csp_url(kind, &x, &t, None); if ok { self.csp.trust.borrow_mut().entry(u.into()).or_insert(t); } ok }

    /// Looks at what the parser or a script added: policies in meta elements first, then handlers and files that the policy forbids.
    /// `s` is given when a script runs right now.
    pub fn csp_look(self: &Rc<Self>, s: Option<&mut v8::PinScope>) {
        let mut new = vec![];
        { let d = self.dom.borrow(); let h = head(&d); if h != NIL {
            let last = self.csp.metas.get(); let mut n = if last != DOC && d.node(last).parent == h { d.node(last).next } else { d.node(h).first };
            while n != NIL { self.csp.metas.set(n); if is_policy(&d, n) { new.push(n) } n = d.node(n).next }
        } }
        if !new.is_empty() && !self.page().bypass_csp.get() {
            let mut more = false;
            for n in new { if !self.csp.done.borrow_mut().insert(n) { continue }
                let text = self.dom.borrow().attr(n, "content").unwrap_or("").to_string(); let url = self.owner_url();
                if let Some(c) = Csp::with_meta(self.csp.get().as_deref(), &text, &url) { self.set_csp(Some(Arc::new(c))); more = true } }
            if more && self.has_js() { match s {
                Some(s) => for (w, c) in self.contexts() { if w == MAIN_WORLD { let c = v8::Local::new(s, &c); self.csp_world(c) } },
                None => { let _ = self.js(MAIN_WORLD, |s, _| self.csp_world(s.get_current_context())); }
            } }
        }
        self.csp_scan();
    }
    /// The parts that need no meta: called after every script on a page with a policy.
    pub fn csp_scan(self: &Rc<Self>) {
        let Some(c) = self.csp.get() else { return };
        let (attr, img, obj, base, style) = (c.about(Use::ScriptAttr), c.about(Use::Img), c.about(Use::Object), c.about(Use::BaseUri), c.about(Use::StyleElem)); if !(attr || img || obj || base || style) { return }
        let mut l = vec![];
        { let Ok(d) = self.dom.try_borrow() else { return }; let all = d.nodes.len(); let mut end = all;
            for i in self.csp.nodes.get()..all {
                let n = i as NodeId; let NodeData::Element { attrs, template, .. } = &d.node(n).data else { continue }; if *template != NIL { self.csp.inert.borrow_mut().insert(*template); }
                if attr { for a in attrs { if is_handler(&a.name.local) && !self.csp.inert(&d, n) { l.push((Use::ScriptAttr, n, a.name.local.to_string(), a.value.to_string())) } } }
                match d.tag(n) {
                    // one that the parser has not closed yet waits for the next look
                    "style" if style && d.connected(n) => { let k = d.node(n).last; if self.is_parsing() && (k == NIL || k as usize + 1 == all) { end = i; break } l.push((Use::StyleElem, n, String::new(), String::new())) }
                    "link" if style && d.connected(n) && page::is_sheet_link(&d, n) => if let Some(h) = d.attr(n, "href") { l.push((Use::StyleElem, n, String::new(), h.into())) },
                    "img" if img => if let Some(h) = d.attr(n, "src") { l.push((Use::Img, n, String::new(), h.into())) },
                    "object" if obj && d.connected(n) => if let Some(h) = d.attr(n, "data") { l.push((Use::Object, n, String::new(), h.into())) },
                    "embed" if obj && d.connected(n) => if let Some(h) = d.attr(n, "src") { l.push((Use::Object, n, String::new(), h.into())) },
                    "base" if base && d.connected(n) => if let Some(h) = d.attr(n, "href") { l.push((Use::BaseUri, n, String::new(), h.into())) },
                    _ => {}
                }
            }
            self.csp.nodes.set(end);
        }
        self.csp_found(l)
    }
    fn csp_found(self: &Rc<Self>, l: Vec<(Use, NodeId, String, String)>) {
        for (k, n, name, text) in l { match k {
            Use::ScriptAttr => { self.csp_handler(n, &name, &text, false); }
            Use::StyleElem => if !self.sheets.borrow().contains_key(&n) { self.csp_style(n); },
            _ => { let base = if k == Use::BaseUri { self.owner_url() } else { self.base_url() }; if let Ok(u) = base.join(text.trim()) { let node = if k == Use::Img { None } else { Some(n) }; self.csp_url(k, &u, &Trust::default(), node); } }
        } }
    }
    /// May the handler in attribute `name` be compiled? `again`: the attribute was set just now, so it is a new violation.
    fn csp_handler(self: &Rc<Self>, n: NodeId, name: &str, text: &str, again: bool) -> bool {
        let Some(c) = self.csp.get() else { return true }; let l = c.inline(Use::ScriptAttr, text, &Trust::default(), false); if l.is_empty() { return true }
        if self.csp.told.borrow_mut().insert((n, name.into())) || again { self.csp_tell(Use::ScriptAttr, &l, "inline", Some(n), text, |h| csp::said_inline(Use::ScriptAttr, "Executing inline event handler", None, h)) }
        !stops(&l)
    }
    /// A style or style sheet link that the policy forbids counts as an empty sheet. False when it is one.
    pub fn csp_style(self: &Rc<Self>, n: NodeId) -> bool {
        let Some(c) = self.csp.get().filter(|c| c.about(Use::StyleElem)) else { return true }; let t = self.trust_of(n, false);
        let (link, href, text) = { let d = self.dom.borrow(); if !d.connected(n) { return true } let link = d.tag(n) == "link"; if link && !page::is_sheet_link(&d, n) { return true } (link, d.attr(n, "href").unwrap_or("").to_string(), if link { String::new() } else { d.text_content(n) }) };
        let ok = if link { let Ok(u) = self.base_url().join(&href) else { return true }; self.csp_url(Use::StyleElem, &u, &t, Some(n)) }
            else if text.is_empty() { return true } else { let l = c.inline(Use::StyleElem, &text, &t, false); if !l.is_empty() { self.csp_tell(Use::StyleElem, &l, "inline", Some(n), &text, |h| csp::said_inline(Use::StyleElem, "Applying inline style", Some(&text), h)) } !stops(&l) };
        if ok { self.csp.empty.borrow_mut().remove(&n); } else { self.csp.empty.borrow_mut().insert(n); self.set_sheet(n, String::new()); self.csp_error(n) } ok
    }
    /// The question of a script that wants to turn text into code. `like` = what kind, for the message.
    fn csp_eval(self: &Rc<Self>, k: Use, text: &str) -> bool {
        match self.csp.free.get() { 2 => return true, 1 if k == Use::Eval => { self.csp.free.set(0); return true } _ => {} }
        let Some(c) = self.csp.get() else { return true }; let l = if k == Use::Wasm { c.wasm() } else { c.eval() }; if l.is_empty() { return true }
        let what = if k == Use::Wasm { "Compiling or instantiating WebAssembly module" } else { "Evaluating a string as JavaScript" }; self.csp_tell(k, &l, if k == Use::Wasm { "wasm-eval" } else { "eval" }, None, text, |h| csp::said(k, what, h)); !stops(&l)
    }
    /// Is this address of a base element without effect?
    pub fn csp_no_base(&self, u: &Url) -> bool { self.csp.get().is_some_and(|c| stops(&c.url(Use::BaseUri, u, &Trust::default(), false))) }
    /// The answer of `child`, whose address is `u`, names the pages that may show it. False when this page is not one of them.
    pub fn csp_framed(self: &Rc<Self>, c: Option<&Csp>, u: &Url) -> bool {
        let Some(c) = c.filter(|c| c.about(Use::FrameAncestors)) else { return true };
        let mut around = vec![]; let mut f = Some(self.clone()); while let Some(x) = f { around.push(Url::parse(&x.origin()).ok()); f = x.holder().map(|h| h.0) }
        let l = c.framed(&around); let to = format!("{}/", u.origin().ascii_serialization());
        for h in &l { self.page().emit(|| PageEvent::Console { level: if h.report { "info" } else { "error" }.into(), text: csp::said(Use::FrameAncestors, &format!("Framing '{to}'"), h), args: vec![], world: MAIN_WORLD }) } !stops(&l)
    }
}
/// May this javascript: address run?
pub fn jump(f: &Rc<Frame>, text: &str) -> bool {
    let Some(p) = f.csp.get() else { return true }; let l = p.inline(Use::ScriptElem, &format!("javascript:{text}"), &Trust::default(), true);
    if !l.is_empty() { f.csp_tell(Use::ScriptElem, &l, "inline", None, text, |h| csp::said_inline(Use::ScriptElem, "Running the JavaScript URL", None, h)) } !stops(&l)
}
/// `op.cspAllows(kind, node, text)`: 0 a handler is about to be compiled, `text` = `name body`; 1 a javascript: address is about to
/// run; 2 a timer got text; 3 a form goes to `text`; 4 attribute `text` with a handler was set; 5 does this base element count? 6 an image,
/// 7 a film or sound, 8 another request, all for addresses that need no network; 9 does this style count?
/// After a yes to 0 and 1 the next text becomes code without a question.
pub fn allows(c: &Cur, kind: i32, n: i32, text: &str) -> bool {
    let f = &c.frame; if c.world != MAIN_WORLD || !f.csp.is_some() { return true } let node = (n >= 0).then_some(n as NodeId); let once = |ok: bool| { if ok && f.csp.free.get() == 0 && f.csp.get().is_some_and(|c| !c.eval().is_empty()) { f.csp.free.set(1) } ok };
    match kind {
        0 => { let (name, body) = text.split_once(' ').unwrap_or((text, "")); once(f.csp_handler(node.unwrap_or(0), name, body, false)) }
        1 => once(jump(f, text)),
        2 => f.csp_eval(Use::Eval, text),
        3 => f.base_url().join(text).map_or(true, |u| f.csp_url(Use::FormAction, &u, &Trust::default(), None)),
        4 => { let Some(n) = node else { return true }; let body = f.dom.borrow().attr(n, text).map(String::from); body.is_none_or(|b| f.csp_handler(n, text, &b, true)) }
        9 => node.is_none_or(|n| !f.csp.empty.borrow().contains(&n)),
        6..=8 => Url::parse(text).map_or(true, |u| f.csp_url(match kind { 6 => Use::Img, 7 => Use::Media, _ => Use::Connect }, &u, &Trust::default(), None)),
        _ => { let Some(h) = node.and_then(|n| f.dom.borrow().attr(n, "href").map(String::from)) else { return true }; f.owner_url().join(&h).map_or(true, |u| !f.csp_no_base(&u)) }
    }
}
/// V8 asks this before eval and `new Function`, only in script worlds where `csp_world` said so.
pub fn code_from_text<'s>(s: &mut v8::PinScope<'s, '_>, source: v8::Local<'s, v8::Value>, _like: bool) -> v8::ModifyCodeGenerationFromStringsResult<'s> {
    let ok = !source.is_string() || ops::cur().is_none_or(|c| { let own = frames::own(s, c); let c = own.as_ref().unwrap_or(c); c.frame.csp.asked_by(s); let ok = c.world != MAIN_WORLD || c.frame.csp_eval(Use::Eval, &source.to_rust_string_lossy(s)); c.frame.csp.answered(); ok });
    v8::ModifyCodeGenerationFromStringsResult { codegen_allowed: ok, modified_source: None }
}
/// The same before WebAssembly is compiled.
pub unsafe extern "C" fn wasm(ctx: v8::Local<v8::Context>, _source: v8::Local<v8::String>) -> bool {
    v8::callback_scope!(unsafe scope, ctx);
    ops::cur().is_none_or(|c| { let own = frames::own(scope, c); let c = own.as_ref().unwrap_or(c); c.world != MAIN_WORLD || c.frame.csp_eval(Use::Wasm, "") })
}
