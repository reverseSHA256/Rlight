//! One page on its worker thread: navigation, parsing with scripts, timers, fetches, waiting.
use crate::{csp::{Trust, Use}, csp_frame, api::*, browser::{CtxInner, Shared}, dialogs::Dialogs, css_imports, integrity, modules::{self, ImportMap}, frames, ops::{self, Cur}, runtime::{self, Rt}, js_text, worker, timezone::{Place, Zone}};
use anyhow::{Result, anyhow, bail};
use bytes::Bytes;
use html5ever::{Attribute, LocalName, Namespace, Prefix, QualName};
use rl_dom::{DOC, DocRef, Document, NIL, NodeData, NodeId, Step, StreamParser};
use rl_net::{RedirectMode, Request, ResourceKind};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{cell::{Cell, RefCell}, collections::VecDeque, rc::{Rc, Weak}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::sync::{Notify, mpsc, oneshot};
use url::Url;

// ---------- small DOM helpers used by ops ----------
pub fn connected(d: &Document, n: NodeId) -> bool { d.connected(n) }
/// Is `k` the node `p` or around it, also through shadow roots and template contents? Such an insert would make a loop.
pub fn holds(d: &Document, k: NodeId, mut p: NodeId) -> bool { if d.is_bare(k) { return p == k } loop {
    if p == k { return true } let n = d.node(p); if n.parent != NIL { p = n.parent; continue }
    match n.data { NodeData::ShadowRoot { host, .. } => p = host, NodeData::Fragment => match d.nodes.get(p as usize + 1).map(|n| &n.data) { Some(NodeData::Element { template, .. }) if *template == p => p += 1, _ => return false }, _ => return false }
} }
pub fn qname(n: &QualName) -> String { match &n.prefix { Some(p) if !p.is_empty() => format!("{}:{}", p, n.local), _ => n.local.to_string() } }
pub fn qname_is(n: &QualName, s: &str) -> bool { match &n.prefix { Some(p) if !p.is_empty() => s.split_once(':').is_some_and(|(a, b)| a == &**p && b == &*n.local), _ => &*n.local == s } }
pub fn attr_q<'a>(d: &'a Document, n: NodeId, k: &str) -> Option<&'a str> { d.attrs(n).iter().find(|a| qname_is(&a.name, k)).map(|a| &*a.value) }
fn qual(ns: &str, q: &str) -> QualName { let (p, l) = match q.split_once(':') { Some((p, l)) if !ns.is_empty() => (Some(Prefix::from(p)), l), _ => (None, q) }; QualName::new(p, Namespace::from(ns), LocalName::from(l)) }
pub fn set_attr_ns(d: &mut Document, n: NodeId, ns: &str, q: &str, v: &str) {
    d.version += 1; let name = qual(ns, q);
    if let NodeData::Element { attrs, .. } = &mut d.node_mut(n).data { match attrs.iter_mut().find(|a| a.name.ns == name.ns && a.name.local == name.local) { Some(a) => a.value = v.into(), None => attrs.push(Attribute { name, value: v.into() }) } }
}
pub fn create_ns(d: &mut Document, ns: &str, q: &str) -> NodeId { d.create_element_ns(qual(ns, q), vec![]) }
/// Copy a whole other document into this arena, below a new fragment node.
pub fn adopt(d: &mut Document, src: &Document) -> NodeId {
    let f = d.create(NodeData::Fragment);
    // a list instead of recursion: pages choose the depth. A template's content sits right before its element, see `holds`.
    let mut todo = vec![(DOC, f)];
    while let Some((from, to)) = todo.pop() { for c in src.children(from) {
        let mut data = src.node(c).data.clone();
        if let NodeData::Element { template, shadow, .. } = &mut data { *shadow = NIL; if *template != NIL { let t = d.create(NodeData::Fragment); todo.push((*template, t)); *template = t } }
        let n = d.create(data); d.append(to, n); if src.node(c).first != NIL { todo.push((c, n)) } } }
    f
}
/// Copy a node into another document, with the live state of its elements; shadow trees only for a move. Gives (old id, new id), the node itself first.
pub fn graft(d: &mut Document, src: &Document, root: NodeId, deep: bool, shadows: bool) -> Vec<(NodeId, NodeId)> {
    let mut l = vec![]; let mut todo = vec![(root, NIL)]; let mut top = 0;
    while let Some((n, to)) = todo.pop() {
        let mut data = src.node(n).data.clone(); let mut root_of = NIL;
        // the copy of a template's content sits right before its element, see `holds`
        if let NodeData::Element { template, shadow, .. } = &mut data {
            if shadows { root_of = *shadow } *shadow = NIL;
            if *template != NIL { let t = d.create(NodeData::Fragment); l.push((*template, t)); if deep { let i = todo.len(); todo.extend(src.children(*template).map(|k| (k, t))); todo[i..].reverse() } *template = t }
        }
        let c = d.create(data); if n == root { top = l.len() } l.push((n, c)); if let Some(&b) = src.states.get(&n) { d.states.insert(c, b); }
        if to != NIL { d.append(to, c) }
        if root_of != NIL {
            let open = matches!(src.node(root_of).data, NodeData::ShadowRoot { open: true, .. }); let r = d.create(NodeData::ShadowRoot { host: c, open }); l.push((root_of, r));
            if let NodeData::Element { shadow, .. } = &mut d.node_mut(c).data { *shadow = r } let i = todo.len(); todo.extend(src.children(root_of).map(|k| (k, r))); todo[i..].reverse();
        }
        if deep { let i = todo.len(); todo.extend(src.children(n).map(|k| (k, c))); todo[i..].reverse() }
    }
    l.swap(0, top); d.version += 1; l
}
pub fn parse_url(h: &str, base: Option<&str>) -> Option<Url> { match base { Some(b) => Url::parse(b).ok()?.join(h).ok(), None => Url::parse(h).ok() } }
pub fn url_parts(u: &Url) -> Vec<String> {
    let port = u.port().map(|p| p.to_string()).unwrap_or_default(); let hn = u.host_str().unwrap_or("").to_string();
    vec![u.to_string(), format!("{}:", u.scheme()), u.username().into(), u.password().unwrap_or("").into(), if port.is_empty() { hn.clone() } else { format!("{hn}:{port}") }, hn, port, u.path().into(),
        u.query().filter(|q| !q.is_empty()).map(|q| format!("?{q}")).unwrap_or_default(), u.fragment().filter(|q| !q.is_empty()).map(|q| format!("#{q}")).unwrap_or_default(), u.origin().ascii_serialization()]
}
pub fn url_set(h: &str, part: &str, v: &str) -> Option<Url> {
    let mut u = Url::parse(h).ok()?; use url::quirks as q;
    let _ = match part { "href" => return Url::parse(v).ok(), "protocol" => q::set_protocol(&mut u, v), "username" => q::set_username(&mut u, v), "password" => q::set_password(&mut u, v), "host" => q::set_host(&mut u, v), "hostname" => q::set_hostname(&mut u, v),
        "port" => q::set_port(&mut u, v), "pathname" => { q::set_pathname(&mut u, v); Ok(()) } "search" => { q::set_search(&mut u, v); Ok(()) } "hash" => { q::set_hash(&mut u, v); Ok(()) } _ => Ok(()) };
    Some(u)
}
pub fn digest(n: &str, b: &[u8]) -> Option<Vec<u8>> { use sha2::Digest; Some(match n.to_ascii_uppercase().as_str() { "SHA-1" => sha1::Sha1::digest(b).to_vec(), "SHA-256" => sha2::Sha256::digest(b).to_vec(), "SHA-384" => sha2::Sha384::digest(b).to_vec(), "SHA-512" => sha2::Sha512::digest(b).to_vec(), _ => return None }) }
pub fn hmac(n: &str, k: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    let block = match n.to_ascii_uppercase().as_str() { "SHA-1" | "SHA-256" => 64, "SHA-384" | "SHA-512" => 128, _ => return None };
    let mut key = if k.len() > block { digest(n, k)? } else { k.to_vec() }; key.resize(block, 0);
    let mut i: Vec<u8> = key.iter().map(|x| x ^ 0x36).collect(); i.extend_from_slice(b); let inner = digest(n, &i)?;
    let mut o: Vec<u8> = key.iter().map(|x| x ^ 0x5c).collect(); o.extend(inner); digest(n, &o)
}
pub fn wall_ms() -> f64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_micros() as f64 / 1000.0).unwrap_or(0.0) }

// ---------- types ----------
/// The script could not run at all (page gone, engine busy).
#[derive(Debug)] pub struct JsErr(String);
impl std::fmt::Display for JsErr { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for JsErr {}
impl From<String> for JsErr { fn from(s: String) -> Self { JsErr(s) } }
impl From<&str> for JsErr { fn from(s: &str) -> Self { JsErr(s.into()) } }
impl From<JsErr> for String { fn from(e: JsErr) -> Self { e.0 } }

pub enum WsOut { Text(String), Binary(Vec<u8>), Close(u16, String) }
pub struct FetchArgs { pub req: i32, pub url: String, pub method: String, pub headers: Vec<(String, String)>, pub body: Option<Vec<u8>>, pub kind: String, pub credentials: String, pub redirect: String, pub mode: String }
struct World { ctx: v8::Global<v8::Context>, hooks: v8::Global<v8::Object>, timer: Option<v8::Global<v8::Function>> }
/// `own` = started by our page script for its own use (animation frames, queued tasks), not by the page's setTimeout.
/// `idle` = never waited for, whatever started it.
pub struct Timer { due: Instant, repeat: bool, depth: u32, own: bool, idle: bool, /// the action that started it, see action_proof.rs
    act: u32 }
impl Timer {
    /// Worth waiting for. A one-shot timer started by a timer started by a timer ... is a loop, like setInterval.
    fn counts(&self) -> bool { !self.repeat && !self.idle && self.depth < 6 }
}
/// What keeps a page from being settled.
#[derive(Default)]
pub struct Left { /** why the document of the page is not whole */ broken: Option<String>, /** a script did not run to its end */ stopped: bool, loading: bool, busy: bool, requests: u32, timer: Option<Instant>, /** a frame of an animation, a queued task or a look at what is in view */ own: Option<Instant>, looping: Option<Instant>, /** the page's own timers: when, and whether they come again */ timers: Vec<(Instant, bool)> }
impl Left {
    pub fn add(&mut self, f: &Frame) {
        if f.tree.is_root() { self.broken = f.broken.borrow().clone() }
        self.stopped |= f.stopped.get(); self.loading |= f.state.get() != State::Loaded; self.busy |= f.busy.get() > 0; self.requests += f.inflight.get();
        for t in f.timers.borrow().values() {
            if !t.own { self.timers.push((t.due, !t.counts())) }
            let slot = if t.counts() { if t.own { &mut self.own } else { &mut self.timer } } else if !t.repeat && !t.own { &mut self.looping } else { continue };
            *slot = Some(slot.map_or(t.due, |d| d.min(t.due)));
        }
    }
    /// The next few of the page's timers.
    fn pending(&mut self, now: Instant) -> Option<PendingTimers> {
        if self.timers.is_empty() { return None } self.timers.sort_unstable();
        Some(PendingTimers { count: self.timers.len(), next: self.timers.iter().take(5).map(|t| PendingTimer { in_ms: t.0.saturating_duration_since(now).as_millis() as u64, repeats: t.1 }).collect() })
    }
    pub fn reason(&self) -> Option<String> {
        Some(if let Some(b) = &self.broken { b.clone() } else if self.stopped { "a script of the page was stopped before its end".into() } else if self.loading { "the page is still loading".into() } else if self.requests > 0 { format!("{} request{} still open", self.requests, if self.requests == 1 { " is" } else { "s are" }) }
            else if self.busy { "a script or worker is still busy".into() } else if self.timer.is_some() { "a one-shot timer is pending".into() } else if self.own.is_some() { "an animation frame or a look at what is in view is pending".into() }
            else if self.looping.is_some() { "a setTimeout that starts itself again is pending".into() } else { return None })
    }
}
/// What says that a page shows its content, so that its timers are not waited for.
#[derive(Clone, Copy)]
pub enum Shown<'a> { /** nothing: every timer counts */ Never, /** what is on the page, see `Look` */ Look, /** an element that matches */ Match(&'a str) }
/// Timers due this soon after the page looks finished are waited for all the same, and again after each of its next few requests:
/// what comes with a request is often drawn by one more timer.
const GRACE: Duration = Duration::from_millis(500);
const ROUNDS: u8 = 3;
/// The last look at a page that has nothing left but timers. A new one is taken only when the document has changed, and not more often
/// than every 100 ms or twenty times what it took.
#[derive(Default)]
struct Look { of: Option<(u64, u64)>, shown: bool, again: Option<Instant>, /** the document whose style sheets were fetched */ sheets: Option<u64> }
impl Look {
    /// None when it is too early for a new look, or when style sheets had to be fetched first.
    async fn at(&mut self, f: &Rc<Frame>, end: Instant) -> Option<bool> {
        let (mut version, now) = (0, Instant::now()); frames::walk(f, &mut |f| version += f.dom.borrow().version); let of = Some((f.loader, version));
        if self.of == of { return Some(self.shown) } if self.again.is_some_and(|t| now < t) { return None }
        let (mut amount, mut signs) = (0, vec![]); frames::walk(f, &mut |x| { let d = rl_dom::output::drawn(&x.dom.borrow()); amount += d.amount; if x.tree.is_root() { signs = d.signs } });
        let enough = rl_dom::output::Drawn::enough(amount);
        // CSS often hides the loading sign of a finished page.
        // Asked for once, and not longer than the next timer takes: a link may have no usable address, or its server no answer.
        if enough && !signs.is_empty() && self.sheets != Some(f.loader) && f.has_unloaded_sheets() {
            self.sheets = Some(f.loader); let end = frames::left(f).timer.map_or(end, |t| t.min(end));
            let _ = tokio::time::timeout(end.saturating_duration_since(now), f.load_sheets()).await; self.again = Some(Instant::now()); return None
        }
        self.shown = enough && (signs.is_empty() || !f.displays(&signs[..signs.len().min(20)])); self.of = of; self.again = Some(Instant::now() + (now.elapsed() * 20).max(Duration::from_millis(100)));
        Some(self.shown)
    }
}
/// `NavOptions::wait_for` found nothing in time.
#[derive(Debug)]
pub struct NoMatch { pub selector: String, pub waited: Duration, /** the page as it was at the end */ pub nav: NavResult, /** what the address holds, when it is no page: nothing can match later */ pub file: Option<String> }
impl std::fmt::Display for NoMatch { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { if let Some(m) = &self.file { return write!(f, "nothing matches {}: the address holds {m}, not a page", self.selector) } write!(f, "timed out after {} ms: nothing matches {}", self.waited.as_millis(), self.selector)?; if self.nav.status >= 400 { write!(f, " (HTTP status {})", self.nav.status)? } Ok(()) } }
impl std::error::Error for NoMatch {}
#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
pub enum State { Loading, Interactive, DomReady, Loaded }
pub struct Text { pub text: String, pub url: String, pub mime: String, /** of another origin that did not allow this page to read it */ pub foreign: bool, /** of another origin, allowed or not */ pub other: bool, /** of another origin, and not asked for with CORS */ pub opaque: bool,
    /** the bytes that came, when `text` has others */ pub raw: Option<Bytes>, /** they are no UTF-8, and the server names no encoding */ guess: bool, /** the answer forbids to guess its type */ pub nosniff: bool }
pub type Kv = Mutex<FxHashMap<String, Vec<(String, String)>>>;
/// Response bodies for the clients that watch, newest last, and their size.
pub type Bodies = Arc<Mutex<(VecDeque<(u64, Bytes)>, usize)>>;
struct Hist { url: Url, state: Option<Vec<u8>> }
/// A new entry after the current one. The oldest goes when there are 50, as in Chrome; a tab in use for days would keep them all.
fn add_hist(h: &mut (Vec<Hist>, usize), e: Hist) { h.0.truncate(h.1 + 1); h.0.push(e); if h.0.len() > 50 { h.0.remove(0); } h.1 = h.0.len() - 1 }

pub struct PageInner {
    pub id: u64, pub rt: Rc<Rt>, pub shared: Arc<Shared>, pub ctx: Arc<CtxInner>,
    pub events: crate::events::Sender<Arc<PageEvent>>, pub notify: Notify, /// Wakes every request that still waits for the server, to give it up
    pub stop: Notify,
    pub frame: RefCell<Rc<Frame>>, pub session: Kv, pub dialog: RefCell<(bool, Option<String>)>, pub dialogs: Arc<Dialogs>, pub proof: crate::action_proof::Proof, /// A client carries drags on itself, and the frame in which a mouse button went down
    pub drags: Cell<bool>, /// Page.setBypassCSP: documents loaded from now on have no policy
    pub bypass_csp: Cell<bool>, pub grab: RefCell<Option<std::rc::Weak<Frame>>>,
    pub nav: Cell<u64>, pub nav_pending: Cell<bool>, pub nav_error: RefCell<Option<String>>, pub last: RefCell<NavResult>,
    hist: RefCell<(Vec<Hist>, usize)>,
    pub init_scripts: RefCell<Vec<(u64, String, u32)>>, /// name, world (None = all)
    pub bindings: RefCell<Vec<(String, Option<u32>)>>, pub headers: RefCell<Vec<(String, String)>>, pub user_agent: RefCell<Option<String>>, pub viewport: Cell<Viewport>,
    pub intercept: RefCell<Option<Vec<String>>>, /** the same for the response stage */ pub hold: RefCell<Option<Vec<String>>>, pub paused: Arc<Mutex<FxHashMap<u64, oneshot::Sender<InterceptAction>>>>,
    pub bodies: Bodies, pub closed: Cell<bool>, pub multi: Cell<bool>,
    /// Navigations the pages started themselves, one soon after the other
    pub chain: Cell<u32>, pub media: Cell<MediaPrefs>,
    /// Time zone and locale set for this page alone, and the rules of the zone when it is not the one V8 uses.
    /// See `Page::set_emulation`
    pub emulate: RefCell<serde_json::Value>,
    pub place: RefCell<Place>, pub zone: RefCell<Option<Zone>>,
    /// Page scripts do not run after this moment.
    pub js_until: Cell<Option<Instant>>,
    pub leaving: Arc<crate::stop_script::Leaving>,
    /// A script of the user runs, not one of the page: who asked for it gets its error.
    asking: Cell<bool>,
    pub tools: crate::webmcp::Calls,
    /// The scripts of the current page filled the heap, so the page was stopped.
    full: Cell<bool>,
    /// Set when this is the inside of a web worker.
    pub worker: std::cell::OnceCell<worker::Inside>,
    pub overrides: RefCell<Option<Arc<rl_net::Overrides>>>, pub downloads: RefCell<Option<crate::downloads::DownloadSink>>,
}
pub struct Frame {
    pub tools: RefCell<Vec<crate::webmcp::Tool>>, pub tree: frames::Tree, pub dom: DocRef, pub url: RefCell<Url>, pub loader: u64, pub started: Instant, page: Weak<PageInner>,
    worlds: RefCell<FxHashMap<u32, World>>, pub state: Cell<State>, pub alive: Cell<bool>,
    pub timers: RefCell<FxHashMap<u32, Timer>>, next_timer: Cell<u32>, depth: Cell<u32>,
    /// Keys here are (world, number given by the page side)
    pub fetches: RefCell<FxHashMap<(u32, i32), tokio::task::AbortHandle>>, pub sockets: RefCell<FxHashMap<(u32, i32), mpsc::UnboundedSender<WsOut>>>,
    pub inflight: Cell<u32>, busy: Cell<u32>, /** a request started or ended */ pub activity: Cell<Instant>, loaded_at: Cell<Option<Instant>>,
    pub modules: RefCell<FxHashMap<String, v8::Global<v8::Module>>>, /** link elements whose file did not come, and those that a script put in or changed */ lost_sheets: RefCell<rustc_hash::FxHashSet<NodeId>>, script_sheets: RefCell<rustc_hash::FxHashSet<NodeId>>, /** those whose code is wrong */ pub broken_modules: RefCell<FxHashMap<String, modules::Broken>>, pub module_urls: RefCell<Vec<(i32, v8::Global<v8::Module>, Url)>>, pub loading: RefCell<FxHashMap<String, Rc<Notify>>>, pub import_map: RefCell<ImportMap>,
    /// Promises rejected without a handler, with their world
    pub rejected: RefCell<Vec<(v8::Global<v8::Promise>, v8::Global<v8::Value>, u32)>>,
    preload: RefCell<FxHashMap<(String, Option<rl_net::Credentials>), oneshot::Receiver<Result<Text, String>>>>, pub done_scripts: RefCell<FxHashSet<NodeId>>, /** scripts that the parser put into a <template>; they run when they are moved into the document */ pub idle_scripts: RefCell<Vec<NodeId>>, writes: RefCell<String>, parsing: Cell<bool>, saw: Cell<bool>, pub blockers: Cell<u32>,
    pub csp: csp_frame::State, pub sheets: RefCell<FxHashMap<NodeId, Arc<str>>>, /** text of the linked sheets that script may not read */ pub foreign_sheets: RefCell<FxHashMap<NodeId, Arc<str>>>, /** links whose sheet came and may not be used */ refused_sheets: RefCell<FxHashSet<NodeId>>, imports: RefCell<css_imports::Imports>, sheet_turn: tokio::sync::Mutex<()>, sheet_list: RefCell<Option<(u64, SheetList)>>, asked: Cell<bool>, data_free: Cell<(u64, bool)>, rects: RefCell<Option<(u64, FxHashMap<NodeId, [f32; 4]>, bool)>>, pub scrolls: RefCell<crate::Scrolls>, /// Changes that the version of the document does not show, and steps of the version that are no change: hover, active, focus
    /// Only a part of the document came, and why.
    broken: RefCell<Option<String>>,
    /// A script was stopped by a limit, or not started because the time was up.
    stopped: Cell<bool>,
    pub unseen: Cell<u64>, pub quiet: Cell<u64>, charset: RefCell<String>, pub referrer: RefCell<String>,
    pub workers: RefCell<FxHashMap<(u32, i32), worker::Handle>>,
    /// The parser while a script it found runs, so document.write can parse at once.
    parser: RefCell<Option<Rc<RefCell<StreamParser>>>>,
    /// A script from document.write that has to load before the text after it is parsed.
    written_script: Cell<Option<NodeId>>,
    /// Set once something is scrolled: the version of the document that the scroll positions were checked for.
    pub scrolled: Cell<Option<u64>>,
    /// The state of the scroll positions that the frames inside know about
    pub stirred: Cell<u64>,
}
pub struct Busy(Rc<Frame>);
impl Drop for Busy { fn drop(&mut self) { self.0.busy.set(self.0.busy.get() - 1); self.0.poke() } }
struct Inflight(Rc<Frame>);
impl Drop for Inflight { fn drop(&mut self) { self.0.inflight.set(self.0.inflight.get() - 1); self.0.activity.set(Instant::now()); self.0.poke() } }

/// Response as the worker sees it: head first, body in chunks.
pub struct NetResp { pub id: u64, pub url: Url, pub status: u16, pub status_text: String, pub headers: Vec<(String, String)>, first: Option<Bytes>, rx: Option<mpsc::UnboundedReceiver<Result<Bytes, String>>>, keep: Option<Vec<u8>>, save: bool, page: Rc<PageInner>, size: u64, /** see `rl_net::Response` */ pub cross_origin: bool, _inflight: Option<Inflight> }
impl NetResp {
    /// The body goes into a file: no copy for `Page::response_body`, and it goes on when the page stops loading.
    pub fn keep_nothing(&mut self) { self.keep = None; self.save = true }
    pub fn header(&self, k: &str) -> Option<&str> { self.headers.iter().find(|h| h.0.eq_ignore_ascii_case(k)).map(|h| h.1.as_str()) }
    pub fn mime(&self) -> String { self.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase() }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, String> {
        let r = match self.first.take() { Some(b) if !b.is_empty() => Some(Ok(b)), _ => match &mut self.rx { Some(rx) => match self.save { true => rx.recv().await, false => { let stop = self.page.stop.notified(); tokio::select! { biased; r = rx.recv() => r, _ = stop => { self.rx = None; return Err(self.page.given_up(self.id)) } } } }, None => None } };
        match r {
            Some(Ok(b)) => { self.size += b.len() as u64; if let Some(k) = &mut self.keep { if k.len() + b.len() <= 32 << 20 { k.extend_from_slice(&b) } else { self.keep = None } } Ok(Some(b)) }
            Some(Err(e)) => { let (id, x) = (self.id, e.clone()); self.page.emit(|| PageEvent::RequestFailed { id, error: x, canceled: false }); self.rx = None; Err(e) }
            None => { if self.rx.take().is_some() || self.keep.is_some() || self.id != 0 { let (id, bytes) = (self.id, self.size); if let Some(k) = self.keep.take() { self.page.keep_body(id, k.into()) } if self.id != 0 { self.page.emit(|| PageEvent::RequestFinished { id, bytes }); self.id = 0; } } Ok(None) }
        }
    }
    pub async fn bytes(mut self) -> Result<Bytes, String> { let Some(a) = self.chunk().await? else { return Ok(Bytes::new()) }; let Some(b) = self.chunk().await? else { return Ok(a) }; let mut v = a.to_vec(); v.extend_from_slice(&b); while let Some(c) = self.chunk().await? { v.extend_from_slice(&c) } Ok(v.into()) }
}
/// What a request ends with after `Page::stop_loading`.
const STOPPED: &str = "net::ERR_ABORTED (loading was stopped)";
/// Head = url, status, status text, headers, from cache, other origin.
/// Address, status, its text, headers, from the cache, cross origin, redirects before it
type Head = (Url, u16, String, Vec<(String, String)>, bool, bool, Vec<(Url, u16)>);
enum Held { Go(Head), Again(Request), Body(Url, (u16, String, Vec<(String, String)>, Vec<u8>)), Fail(String) }
/// A client that always gives the same wrong password must not keep a request going for ever.
const MAX_SIGN_INS: u32 = 5;
/// Credentials go only to the address that asked for them, and only for requests that may carry credentials.
/// So a request with a body that was sent on to another address is not repeated.
fn may_sign_in(req: &Request, asked: &Url) -> bool {
    (req.url == *asked || matches!(&*req.method, "GET" | "HEAD")) && req.cors.as_ref().is_none_or(|c| match c.credentials {
        rl_net::Credentials::Include => true, rl_net::Credentials::Omit => false, rl_net::Credentials::SameOrigin => req.page_origin().is_some_and(|p| p == asked.origin()) })
}
enum Msg { Full(Head, Bytes), Head(Head), Err(String) }

impl PageInner {
    pub fn new(id: u64, rt: Rc<Rt>, shared: Arc<Shared>, ctx: Arc<CtxInner>, events: crate::events::Sender<Arc<PageEvent>>, paused: Arc<Mutex<FxHashMap<u64, oneshot::Sender<InterceptAction>>>>, dialogs: Arc<Dialogs>, leaving: Arc<crate::stop_script::Leaving>, o: PageOptions) -> Rc<Self> {
        let view = o.viewport.unwrap_or(shared.identity.profile.viewport);
        Rc::new_cyclic(|w| { let f = Frame::new(w.clone(), Url::parse("about:blank").unwrap(), 0, Default::default()); f.state.set(State::Loaded); f.dom.borrow_mut_blank(); PageInner {
            id, rt, shared, ctx, events, notify: Notify::new(), stop: Notify::new(), frame: RefCell::new(f), session: Default::default(), dialog: RefCell::new((true, None)), dialogs, leaving, nav: Cell::new(0), nav_pending: Cell::new(false), nav_error: RefCell::new(None), last: RefCell::new(NavResult { url: "about:blank".into(), ..Default::default() }),
            hist: RefCell::new((vec![Hist { url: Url::parse("about:blank").unwrap(), state: None }], 0)), init_scripts: RefCell::new(o.init_scripts.into_iter().map(|s| (0, s, MAIN_WORLD)).collect()), bindings: Default::default(), headers: Default::default(), user_agent: Default::default(), viewport: Cell::new(view),
            intercept: Default::default(), hold: Default::default(), paused, bodies: Default::default(), closed: Cell::new(false), multi: Cell::new(false), proof: Default::default(), drags: Cell::new(false), bypass_csp: Cell::new(false), grab: RefCell::new(None), emulate: Default::default(), worker: Default::default(), chain: Cell::new(0), media: Default::default(), place: Default::default(), zone: Default::default(), tools: Default::default(), js_until: Cell::new(None), asking: Cell::new(false), full: Cell::new(false), overrides: Default::default(), downloads: Default::default() } })
    }
    fn full_text(&self) -> String {
        if self.rt.heaps_shared_out() { return "the page ran out of memory and was stopped (all open pages together filled the memory that V8 can use)".into() }
        format!("the page ran out of memory and was stopped (V8 heap limit {} MB)", self.shared.cfg.heap_limit_mb.max(runtime::MIN_HEAP_MB))
    }
    fn out_of_memory(&self, f: &Frame) {
        if let Some(w) = self.worker.get() { return w.fail(self.full_text().replace("page", "worker")) }
        self.emit(|| PageEvent::Exception { text: self.full_text(), stack: None, world: MAIN_WORLD });
        let cur = self.cur_frame(); if !f.alive.get() || !cur.alive.get() { return }
        self.full.set(true); *self.nav_error.borrow_mut() = Some(self.full_text()); cur.kill()
    }
    pub fn media_json(&self) -> serde_json::Value { let m = self.media.get(); serde_json::json!({ "print": m.print, "dark": m.dark, "reduced": m.reduced_motion }) }
    /// What a worker of this page needs to report to it. A worker passes on what it got from its own page.
    pub fn outlet(&self, loader: u64) -> worker::Outlet {
        if let Some(w) = self.worker.get() { return w.outlet(|o| o.clone()) }
        worker::Outlet { events: self.events.clone(), paused: self.paused.clone(), bodies: self.bodies.clone(), headers: self.headers.borrow().clone(), user_agent: self.user_agent.borrow().clone(), hold: self.hold.borrow().clone(), intercept: self.intercept.borrow().clone(), place: self.place.borrow().clone(), overrides: self.overrides.borrow().clone(), loader }
    }
    pub fn worker_settings(self: &Rc<Self>, o: &worker::Outlet) {
        *self.headers.borrow_mut() = o.headers.clone(); *self.user_agent.borrow_mut() = o.user_agent.clone(); *self.hold.borrow_mut() = o.hold.clone(); *self.intercept.borrow_mut() = o.intercept.clone(); *self.overrides.borrow_mut() = o.overrides.clone();
        if *self.place.borrow() != o.place { *self.place.borrow_mut() = o.place.clone(); self.moved() }
    }
    pub fn for_worker(s: worker::Seed, rt: Rc<Rt>, inside: worker::Inside, url: Url, o: &worker::Outlet) -> Rc<Self> {
        let (policy, bypass) = (s.csp, s.bypass_csp); let p = Self::new(0, rt, s.shared, s.ctx, o.events.clone(), o.paused.clone(), Default::default(), Default::default(), PageOptions { viewport: Some(s.viewport), ..Default::default() });
        let _ = p.worker.set(inside); p.bypass_csp.set(bypass); p.worker_settings(o);
        let f = Frame::new(Rc::downgrade(&p), url, o.loader, String::new()); f.set_csp(policy); *p.frame.borrow_mut() = f; p
    }
    /// What every request of this page carries.
    pub fn prepare(&self, req: &mut Request) {
        for (k, v) in self.headers.borrow().iter() { req.headers.retain(|h| !h.0.eq_ignore_ascii_case(k)); req.headers.push((k.clone(), v.clone())) }
        if let Some(l) = self.accept_language() { if !req.headers.iter().any(|h| h.0.eq_ignore_ascii_case("accept-language")) { req.headers.push(("accept-language".into(), l)) } }
        if req.user_agent.is_none() { req.user_agent = self.ua() }
        if req.proxy.is_none() { req.proxy = self.ctx.opts.proxy.clone() }
        req.overrides = self.overrides.borrow().clone();
    }
    pub fn skips(&self, k: ResourceKind) -> bool { self.shared.net.skips(k, self.overrides.borrow().as_deref()) }
    /// Is this type requested for every element that names one?
    pub fn loads(&self, k: ResourceKind) -> bool { self.overrides.borrow().as_ref().and_then(|o| o.loads(k)).unwrap_or_else(|| self.shared.cfg.net.loads(k)) }
    pub fn emit(&self, f: impl FnOnce() -> PageEvent) {
        let to = |e: &crate::events::Sender<Arc<PageEvent>>| if e.receiver_count() > 0 { let _ = e.send(Arc::new(f())); };
        match self.worker.get() { None => to(&self.events), Some(w) => { let e = w.outlet(|o| o.events.clone()); to(&e) } }
    }
    fn watched(&self) -> bool { match self.worker.get() { None => self.events.receiver_count() > 0, Some(w) => w.outlet(|o| o.events.receiver_count() > 0) } }
    pub fn cur_frame(&self) -> Rc<Frame> { self.frame.borrow().clone() }
    fn keep_body(&self, id: u64, b: Bytes) { let to = match self.worker.get() { None => self.bodies.clone(), Some(w) => w.outlet(|o| o.bodies.clone()) }; let mut k = to.lock().unwrap(); k.1 += b.len(); k.0.push_back((id, b)); while k.1 > 64 << 20 || k.0.len() > 2000 { if let Some(x) = k.0.pop_front() { k.1 -= x.1.len() } else { break } } }
    /// Page over context; the browser's own languages are the default of the network client.
    fn accept_language(&self) -> Option<String> { let (p, c) = (self.place.borrow(), &self.ctx.opts.place); if *p == Place::default() && *c == Place::default() { return None } p.over(c).accept_language() }
    /// (time zone, locale) that V8 would get wrong, and navigator.languages.
    fn placed(&self) -> (Option<String>, Option<String>, Option<Vec<String>>) {
        let p = self.place.borrow().over(&self.ctx.opts.place); let id = &self.shared.identity;
        let (z, l) = crate::identity::differs(p.timezone.as_deref().or(id.timezone.as_deref()), p.locale.as_deref().or(id.locale.as_deref())); (z, l, p.language_list())
    }
    /// `place` was changed: tell every running script world, also those of frames and workers.
    pub fn moved(self: &Rc<Self>) {
        *self.zone.borrow_mut() = None; let (zone, locale, languages) = self.placed();
        let v = serde_json::json!({ "zone": zone, "locale": locale, "languages": languages.unwrap_or_else(|| self.shared.identity.languages.clone()) }).to_string();
        worker::refresh(self);
        for f in frames::all(&self.cur_frame()) {
            for (w, _) in f.contexts() { let _ = f.js(w, |s, h| { if let Some(e) = v8::String::new(s, &v).and_then(|t| v8::json::parse(s, t)) { call_hook(s, h, "place", &[e], &f.page()); } }); }
        }
    }
    /// Can the history move by `n`?
    pub fn can_go(&self, n: i64) -> bool { let h = self.hist.borrow(); let to = h.1 as i64 + n; to >= 0 && to < h.0.len() as i64 }
    /// `emulate` was changed: tell every running script world.
    pub fn emulated(self: &Rc<Self>) {
        let v = match &*self.emulate.borrow() { serde_json::Value::Null => "{}".into(), v => v.to_string() };
        for f in frames::all(&self.cur_frame()) { for (w, _) in f.contexts() { let _ = f.js(w, |s, h| { if let Some(e) = v8::String::new(s, &v).and_then(|t| v8::json::parse(s, t)) { call_hook(s, h, "emulate", &[e], &f.page()); } }); } }
    }
    /// Rules of the page's zone for the functions in 28-timezone.js; None when V8's own zone is right.
    pub fn with_zone<R>(&self, f: impl FnOnce(&mut Zone) -> R) -> Option<R> {
        let mut z = self.zone.borrow_mut(); if z.is_none() { *z = self.placed().0.and_then(|n| Zone::open(&n)) } z.as_mut().map(f)
    }
    pub fn ua(&self) -> Option<String> { self.user_agent.borrow().clone().or_else(|| self.ctx.opts.user_agent.clone()) }

    /// Every request of a page goes through here: headers, interception, events, in-flight count.
    pub async fn request(self: &Rc<Self>, frame: Option<&Rc<Frame>>, req: Request, rtype: &str, loader: u64) -> Result<NetResp, String> {
        let id = self.shared.next_id(); let stop = self.stop.notified(); tokio::pin!(stop);
        tokio::select! { biased; r = self.ask_server(id, frame, req, rtype, loader) => r, _ = stop => Err(self.given_up(id)) }
    }
    fn given_up(&self, id: u64) -> String { self.emit(|| PageEvent::RequestFailed { id, error: STOPPED.into(), canceled: true }); STOPPED.into() }
    async fn ask_server(self: &Rc<Self>, id: u64, frame: Option<&Rc<Frame>>, mut req: Request, rtype: &str, loader: u64) -> Result<NetResp, String> {
        let loader = self.worker.get().map_or(loader, |w| w.outlet(|o| o.loader));
        self.prepare(&mut req);
        let guard = frame.map(|f| { f.inflight.set(f.inflight.get() + 1); f.activity.set(Instant::now()); Inflight(f.clone()) });
        let watch = self.watched();
        if watch { self.emit(|| PageEvent::RequestHeaders { id, headers: self.shared.net.outgoing(&req) }) }
        if watch { self.emit(|| PageEvent::Request { id, loader_id: loader, url: req.url.to_string(), method: req.method.clone(), headers: req.headers.clone(), body: req.body.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()), resource_type: rtype.into() }) }
        let stop = self.intercept.borrow().as_ref().is_some_and(|p| p.is_empty() || p.iter().any(|p| glob(p, req.url.as_str())));
        if stop {
            let (tx, rx) = oneshot::channel(); match self.worker.get() { None => self.paused.clone(), Some(w) => w.outlet(|o| o.paused.clone()) }.lock().unwrap().insert(id, tx);
            self.emit(|| PageEvent::RequestPaused { id, url: req.url.to_string(), method: req.method.clone(), headers: req.headers.clone(), body: req.body.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()), resource_type: rtype.into() });
            // a shared worker works on for its other pages when the page that was asked is gone
            let gone = || if self.worker.get().is_some_and(|w| w.is_shared()) { InterceptAction::Continue { url: None, method: None, headers: None, body: None } } else { InterceptAction::Fail { reason: "Aborted".into() } };
            match rx.await.unwrap_or_else(|_| gone()) {
                InterceptAction::Continue { url, method, headers, body } => { if let Some(u) = url { req.url = Url::parse(&u).map_err(|e| e.to_string())? } if let Some(m) = method { req.method = m } if let Some(h) = headers { req.headers = h } if let Some(b) = body { req.body = Some(b.into()) } }
                InterceptAction::Fulfill { status, status_text, headers, body } => return Ok(self.made_up(id, req.url.clone(), (status, status_text, headers, body), guard)),
                InterceptAction::Fail { reason } => return Err(self.refused(id, reason)),
                InterceptAction::Head { .. } | InterceptAction::Auth { .. } => {}
            }
        }
        // Only a page with response interception keeps a copy of the request, to be able to sign in.
        let hold = self.hold.borrow().as_ref().is_some_and(|p| p.is_empty() || p.iter().any(|p| glob(p, req.url.as_str())));
        let mut tries = 0;
        let ((url, status, status_text, headers, cached, cross_origin, _), first, rx) = loop {
        let again = hold.then(|| req.clone()); let net = self.shared.net.clone();
        let (tx, rx) = oneshot::channel(); let (btx, brx) = mpsc::unbounded_channel();
        // a possible download needs its head before the body, also when the body breaks off
        let split = self.downloads.borrow().is_some() && matches!(rtype, "Document" | "iframe" | "Download");
        // of a page that breaks off everything that came is kept
        let page = matches!(rtype, "Document" | "iframe");
        let task = self.shared.io.spawn(async move {
            match net.fetch(req).await {
                Err(e) => { let _ = tx.send(Msg::Err(e.to_string())); }
                Ok(mut r) => {
                    let small = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-length")).and_then(|h| h.1.parse::<u64>().ok()).is_some_and(|n| n <= 1 << 20) && !split;
                    let c = r.from_cache; let head = (r.url.clone(), r.status, std::mem::take(&mut r.status_text), std::mem::take(&mut r.headers), c, r.cross_origin, std::mem::take(&mut r.redirects));
                    if small && page && !c {
                        let mut all = vec![];
                        let e = loop { match r.chunk().await { Ok(Some(b)) => all.extend_from_slice(&b), Ok(None) => break None, Err(e) => break Some(e.to_string()) } };
                        let _ = match e {
                            Some(e) if !all.is_empty() => { let _ = btx.send(Ok(all.into())); let _ = btx.send(Err(e)); tx.send(Msg::Head(head)) }
                            Some(e) => tx.send(Msg::Err(e)), None => tx.send(Msg::Full(head, all.into())),
                        };
                        return
                    }
                    if small || c { let _ = tx.send(match r.bytes().await { Ok(b) => Msg::Full(head, b), Err(e) => Msg::Err(e.to_string()) }); return }
                    if tx.send(Msg::Head(head)).is_err() { return }
                    loop { match r.chunk().await { Ok(Some(b)) => if btx.send(Ok(b)).is_err() { return }, Ok(None) => return, Err(e) => { let _ = btx.send(Err(e.to_string())); return } } }
                }
            }
        });
        struct Abort(Option<tokio::task::AbortHandle>); impl Drop for Abort { fn drop(&mut self) { if let Some(a) = &self.0 { a.abort() } } }
        let mut ab = Abort(Some(task.abort_handle())); let m = rx.await; ab.0 = None;
        let got = match m { Ok(Msg::Full(h, b)) => (h, Some(b), None), Ok(Msg::Head(h)) => (h, None, Some(brx)),
            Ok(Msg::Err(e)) => { self.emit(|| PageEvent::RequestFailed { id, error: e.clone(), canceled: false }); return Err(e) } Err(_) => return Err("request stopped".into()) };
            if watch && !got.0.6.is_empty() { self.emit(|| PageEvent::Redirected { id, hops: got.0.6.iter().map(|h| (h.0.to_string(), h.1)).collect() }) }
            let Some(again) = again else { break got };
            tries += 1;
            match self.hold_response(id, got.0, again, tries).await {
                Held::Go(h) => break (h, got.1, got.2),
                Held::Again(r) => req = r,
                Held::Body(u, r) => return Ok(self.made_up(id, u, r, guard)),
                Held::Fail(e) => return Err(self.refused(id, e)),
            }
        };
        if watch { self.emit(|| PageEvent::Response { id, url: url.to_string(), status, headers: headers.clone(), mime: mime_of(&headers), from_cache: cached }) }
        Ok(NetResp { id, url, status, status_text, headers, first, rx, keep: watch.then(Vec::new), save: false, page: self.clone(), size: 0, cross_origin, _inflight: guard })
    }

    fn refused(&self, id: u64, reason: String) -> String { self.emit(|| PageEvent::RequestFailed { id, error: format!("net::ERR_{}", reason.to_ascii_uppercase()), canceled: false }); reason }
    /// A response that a client wrote.
    fn made_up(self: &Rc<Self>, id: u64, url: Url, (status, status_text, headers, body): (u16, String, Vec<(String, String)>, Vec<u8>), guard: Option<Inflight>) -> NetResp {
        self.emit(|| PageEvent::Response { id, url: url.to_string(), status, headers: headers.clone(), mime: mime_of(&headers), from_cache: false });
        for h in &headers { if h.0.eq_ignore_ascii_case("set-cookie") { self.ctx.jar.set_from_header(&url, &h.1) } }
        NetResp { id, url, status, status_text, headers, first: Some(body.into()), rx: None, keep: Some(vec![]), save: false, page: self.clone(), size: 0, cross_origin: false, _inflight: guard }
    }
    /// The response stage of interception: first the question for a sign-in, then the head of the response.
    async fn hold_response(self: &Rc<Self>, id: u64, mut h: Head, mut req: Request, tries: u32) -> Held {
        let asks = h.1 == 401 && tries <= MAX_SIGN_INS && h.3.iter().any(|h| h.0.eq_ignore_ascii_case("www-authenticate")) && may_sign_in(&req, &h.0);
        for auth in [true, false] {
            if auth && !asks { continue }
            let (tx, rx) = oneshot::channel(); self.paused.lock().unwrap().insert(id, tx);
            self.emit(|| PageEvent::ResponsePaused { id, url: h.0.to_string(), status: h.1, headers: h.3.clone(), mime: mime_of(&h.3), from_cache: h.4, auth });
            match rx.await.unwrap_or(InterceptAction::Fail { reason: "Aborted".into() }) {
                InterceptAction::Continue { .. } => {}
                InterceptAction::Fail { reason } => return Held::Fail(reason),
                InterceptAction::Fulfill { status, status_text, headers, body } => return Held::Body(h.0, (status, status_text, headers, body)),
                InterceptAction::Head { status, status_text, headers } => {
                    if let Some(s) = status { h.1 = s } if let Some(t) = status_text { h.2 = t }
                    if let Some(new) = headers { for x in &new { if x.0.eq_ignore_ascii_case("set-cookie") && !h.3.contains(x) { self.ctx.jar.set_from_header(&h.0, &x.1) } } h.3 = new }
                }
                InterceptAction::Auth { user, password } => if auth {
                    use base64::Engine;
                    req.url = h.0;
                    req.headers.retain(|h| !h.0.eq_ignore_ascii_case("authorization"));
                    req.headers.push(("Authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))));
                    return Held::Again(req);
                },
            }
        }
        Held::Go(h)
    }

    pub async fn navigate(self: &Rc<Self>, url: &str, o: &NavOptions, hist: HistMode) -> Result<()> {
        let seq = self.nav.get() + 1; self.nav.set(seq); self.nav_pending.set(true); *self.nav_error.borrow_mut() = None;
        let r = self.navigate2(url, o, hist, seq).await;
        if self.nav.get() == seq { self.nav_pending.set(false); if let Some(e) = r.as_ref().err().filter(|e| !e.is::<crate::downloads::Aborted>() && !e.to_string().ends_with(STOPPED)) { *self.nav_error.borrow_mut() = Some(e.to_string()) } }
        self.notify.notify_waiters(); r
    }
    async fn navigate2(self: &Rc<Self>, url: &str, o: &NavOptions, hist: HistMode, seq: u64) -> Result<()> {
        let old = self.cur_frame(); let loader = self.shared.next_id();
        let u = Url::parse(url).or_else(|_| old.base_url().join(url)).map_err(|e| anyhow!("bad URL {}: {e}", rl_net::hide_passwords(url)))?;
        if o.html.is_none() && !self.may_leave() { if o.initiator.is_some() { return Ok(()) } bail!("net::ERR_ABORTED: the page was kept by its beforeunload handler") }
        self.emit(|| PageEvent::NavigationStarted { url: u.to_string(), loader_id: loader });
        let referrer = o.headers.iter().find(|h| h.0.eq_ignore_ascii_case("referer")).map(|h| h.1.clone()).unwrap_or_default();
        enum Src { Text(String), Net(NetResp) }
        let (src, res) = if let Some(h) = &o.html { (Src::Text(h.clone()), NavResult { url: u.to_string(), status: 200, ..Default::default() }) }
            else { match u.scheme() {
                "about" => (Src::Text(String::new()), NavResult { url: u.to_string(), status: 200, ..Default::default() }),
                "data" => { let (m, b) = data_url(&u).ok_or_else(|| anyhow!("bad data URL"))?; (Src::Text(wrap(&m, &String::from_utf8_lossy(&b))), NavResult { url: u.to_string(), status: 200, headers: vec![("content-type".into(), m)], ..Default::default() }) }
                "http" | "https" => {
                    let mut r = Request::get(u.clone()); r.method = o.method.clone(); r.headers = o.headers.clone(); r.body = o.body.clone().map(Into::into); r.kind = ResourceKind::Document; r.jar = Some(self.ctx.jar.clone()); r.page_url = Url::parse(&referrer).ok().filter(|r| r.has_host());
                    if let Some(i) = &o.initiator { r.referrer = Some(i.to_string()); if matches!(i.scheme(), "http" | "https") { r.page_url = Some(i.clone()) } }
                    // Another thread sends the request, and the first poll starts that. While the server thinks V8 can start: almost every
                    // page has scripts. With more pages than one there is no such idle time, and one without scripts would only pay for it.
                    let ask = self.request(None, r, "Document", loader); tokio::pin!(ask);
                    let early = tokio::select! { biased; r = &mut ask => Some(r), _ = std::future::ready(()) => { if crate::browser::alone(&self.shared) { self.rt.warm() } None } };
                    let resp = match early { Some(r) => r, None => ask.await }.map_err(|e| anyhow!("{}: {e}", rl_net::hide_passwords(url)))?;
                    let res = NavResult { url: resp.url.to_string(), status: resp.status, headers: resp.headers.clone(), ..Default::default() }; (Src::Net(resp), res)
                }
                s => bail!("cannot open {s}: URLs"),
            } };
        if self.nav.get() != seq { bail!("navigation was replaced by a newer one") }
        let src = match src { Src::Net(r) if crate::downloads::wanted(self, &r) => { crate::downloads::save(self, r, None); return Err(crate::downloads::Aborted.into()) } s => s };
        if matches!(res.status, 204 | 205) { *self.last.borrow_mut() = res; return Ok(()) }
        // commit
        let final_url = { let mut f = Url::parse(&res.url)?; if f.fragment().is_none() { f.set_fragment(u.fragment()) } f };
        let referrer = o.initiator.as_ref().and_then(|i| rl_net::referrer_for(i, &final_url)).unwrap_or(referrer);
        if self.full.take() { *self.nav_error.borrow_mut() = None }
        old.unload(); old.kill(); self.dialogs.touched.store(false, std::sync::atomic::Ordering::Relaxed);
        let f = Frame::new(Rc::downgrade(self), final_url.clone(), loader, referrer);
        // a document without a server of its own takes over the policy of the page that opened it, and new HTML that of the page it replaces
        if o.html.is_some() && *old.url.borrow() == final_url || o.initiator.is_some() && matches!(final_url.scheme(), "about" | "data") { f.set_csp(old.csp.get()) } else if o.html.is_none() { f.set_csp(csp_frame::of(self, &res.headers, &final_url)) }
        self.multi.set(false); *self.frame.borrow_mut() = f.clone(); *self.last.borrow_mut() = res;
        { let mut h = self.hist.borrow_mut(); let i = h.1; match hist { HistMode::Push => add_hist(&mut h, Hist { url: final_url.clone(), state: None }), HistMode::Replace => h.0[i] = Hist { url: final_url.clone(), state: None }, HistMode::Go(n) => { h.1 = n; h.0[n].url = final_url.clone() } } }
        self.nav_pending.set(false);
        self.emit(|| PageEvent::Navigated { url: final_url.to_string(), loader_id: loader });
        if self.init_scripts.borrow().iter().any(|s| s.2 == MAIN_WORLD) || self.bindings.borrow().iter().any(|b| b.1.is_none()) || self.shared.cfg.stealth { let _ = f.js(0, |_, _| ()); }
        f.start_worlds();
        self.notify.notify_waiters();
        let b = f.busy();
        tokio::task::spawn_local(async move { let _b = b; match src { Src::Text(t) => { let p = Rc::new(RefCell::new(StreamParser::new(f.dom.clone(), true))); f.feed(&p, &t).await; f.finish(p).await } Src::Net(r) => f.stream(r).await } });
        Ok(())
    }
    /// Fires beforeunload; false when the page is to be kept. Only a page the user has touched can ask.
    pub fn may_leave(&self) -> bool {
        let f = self.cur_frame(); if !f.has_js() { return true }
        let touched = self.dialogs.touched.load(std::sync::atomic::Ordering::Relaxed); let page = f.page();
        f.js(0, |s, h| { let a = v8::Boolean::new(s, touched).into(); call_hook(s, h, "beforeUnload", &[a], &page).is_none_or(|v| !v.is_false()) }).unwrap_or(true)
    }
    /// Wait until the current document (following redirects made by script) reaches a state. Settled waits at most `cap` after `load`.
    pub async fn wait_until(self: &Rc<Self>, w: WaitUntil, timeout: Duration, cap: Option<Duration>) -> Result<bool> { self.wait_shown(w, timeout, cap, Shown::Never).await }
    /// The same after a navigation: Settled does not wait for the timers of a page that shows its content.
    pub async fn wait_shown(self: &Rc<Self>, w: WaitUntil, timeout: Duration, cap: Option<Duration>, shown: Shown<'_>) -> Result<bool> {
        let end = Instant::now() + timeout; let cap = cap.unwrap_or(self.shared.cfg.settle_limit); let (mut look, mut since) = (Look::default(), None::<(Instant, u8)>);
        loop {
            let n = self.notify.notified(); tokio::pin!(n); n.as_mut().enable();
            let f = self.cur_frame(); let mut next = end;
            if !self.nav_pending.get() {
                if let Some(e) = self.nav_error.borrow().clone() { bail!(e) }
                match frames::reached(&f, w) { Ok(()) => return Ok(true), Err(t) => if let Some(t) = t { next = next.min(t) } }
                if let (Some(l), true) = (f.loaded_at.get(), !matches!(w, WaitUntil::Done | WaitUntil::NetworkIdle | WaitUntil::NetworkAlmostIdle)) { let c = l + cap; if Instant::now() >= c || w == WaitUntil::Settled && frames::nothing_before(&f, c) { return Ok(false) } next = next.min(c) }
                if w == WaitUntil::Settled && !matches!(shown, Shown::Never) && frames::nothing_before(&f, Instant::now()) {
                    let there = if let Shown::Match(css) = shown { if self.first(css)?.is_some() { return Ok(false) } Some(false) } else { look.at(&f, next).await };
                    match there {
                        Some(true) => { let s = since.get_or_insert_with(|| (Instant::now(), 0)); let a = frames::last_request(&f); if a > s.0 && s.1 < ROUNDS { *s = (a, s.1 + 1) } let (t, now) = (s.0 + GRACE, Instant::now());
                            if now < t && !frames::nothing_before(&f, t) { next = next.min(t) }
                            // Our own work is no timer of the page and soon done: a look at what is in view may still bring content.
                            else { match frames::own_work(&f) { Some(d) if now < t + GRACE => next = next.min(d.max(now)), _ => return Ok(false) } } }
                        Some(false) => since = None,
                        None => next = next.min(look.again.unwrap_or(next)),
                    }
                }
            }
            if Instant::now() >= end { if !self.nav_pending.get() && f.loader != 0 && matches!(w, WaitUntil::Settled) { return Ok(false) } bail!("timed out after {} ms", timeout.as_millis()) }
            tokio::select! { _ = &mut n => {}, _ = tokio::time::sleep_until((next + Duration::from_millis(1)).into()) => {} }
        }
    }
    pub async fn goto(self: &Rc<Self>, url: &str, o: NavOptions, h: HistMode) -> Result<NavResult> {
        if let Some(css) = &o.wait_for { self.first(css)?; }
        self.chain.set(0);
        let t = Instant::now(); let seq = self.nav.get() + 1;
        // Many scripts that each stay inside their budget must not outlive the navigation.
        self.js_until.set(Some(t + o.stop_scripts.map_or(o.timeout, |s| s.min(o.timeout))));
        struct Open<'a>(&'a PageInner, u64, bool); impl Drop for Open<'_> { fn drop(&mut self) { if self.2 && self.0.nav.get() == self.1 { self.0.js_until.set(None) } } }
        let mut open = Open(self, seq, true);
        tokio::time::timeout(o.timeout, self.navigate(url, &o, h)).await.map_err(|_| anyhow!("timed out after {} ms", o.timeout.as_millis()))??;
        let left = o.timeout.saturating_sub(t.elapsed()); let cap = o.wait_cap.filter(|c| *c < left);
        if o.wait_until != WaitUntil::Commit { match self.wait_shown(o.wait_until, cap.unwrap_or(left), o.settle_cap, o.wait_for.as_deref().map_or(Shown::Look, Shown::Match)).await { Err(e) if cap.is_none() || self.nav_pending.get() || self.nav_error.borrow().is_some() => return Err(e), _ => {} } }
        open.1 = self.nav.get(); open.2 = o.stop_scripts.is_none();
        let late = o.wait_until == WaitUntil::Settled && cap.is_none() && o.wait_for.is_none() && t.elapsed() >= o.timeout;
        let whole = self.cur_frame().state.get() == State::Loaded; let mut n = self.arrived(&o, t).await?;
        // The time ran out while the page was still on its way, or a script that it waits for; or only what the page does afterwards is missing.
        if late && !n.settled { n.short = Some(match n.short { None if whole => Short::Time, Some(Short::Script) if o.stop_scripts.is_some_and(|s| s < o.timeout) && whole => Short::Script, _ => Short::Document }) }
        Ok(n)
    }
    /// The end of a navigation: waits for the element that is asked for.
    async fn arrived(self: &Rc<Self>, o: &NavOptions, start: Instant) -> Result<NavResult> {
        let file = o.wait_for.as_ref().and_then(|_| self.last.borrow().mime()).filter(|m| !crate::readable(m)); let end = if file.is_some() { Instant::now() } else { start + o.timeout };
        let found = match &o.wait_for { Some(css) => self.wait_for(css, end).await?.is_some(), None => true };
        let r = self.last.borrow().clone(); let url = self.cur_frame().url.borrow().to_string(); let nav = self.outcome(NavResult { url, ..r });
        match &o.wait_for { Some(css) if !found => Err(NoMatch { selector: css.clone(), waited: o.timeout, nav, file }.into()), _ => Ok(nav) }
    }
    fn first(&self, css: &str) -> Result<Option<NodeId>> { self.cur_frame().dom.borrow().query(DOC, css).map_err(|e| anyhow!("bad selector {css}: {e}")) }
    /// The first element that matches, None when there is none until `end`.
    pub async fn wait_for(self: &Rc<Self>, css: &str, end: Instant) -> Result<Option<NodeId>> {
        loop {
            let n = self.notify.notified(); tokio::pin!(n); n.as_mut().enable();
            if let Some(n) = self.first(css)? { return Ok(Some(n)) }
            tokio::select! { _ = &mut n => {}, _ = tokio::time::sleep_until(end.into()) => return Ok(None) }
        }
    }
    /// Fills in whether the page has settled, whatever state the caller waited for.
    pub fn outcome(&self, r: NavResult) -> NavResult {
        let mut left = frames::left(&self.cur_frame()); let short = if left.broken.is_some() { Some(Short::Document) } else if left.stopped { Some(Short::Script) } else { None }; let mut reason = left.reason(); let now = Instant::now(); let pending_timers = left.pending(now);
        let mut short = short; if let (None, false, Some((after, to))) = (short, left.loading, self.refresh(&r)) { short = Some(Short::Next); reason = Some(format!("the page asks the browser to go on to {} after {after} s (meta refresh or Refresh header), which Rlight does not do", rl_net::hide_passwords(&to))) }
        NavResult { settled: reason.is_none(), next_timer_ms: left.timer.into_iter().chain(left.own).chain(left.looping).min().map(|t| t.saturating_duration_since(now).as_millis() as u64), reason, pending_timers, short, ..r }
    }
    /// Where the page sends its reader by itself, and after how many seconds, when that is soon.
    fn refresh(&self, r: &NavResult) -> Option<(f64, String)> {
        let f = self.cur_frame(); let d = f.dom.borrow();
        let head = d.children(DOC).find(|&n| d.tag(n) == "html").and_then(|h| d.children(h).find(|&n| d.tag(n) == "head"));
        let l = head.into_iter().flat_map(|h| d.children(h)).filter(|&n| d.tag(n) == "meta" && d.attr(n, "http-equiv").is_some_and(|v| v.trim().eq_ignore_ascii_case("refresh"))).filter_map(|n| d.attr(n, "content"));
        let (after, to) = l.chain(r.headers.iter().filter(|h| h.0.eq_ignore_ascii_case("refresh")).map(|h| h.1.as_str())).find_map(refresh_in)?;
        (after <= 10.0).then(|| (after, f.base_url().join(to).map_or_else(|_| to.to_string(), |u| u.to_string())))
    }
    pub async fn go(self: &Rc<Self>, delta: i32, o: NavOptions) -> Result<Option<NavResult>> {
        let start = Instant::now(); if let Some(css) = &o.wait_for { self.first(css)?; }
        let (i, url, same, state) = { let h = self.hist.borrow(); let i = h.1 as i64 + delta as i64; if i < 0 || i >= h.0.len() as i64 { return Ok(None) } let i = i as usize; let a = &h.0[h.1].url; let b = &h.0[i].url; let mut x = a.clone(); let mut y = b.clone(); x.set_fragment(None); y.set_fragment(None);
            (i, b.to_string(), h.0[i].state.is_some() || h.0[h.1].state.is_some() || (x == y && delta != 0), h.0[i].state.clone()) };
        if same {
            self.hist.borrow_mut().1 = i; let f = self.cur_frame(); *f.url.borrow_mut() = Url::parse(&url)?;
            f.hook("popState", |s| vec![match state { Some(b) => ops::u8a(s, b), None => v8::null(s).into() }, ops::js_str(s, &url)]);
            self.emit(|| PageEvent::NavigatedWithinDocument { url: url.clone() }); return self.arrived(&o, start).await.map(Some);
        }
        self.goto(&url, o, HistMode::Go(i)).await.map(Some)
    }
    /// Run an action from 30-automation.js in the main world; then follow a navigation it caused.
    pub async fn action(self: &Rc<Self>, name: &str, args: serde_json::Value) -> Result<serde_json::Value> { crate::input::action(self, name, args).await }
    pub async fn action_in(self: &Rc<Self>, f: Rc<Frame>, name: &str, args: serde_json::Value) -> Result<serde_json::Value> {
        if matches!(name, "click" | "hover" | "mouse" | "nodeAt" | "scrollNode" | "scroll" | "check") || scroll_key(name, &args) { f.load_sheets().await } let before = self.nav.get();
        let r = f.ask(name, &args); self.proof.stop(self); let r = r?;
        tokio::task::yield_now().await;
        if self.nav.get() != before { let _ = self.wait_shown(WaitUntil::Settled, Duration::from_secs(30), None, Shown::Look).await; }
        Ok(r)
    }
    pub fn asking(&self) -> bool { self.asking.get() }
    fn asked(&self) -> impl Drop + '_ { struct A<'a>(&'a Cell<bool>); impl Drop for A<'_> { fn drop(&mut self) { self.0.set(false) } } self.asking.set(true); A(&self.asking) }
    pub async fn eval(self: &Rc<Self>, js: &str, awaiting: bool) -> Result<serde_json::Value> {
        self.eval_in(self.cur_frame(), js, awaiting).await
    }
    pub async fn eval_within(self: &Rc<Self>, js: &str, limit: Duration) -> Result<serde_json::Value> {
        let end = tokio::time::Instant::now() + limit;
        let r = tokio::time::timeout_at(end, self.eval_with(self.cur_frame(), js, true, Some(limit))).await;
        match r { Ok(Err(_)) | Err(_) if tokio::time::Instant::now() >= end => bail!("timed out after {} ms", limit.as_millis()), Ok(r) => r, Err(_) => unreachable!() }
    }
    pub async fn eval_in(self: &Rc<Self>, f: Rc<Frame>, js: &str, awaiting: bool) -> Result<serde_json::Value> { self.eval_with(f, js, awaiting, None).await }
    async fn eval_with(self: &Rc<Self>, f: Rc<Frame>, js: &str, awaiting: bool, limit: Option<Duration>) -> Result<serde_json::Value> {
        self.js_until.set(None); // asked for by the user, not by the page
        f.sheets_for(js).await; let (tx, rx) = oneshot::channel::<Result<String, String>>(); let tx = Rc::new(RefCell::new(Some(tx)));
        let asked = self.asked();
        f.js(0, |scope, _| {
            if let Some(d) = limit { self.rt.limit(d) }
            let _free = f.csp.open(true); v8::tc_scope!(let tc, scope);
            let src = v8::String::new(tc, js).unwrap(); let nm = ops::js_str(tc, "eval"); let org = v8::ScriptOrigin::new(tc, nm, 0, 0, false, 0, None, false, false, false, None);
            let mut v = v8::Script::compile(tc, src, Some(&org)).and_then(|s| s.run(tc));
            if v.is_none() && js.contains("await") && !tc.has_terminated() { tc.reset(); let w = v8::String::new(tc, &format!("(async()=>({js}\n))()")).unwrap(); v = v8::Script::compile(tc, w, None).and_then(|s| s.run(tc)); if v.is_none() { tc.reset(); let w = v8::String::new(tc, &format!("(async()=>{{{js}\n}})()")).unwrap(); v = v8::Script::compile(tc, w, None).and_then(|s| s.run(tc)); } }
            let send = |r: Result<String, String>| { if let Some(t) = tx.borrow_mut().take() { let _ = t.send(r); } };
            match v {
                None => { let m = tc.stack_trace().or_else(|| tc.exception()).map(|e| js_text::shown(tc, e)).unwrap_or_else(|| "script was stopped".into()); send(Err(m)) }
                Some(v) => match v8::Local::<v8::Promise>::try_from(v) {
                    Ok(p) if awaiting => {
                        p.mark_as_handled(); type Tx = Rc<RefCell<Option<oneshot::Sender<Result<String, String>>>>>;
                        let ext = |s: &mut v8::PinScope, t: &Tx| v8::Global::new(s, v8::External::new(s, Rc::into_raw(t.clone()) as *mut _));
                        fn done(s: &mut v8::PinScope, a: &v8::FunctionCallbackArguments, ok: bool) { let e = v8::Local::<v8::External>::try_from(a.data()).unwrap(); let t = unsafe { Rc::from_raw(e.value() as *const RefCell<Option<oneshot::Sender<Result<String, String>>>>) };
                            let v = a.get(0); let r = if ok { to_json(s, v) } else { Err(err_text(s, v)) }; if let Some(t) = t.borrow_mut().take() { let _ = t.send(r); } }
                        let (a, b) = (ext(tc, &tx), ext(tc, &tx)); let (a, b) = (v8::Local::new(tc, &a), v8::Local::new(tc, &b));
                        let f1 = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _r: v8::ReturnValue| done(s, &a, true)).data(a.into()).build(tc).unwrap();
                        let f2 = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _r: v8::ReturnValue| done(s, &a, false)).data(b.into()).build(tc).unwrap();
                        p.then2(tc, f1, f2);
                    }
                    _ => { let j = to_json(tc, v); send(j) }
                },
            }
        })?;
        drop(asked); drop(tx);
        let r = rx.await.map_err(|_| anyhow!("the page went away before the promise settled"))?.map_err(|e| anyhow!(e))?;
        Ok(serde_json::from_str(&r).unwrap_or(serde_json::Value::Null))
    }
    pub async fn remote(self: &Rc<Self>, world: u32, cmd: serde_json::Value) -> Result<serde_json::Value> {
        // hooks.remote returns JSON text or a promise of it
        let mut cmd = cmd; let (f, world, _) = frames::realm(&self.cur_frame(), world, &mut cmd)?; if let Some(t) = cmd["expression"].as_str().or(cmd["function"].as_str()) { f.sheets_for(t).await } let (tx, rx) = oneshot::channel::<String>(); let mut tx = Some(tx);
        let asked = self.asked();
        let g = f.js(world, |scope, hooks| -> Result<Option<v8::Global<v8::Promise>>> {
            let _free = f.csp.open(cmd["keepCsp"] != true); v8::tc_scope!(let tc, scope); let k = ops::key(tc, "remote");
            let g = hooks.get(tc, k).and_then(|g| v8::Local::<v8::Function>::try_from(g).ok()).ok_or_else(|| anyhow!("remote objects are not available"))?; let a = ops::js_str(tc, &cmd.to_string());
            let Some(v) = g.call(tc, hooks.into(), &[a]) else { bail!("{}", tc.exception().map(|e| js_text::shown(tc, e)).unwrap_or_else(|| "script was stopped".into())) };
            if let Ok(p) = v8::Local::<v8::Promise>::try_from(v) { p.mark_as_handled(); return Ok(Some(v8::Global::new(tc, p))) }
            let _ = tx.take().unwrap().send(result(tc, v).map_err(|e| anyhow!(e))?); Ok(None)
        })??;
        drop(asked);
        if let Some(p) = g {
            loop {
                let n = self.notify.notified(); tokio::pin!(n); n.as_mut().enable();
                if !f.alive.get() { bail!("Execution context was destroyed.") }
                // js() wakes all waiters, so polling with it would spin here and starve the timers
                if f.js_quiet(|s| v8::Local::new(s, &p).state() == v8::PromiseState::Pending) { n.await; continue }
                let r = f.js(world, |s, _| { let p = v8::Local::new(s, &p); match p.state() { v8::PromiseState::Pending => None, v8::PromiseState::Fulfilled => { let v = p.result(s); Some(result(s, v)) }, v8::PromiseState::Rejected => { let v = p.result(s); Some(Err(err_text(s, v))) } } })?;
                match r { Some(Ok(t)) => return Ok(serde_json::from_str(&t)?), Some(Err(e)) => bail!(e), None => { n.await } }
            }
        }
        Ok(serde_json::from_str(&rx.await?)?)
    }
    pub fn close(&self) { if self.closed.replace(true) { return } self.leaving.last_words(); self.js_until.set(Some(Instant::now() + crate::stop_script::LAST)); let f = self.cur_frame(); f.unload(); f.kill(); self.emit(|| PageEvent::Closed); self.notify.notify_waiters() }
}
/// The text of a result for the client.
fn result(s: &v8::PinScope, v: v8::Local<v8::Value>) -> std::result::Result<String, String> { js_text::read(s, v).map_err(|e| format!("the script ran, but its result cannot be given: {e}")) }
/// A value that JSON cannot hold (a BigInt inside, an object that holds itself) is an error, not null.
fn to_json(s: &mut v8::PinScope, v: v8::Local<v8::Value>) -> std::result::Result<String, String> { if v.is_undefined() || v.is_function() || v.is_symbol() { return Ok("null".into()) } v8::tc_scope!(let tc, s); if let Ok(b) = v8::Local::<v8::BigInt>::try_from(v) { return Ok(format!("\"{}\"", b.to_rust_string_lossy(tc))) }
    if v.is_string() { result(tc, v)?; } // before V8 makes JSON of it
    if let Some(t) = v8::json::stringify(tc, v) { return result(tc, t.into()) }
    let why = tc.exception().map(|e| js_text::shown(tc, e)).unwrap_or_default(); let why = why.lines().next().unwrap_or(""); Err(format!("the script ran, but its result cannot be given as JSON: {why}"))
}
fn err_text(s: &mut v8::PinScope, v: v8::Local<v8::Value>) -> String { if let Ok(o) = v8::Local::<v8::Object>::try_from(v) { let k = ops::key(s, "stack"); if let Some(t) = o.get(s, k) { if t.is_string() { return js_text::shown(s, t) } } } js_text::shown(s, v) }
#[derive(Clone, Copy)] pub enum HistMode { Push, Replace, Go(usize) }
fn mime_of(h: &[(String, String)]) -> String { h.iter().find(|h| h.0.eq_ignore_ascii_case("content-type")).map(|h| h.1.split(';').next().unwrap_or("").trim().to_string()).unwrap_or_default() }
pub fn glob(p: &str, s: &str) -> bool { let (p, s) = (p.as_bytes(), s.as_bytes()); let (mut i, mut j, mut star, mut m) = (0, 0, usize::MAX, 0); while j < s.len() { if i < p.len() && (p[i] == b'?' || p[i] == s[j]) && p[i] != b'*' { i += 1; j += 1 } else if i < p.len() && p[i] == b'*' { star = i; m = j; i += 1 } else if star != usize::MAX { i = star + 1; m += 1; j = m } else { return false } } while i < p.len() && p[i] == b'*' { i += 1 } i == p.len() }
pub fn data_url(u: &Url) -> Option<(String, Vec<u8>)> { use base64::Engine; let s = u.as_str().strip_prefix("data:")?; let s = s.split('#').next()?; let (m, d) = s.split_once(',')?; let raw: Vec<u8> = pct(d); let (m, b) = match m.strip_suffix(";base64") { Some(m) => (m, base64::engine::general_purpose::STANDARD.decode(raw.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect::<Vec<_>>()).ok()?), None => (m, raw) }; Some((if m.is_empty() { "text/plain".into() } else { m.to_string() }, b)) }
pub fn pct(s: &str) -> Vec<u8> { let b = s.as_bytes(); let mut o = Vec::with_capacity(b.len()); let mut i = 0; while i < b.len() { if b[i] == b'%' && i + 2 < b.len() { if let Ok(x) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) { o.push(x); i += 3; continue } } o.push(b[i]); i += 1 } o }
fn is_html(m: &str) -> bool { m.is_empty() || m.contains("html") || m.contains("xml") }
/// Does a page of this type have text? Pictures, PDFs and the like give an empty document.
pub fn readable(m: &str) -> bool { is_html(m) || m.starts_with("text/") || m.contains("json") || m.contains("javascript") }
fn wrap(m: &str, t: &str) -> String { if is_html(m) { t.to_string() } else if readable(m) { format!("<html><head></head><body><pre>{}</pre></body></html>", t.replace('&', "&amp;").replace('<', "&lt;")) } else { String::new() } }
trait Blank { fn borrow_mut_blank(&self); }
impl Blank for DocRef { fn borrow_mut_blank(&self) { let mut d = self.borrow_mut(); let h = d.create_element("html"); d.append(DOC, h); let x = d.create_element("head"); d.append(h, x); let b = d.create_element("body"); d.append(h, b); } }

impl Frame {
    fn new(page: Weak<PageInner>, url: Url, loader: u64, referrer: String) -> Rc<Frame> { Self::with_tree(page, url, loader, referrer, Default::default()) }
    pub fn with_tree(page: Weak<PageInner>, url: Url, loader: u64, referrer: String, tree: frames::Tree) -> Rc<Frame> {
        let n = Instant::now();
        Rc::new(Frame { tools: Default::default(), refused_sheets: Default::default(), broken_modules: Default::default(), lost_sheets: Default::default(), script_sheets: Default::default(), tree, dom: Rc::new(RefCell::new(Document::new())), url: RefCell::new(url), loader, started: n, page, worlds: Default::default(), state: Cell::new(State::Loading), alive: Cell::new(true), timers: Default::default(), next_timer: Cell::new(1), depth: Cell::new(0), fetches: Default::default(), sockets: Default::default(), inflight: Cell::new(0), busy: Cell::new(0), activity: Cell::new(n), loaded_at: Cell::new(None), modules: Default::default(), module_urls: Default::default(), loading: Default::default(), import_map: Default::default(), rejected: Default::default(), preload: Default::default(), done_scripts: Default::default(), idle_scripts: Default::default(), writes: Default::default(), parsing: Cell::new(false), saw: Cell::new(false), blockers: Cell::new(0), csp: Default::default(), sheets: Default::default(), foreign_sheets: Default::default(), broken: Default::default(), stopped: Default::default(), imports: Default::default(), sheet_turn: Default::default(), sheet_list: Default::default(), asked: Cell::new(false), data_free: Cell::new((u64::MAX, false)), rects: Default::default(), scrolls: Default::default(), unseen: Cell::new(0), quiet: Cell::new(0), charset: RefCell::new("UTF-8".into()), referrer: RefCell::new(referrer), workers: Default::default(), parser: Default::default(), written_script: Cell::new(None), scrolled: Cell::new(None), stirred: Cell::new(0) })
    }
    pub fn page(&self) -> Rc<PageInner> { self.page.upgrade().expect("page is gone") }
    pub fn weak_page(&self) -> Weak<PageInner> { self.page.clone() }
    pub fn blank(&self) { self.dom.borrow_mut_blank(); self.state.set(State::Loaded); self.loaded_at.set(Some(Instant::now())) }
    /// Isolated worlds with page scripts exist from the start of the document. Clients also register empty scripts, only to name a world.
    pub fn start_worlds(self: &Rc<Self>) {
        let p = self.page(); if self.scripts_off() { return }
        let mut l: Vec<u32> = p.init_scripts.borrow().iter().filter(|s| s.2 != MAIN_WORLD && has_code(&s.1)).map(|s| s.2).collect(); l.sort_unstable(); l.dedup();
        for w in l { let _ = self.js(w, |_, _| ()); }
    }
    pub fn has_world(&self, world: u32) -> bool { self.worlds.borrow().contains_key(&world) }
    pub fn contexts(&self) -> Vec<(u32, v8::Global<v8::Context>)> { self.worlds.borrow().iter().map(|(k, w)| (*k, w.ctx.clone())).collect() }
    pub fn world<'s>(&self, s: &v8::PinScope<'s, '_, ()>, world: u32) -> Option<(v8::Local<'s, v8::Context>, v8::Local<'s, v8::Object>)> { let w = self.worlds.borrow(); let w = w.get(&world)?; Some((v8::Local::new(s, &w.ctx), v8::Local::new(s, &w.hooks))) }
    pub fn poke(&self) { if let Some(p) = self.page.upgrade() { p.notify.notify_waiters() } }
    pub fn busy(self: &Rc<Self>) -> Busy { self.busy.set(self.busy.get() + 1); Busy(self.clone()) }
    pub fn origin(&self) -> String { if let Some(o) = self.child_origin() { return o } self.url.borrow().origin().ascii_serialization() }
    pub fn base_url(&self) -> Url { self.base_of(&self.dom.borrow()) }
    fn base_of(&self, d: &Document) -> Url { let u = self.owner_url(); let b = d.find_tag("base"); if b != NIL { if let Some(h) = d.attr(b, "href") { if let Ok(x) = u.join(h) { if !self.csp_no_base(&x) { return x } } } } u }
    // Only committed navigation or explicit close unloads a live document.
    fn unload(self: &Rc<Self>) {
        frames::walk(self, &mut |f| f.hook("unload", |_| vec![]));
    }
    pub fn kill(&self) {
        if !self.alive.replace(false) { return } frames::kill_children(self); crate::webmcp::frame_gone(self);
        let w = std::mem::take(&mut *self.workers.borrow_mut()); drop(w);
        for (_, t) in self.fetches.borrow_mut().drain() { t.abort() } self.sockets.borrow_mut().clear(); self.timers.borrow_mut().clear();
        self.modules.borrow_mut().clear(); self.broken_modules.borrow_mut().clear(); self.module_urls.borrow_mut().clear(); self.rejected.borrow_mut().clear();
        if let Ok(mut w) = self.worlds.try_borrow_mut() { let had = !w.is_empty(); w.clear(); if had { if let Some(p) = self.page.upgrade() { p.rt.context_gone(); } } }
        self.poke();
    }
    /// Nothing is running, loading or going to run, loops of timers aside.
    pub fn quiet(&self) -> bool { self.reached(WaitUntil::Settled).is_ok() }
    pub fn reached(&self, w: WaitUntil) -> Result<(), Option<Instant>> {
        let s = self.state.get(); let loaded = s == State::Loaded && self.busy.get() == 0; let now = Instant::now();
        let idle = |max: u32| if s != State::Loaded || self.inflight.get() > max { Err(None) } else { let t = self.activity.get().max(self.loaded_at.get().unwrap_or(now)) + Duration::from_millis(500); if now >= t { Ok(()) } else { Err(Some(t)) } };
        match w {
            WaitUntil::Commit => Ok(()), WaitUntil::DomContentLoaded => if s >= State::DomReady { Ok(()) } else { Err(None) }, WaitUntil::Load => if s == State::Loaded { Ok(()) } else { Err(None) },
            WaitUntil::NetworkIdle => idle(0), WaitUntil::NetworkAlmostIdle => idle(2),
            WaitUntil::Settled => if loaded && self.nothing_before(None) { Ok(()) } else { Err(None) },
            WaitUntil::Done => if loaded && self.nothing_before(Some(now + Duration::from_secs(3600))) { Ok(()) } else { Err(None) },
        }
    }
    /// No request is open and no timer that counts is due before `end`, or at all.
    pub fn nothing_before(&self, end: Option<Instant>) -> bool { self.inflight.get() == 0 && !self.timers.borrow().values().any(|t| t.counts() && end.is_none_or(|e| t.due < e)) }
    /// When the engine's own next work that counts is due.
    pub fn own_work(&self) -> Option<Instant> { self.timers.borrow().values().filter(|t| t.own && t.counts()).map(|t| t.due).min() }
    /// When the first one-shot timer before `end` is due, whoever set it.
    pub fn one_shot_before(&self, end: Instant) -> Option<Instant> { self.timers.borrow().values().filter(|t| !t.repeat && t.due < end).map(|t| t.due).min() }
    pub fn at_rest(&self) -> bool { self.state.get() == State::Loaded && self.busy.get() == 0 }
    /// Run `f` inside a JS world of this frame. Creates the context on first use.
    pub fn js<R>(self: &Rc<Self>, world: u32, f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, v8::Local<'s, v8::Object>) -> R) -> std::result::Result<R, JsErr> {
        let r = self.run_js(world, f);
        if let Some(p) = self.page.upgrade() { if p.rt.settle_heap() { p.out_of_memory(self); return Err(p.full_text().into()) } }
        r
    }
    fn run_js<R>(self: &Rc<Self>, world: u32, f: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>, v8::Local<'s, v8::Object>) -> R) -> std::result::Result<R, JsErr> {
        let page = self.page.upgrade().ok_or("page is closed")?;
        if !self.alive.get() { return Err(if page.full.get() { page.full_text().into() } else { "Execution context was destroyed.".into() }) } let rt = page.rt.clone();
        let mut iso = rt.isolate().ok_or("the engine is already running a script")?;
        v8::scope!(let hs, &mut *iso);
        let cur = Cur { page: page.clone(), frame: self.clone(), world }; let _g = ops::enter(&cur);
        let left = match page.js_until.get() { Some(t) => match t.checked_duration_since(Instant::now()) { Some(d) if !d.is_zero() => Some(d), _ => { self.stopped.set(true); return Err("the time for page scripts is used up".into()) } }, None => None };
        rt.arm(); rt.thread.page.store(page.id, std::sync::atomic::Ordering::Relaxed); struct D<'a>(&'a Rt); impl Drop for D<'_> { fn drop(&mut self) { self.0.disarm() } } let _d = D(&rt); if let Some(d) = left { rt.limit(d) }
        if page.leaving.asked() { if page.leaving.cut() { return Err("page is closed".into()) } rt.limit(crate::stop_script::REST) }
        if !self.worlds.borrow().contains_key(&world) { self.make_world(hs, world)? }
        let (ctx, hooks) = { let w = self.worlds.borrow(); let w = &w[&world]; (v8::Local::new(hs, &w.ctx), v8::Local::new(hs, &w.hooks)) };
        let scope = &mut v8::ContextScope::new(hs, ctx);
        let r = f(scope, hooks);
        scope.perform_microtask_checkpoint();
        let over = rt.stopped.swap(false, std::sync::atomic::Ordering::Relaxed); let held_up = rt.held_up.replace(false);
        if rt.heap_full() { scope.cancel_terminate_execution(); return Ok(r) }
        if over || scope.is_execution_terminating() { scope.cancel_terminate_execution(); if page.leaving.asked() { page.leaving.was_cut() } else if page.asking.get() {} else if !page.worker.get().is_some_and(|w| w.stopped()) { self.stopped.set(true); page.emit(|| PageEvent::Exception { text: if held_up { "Error: the script was stopped: it did not end while other tabs waited for it" } else { "Error: the script was stopped by the time limit" }.into(), stack: None, world }) } }
        while !self.rejected.borrow().is_empty() {
            let l = std::mem::take(&mut *self.rejected.borrow_mut());
            for (p, v, w) in l { let (p, v) = (v8::Local::new(scope, &p), v8::Local::new(scope, &v)); if p.has_handler() { continue }
                let Some((ctx, hooks)) = self.world(scope, w) else { continue }; let cur = Cur { page: page.clone(), frame: self.clone(), world: w }; let _g = ops::enter(&cur);
                let scope = &mut v8::ContextScope::new(scope, ctx); v8::tc_scope!(let tc, scope); let k = ops::key(tc, "unhandled"); match hooks.get(tc, k).and_then(|g| v8::Local::<v8::Function>::try_from(g).ok()) { Some(g) => { g.call(tc, hooks.into(), &[v, p.into()]); } None => { let t = err_text(tc, v); page.emit(|| PageEvent::Exception { text: format!("Uncaught (in promise) {t}"), stack: None, world: w }) } } }
        }
        if self.csp.is_some() { self.csp_scan() }
        frames::stir(self, &page, scope);
        page.notify.notify_waiters();
        Ok(r)
    }
    pub fn make_world(self: &Rc<Self>, hs: &mut v8::PinScope<'_, '_, ()>, world: u32) -> std::result::Result<(), String> {
        let page = self.page();
        // An isolated world leans on the main world for everything that belongs to the page: events, form state, scripts.
        if world != MAIN_WORLD { frames::mark(self, &page, hs); if !self.has_js() { let cur = Cur { page: page.clone(), frame: self.clone(), world: MAIN_WORLD }; let _g = ops::enter(&cur); self.make_world(hs, MAIN_WORLD)? } }
        let ctx = match page.rt.spare() { Some(c) => v8::Local::new(hs, &c), None => v8::Context::new(hs, Default::default()) }; let scope = &mut v8::ContextScope::new(hs, ctx);
        frames::register(self, &page, scope, ctx, world);
        let rl: v8::Local<v8::Object> = scope.get_context_data_from_snapshot_once(0).map_err(|e| format!("snapshot: {e:?}"))?;
        let k = ops::key(scope, "hooks"); let hooks: v8::Local<v8::Object> = rl.get(scope, k).and_then(|h| h.try_into().ok()).ok_or("snapshot has no hooks")?;
        if page.multi.get() { frames::remember(scope, ctx, hooks) }
        let v = self.viewport(); let cfg = &page.shared.cfg; let id = &page.shared.identity;
        let (n, state) = { let h = page.hist.borrow(); (h.0.len(), h.0[h.1].state.clone()) };
        let ua = page.ua().unwrap_or_else(|| page.shared.net.user_agent().to_string());
        let (zone, locale, languages) = page.placed();
        let mut env = serde_json::json!({ "url": self.url.borrow().as_str(), "referrer": *self.referrer.borrow(), "userAgent": ua, "platform": id.profile.platform, "languages": languages.as_ref().unwrap_or(&id.languages), "device": id.profile, "geolocation": id.geolocation, "width": v.width, "height": v.height, "dpr": v.device_scale_factor, "mobile": v.mobile, "media": page.media_json(), "webdriver": !cfg.stealth,
            "hardwareConcurrency": id.profile.cores, "stealthSeed": id.context_seed(page.ctx.id), "contentType": "text/html", "charset": *self.charset.borrow(), "history": { "length": n, "state": null }, "world": world, "frame": self.tree.uid, "frameOrigin": self.child_origin(), "base": self.owner_url().as_str(), "os": std::env::consts::OS, "worker": page.worker.get().map(|w| if w.module { "module" } else { "classic" }), "workerShared": page.worker.get().is_some_and(|w| w.is_shared()), "workerName": page.worker.get().map(|w| w.label.as_str()) });
        { let n = self.name(); if !n.is_empty() { env["frameName"] = n.into() } }
        if !page.emulate.borrow().is_null() { env["emulate"] = page.emulate.borrow().clone() }
        if zone.is_some() || locale.is_some() { env["zone"] = zone.into(); env["locale"] = locale.into() }
        if self.loads_elements() { env["load"] = serde_json::json!({ "image": page.loads(ResourceKind::Image), "media": page.loads(ResourceKind::Media) }) }
        let t = v8::String::new(scope, &env.to_string()).unwrap(); let e = v8::json::parse(scope, t).unwrap();
        if let (Some(b), Ok(o)) = (state, v8::Local::<v8::Object>::try_from(e)) { let k = ops::key(scope, "history"); if let Some(h) = o.get(scope, k).and_then(|h| v8::Local::<v8::Object>::try_from(h).ok()) { let k = ops::key(scope, "state"); let b = ops::u8a(scope, b); h.set(scope, k, b); } }
        let k = ops::key(scope, "timer"); let timer = hooks.get(scope, k).and_then(|g| v8::Local::<v8::Function>::try_from(g).ok()).map(|g| v8::Global::new(scope, g));
        if self.worlds.borrow().is_empty() { page.rt.context_made() }
        self.worlds.borrow_mut().insert(world, World { ctx: v8::Global::new(scope, ctx), hooks: v8::Global::new(scope, hooks), timer });
        // V8 gives every context a new global object: put it below Window.prototype again
        if world == MAIN_WORLD { self.csp_world(ctx) }
        let global = ctx.global(scope); let k = ops::key(scope, "Window");
        if let Some(w) = global.get(scope, k).and_then(|w| v8::Local::<v8::Object>::try_from(w).ok()) { let k = ops::key(scope, "prototype"); if let Some(p) = w.get(scope, k) { if global.set_prototype(scope, p) != Some(true) { return Err("cannot set the window prototype".into()) } } }
        call_hook(scope, hooks, "init", &[e], &page);
        for b in page.bindings.borrow().iter() { if b.1.is_none_or(|w| w == world) { make_binding(scope, &b.0) } }
        if page.worker.get().is_some() { if let Some(p) = call_hook(scope, hooks, "workerScope", &[], &page) { global.set_prototype(scope, p); } return Ok(()) }
        if self.tree.is_root() { page.emit(|| PageEvent::ContextCreated { world }) }
        let l: Vec<String> = page.init_scripts.borrow().iter().filter(|s| s.2 == world).map(|s| s.1.clone()).collect();
        { let _free = self.csp.open(true); for s in l { self.exec(scope, &s, "", 0, false); } }
        if world == MAIN_WORLD && self.state.get() != State::Loading { let a = ops::js_str(scope, if self.state.get() == State::Loaded { "complete" } else { "interactive" }); call_hook(scope, hooks, "readyState", &[a], &page); }
        Ok(())
    }
    /// Run one function of the action table in 30-automation.js.
    pub fn ask(self: &Rc<Self>, name: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
        let r = self.js(0, |scope, hooks| {
            v8::tc_scope!(let tc, scope); let k = ops::key(tc, "action");
            let g = hooks.get(tc, k).and_then(|g| v8::Local::<v8::Function>::try_from(g).ok()).ok_or_else(|| anyhow!("page actions are not available"))?;
            let t = v8::String::new(tc, &args.to_string()).unwrap(); let av = v8::json::parse(tc, t).unwrap(); let n = ops::js_str(tc, name);
            match g.call(tc, hooks.into(), &[n, av]) { Some(v) => { let j = v8::json::stringify(tc, v).map(|t| js_text::read(tc, t.into())).transpose().map_err(|e| anyhow!("{e}"))?.unwrap_or_default(); Ok(serde_json::from_str(&j).unwrap_or_default()) }
                None => { let m = tc.exception().map(|e| js_text::shown(tc, e)).unwrap_or_else(|| "script was stopped".into()); Err(anyhow!("{m}")) } }
        })??;
        Ok(r)
    }
    pub fn hooks<'s>(&self, scope: &v8::PinScope<'s, '_>, world: u32) -> Option<v8::Local<'s, v8::Object>> { self.worlds.borrow().get(&world).map(|w| v8::Local::new(scope, &w.hooks)) }
    pub fn has_js(&self) -> bool { self.worlds.borrow().contains_key(&0) }
    /// Call a hook if the main world exists.
    pub fn hook(self: &Rc<Self>, name: &str, args: impl for<'s, 'i> FnOnce(&mut v8::PinScope<'s, 'i>) -> Vec<v8::Local<'s, v8::Value>>) {
        if !self.has_js() || !self.alive.get() { return } let page = self.page();
        let _ = self.js(0, |s, h| { let a = args(s); call_hook(s, h, name, &a, &page); });
    }
    fn exec(self: &Rc<Self>, scope: &mut v8::PinScope, src: &str, url: &str, line: i32, foreign: bool) -> bool {
        let page = self.page(); v8::tc_scope!(let tc, scope);
        if runtime::run_classic(&page.rt, tc, src, url, line, foreign).is_some() { return true }
        if tc.has_terminated() { return false }
        if let Some(e) = tc.exception() { let e = v8::Global::new(tc, e); let e = v8::Local::new(tc, &e); tc.reset(); report(tc, e, &page, foreign) } false
    }
    pub fn rect(&self, n: NodeId) -> [f32; 4] {
        let Some(l) = crate::layout_provider() else { return [0.0; 4] }; let v = self.dom.borrow().version;
        if let Some((ver, m, _)) = &*self.rects.borrow() { if *ver == v { return m.get(&n).copied().unwrap_or([0.0; 4]) } }
        self.rects.take(); // the old boxes go before the new ones come
        let (m, one) = self.view(|w| (l.rects(w), l.moves_as_one(w))); let r = m.get(&n).copied().unwrap_or([0.0; 4]); *self.rects.borrow_mut() = Some((v, m, one)); r
    }
    /// The box of an element in the window
    pub fn window_rect(&self, n: NodeId) -> [f32; 4] {
        let r = self.rect(n); let at = self.scrolls.borrow(); if at.boxes.is_empty() && self.rects.borrow().as_ref().is_none_or(|c| c.2) { return [r[0] - at.window[0], r[1] - at.window[1], r[2], r[3]] }
        crate::layout_provider().and_then(|l| self.view(|w| l.window_rects(w, &at, n)).first().copied()).unwrap_or([-at.window[0], -at.window[1], 0.0, 0.0])
    }
    pub fn invalidate(&self) { *self.rects.borrow_mut() = None; self.dom.borrow_mut().version += 1 }
    pub fn view<R>(&self, f: impl FnOnce(&mut PageView) -> R) -> R {
        self.view_with_url(self.url.borrow().to_string(), f)
    }
    // A data URL has no relative address space. Avoid copying its entire document
    // for every computed property read during an innerText traversal.
    pub fn style_view<R>(&self, f: impl FnOnce(&mut PageView) -> R) -> R {
        let url = self.url.borrow();
        let address = if url.scheme() == "data" { "data:,".to_owned() } else { url.to_string() };
        drop(url);
        self.view_with_url(address, f)
    }
    fn view_with_url<R>(&self, url: String, f: impl FnOnce(&mut PageView) -> R) -> R {
        let mut d = self.dom.borrow_mut(); let p = self.page(); let v = d.version; let mut c = self.sheet_list.borrow_mut();
        if c.as_ref().is_none_or(|c| c.0 != v) { let mut l = vec![]; collect_sheets(&d, DOC, &self.sheets.borrow(), &mut l); let known = self.imports.borrow(); if !known.is_empty() { for (n, s) in &mut l { *s = css_imports::expanded(s, &sheet_base(&d, *n, &self.base_of(&d)), &known) } } *c = Some((v, l)) } let l = c.as_ref().map(|c| c.1.clone()).unwrap_or_default(); drop(c);
        f(&mut PageView { doc: &mut d, url, viewport: self.viewport(), scroll: if self.tree.is_root() { let w = self.scrolls.borrow().window; (w[0] as f64, w[1] as f64) } else { (0.0, 0.0) }, media: p.media.get(), stylesheets: l })
    }
    /// Sets an attribute. Data and aria attributes which no style sheet mentions keep the layout valid:
    /// analytics scripts mark every element with them between two layout reads.
    /// The next step of the version writes what was there before: no proof of an effect.
    pub fn same(&self) { self.quiet.set(self.quiet.get() + 1) }
    pub fn set_attr(&self, d: &mut Document, n: NodeId, k: &str, v: &str) {
        if self.page().proof.on() && d.attr(n, k) == Some(v) { self.same() } let v0 = d.version; d.set_attr(n, k, v);
        if !(k.starts_with("data-") || k.starts_with("aria-")) { return }
        let c = self.sheet_list.borrow(); let Some((_, l)) = c.as_ref().filter(|c| c.0 == v0) else { return };
        if self.data_free.get().0 != v0 { self.data_free.set((v0, !l.iter().any(|(_, s)| ["[data-", "[aria-", "attr("].iter().any(|k| s.contains(k))))) }
        if self.data_free.get().1 { self.unseen.set(self.unseen.get() + d.version - v0); d.version = v0 }
    }
    /// Rules changed by script: the text replaces what the element holds. For a document or shadow root these are its adopted sheets.
    pub fn set_sheet(&self, n: NodeId, t: String) { self.sheets.borrow_mut().insert(n, t.into()); self.invalidate() }
    /// Is one of these elements visible, as far as CSS says?
    fn displays(&self, l: &[NodeId]) -> bool { crate::layout_provider().is_none_or(|p| self.style_view(|v| p.hides(v, l)).contains(&false)) }
    fn has_unloaded_sheets(&self) -> bool { let links = { let d = self.dom.borrow(); let s = self.sheets.borrow(); d.descendants(DOC).any(|n| d.tag(n) == "link" && !s.contains_key(&n) && is_sheet_link(&d, n)) }; links || !self.missing_imports().is_empty() }
    /// Addresses in @import rules of the sheets that are there, and not loaded yet
    fn missing_imports(&self) -> Vec<Url> {
        let d = self.dom.borrow(); let mut l = vec![]; collect_sheets(&d, DOC, &self.sheets.borrow(), &mut l); l.retain(|x| css_imports::any(&x.1)); if l.is_empty() { return vec![] }
        let base = self.base_of(&d); let l: Vec<(Arc<str>, Url)> = l.into_iter().map(|(n, s)| { let b = sheet_base(&d, n, &base); (s, b) }).collect(); css_imports::missing(&l, &self.imports.borrow())
    }
    /// Is every style sheet of the document here? Those that did not come count as empty, as in browsers. A sheet for print
    /// whose own handler turns it on, and one in a shadow tree, are never fetched here.
    pub fn knows_styles(&self) -> bool {
        { let d = self.dom.borrow(); let s = self.sheets.borrow();
            if d.nodes.iter().enumerate().any(|(n, x)| matches!(&x.data, rl_dom::NodeData::Element { name, .. } if &*name.local == "link") && { let n = n as NodeId; is_sheet_link(&d, n) && (!s.contains_key(&n) || d.attr(n, "onload").is_some_and(|o| o.contains("media"))) && d.connected(n) }) { return false } }
        self.missing_imports().is_empty()
    }
    async fn load_imports(self: &Rc<Self>) {
        let end = Instant::now() + Duration::from_secs(10); let mut new = false;
        loop {
            let mut l = self.missing_imports(); if l.is_empty() { break } new = true;
            // what the policy forbids is not asked for and counts as empty
            if self.csp.is_some() { l.retain(|u| { let ok = self.csp_url(Use::StyleElem, u, &Trust::default(), None); if !ok { self.imports.borrow_mut().insert(u.to_string(), "".into()); } ok }) }
            let r = futures::future::join_all(l.iter().map(|u| tokio::time::timeout_at(end.into(), self.load_text(u.as_str(), "Stylesheet", None)))).await;
            let mut known = self.imports.borrow_mut(); for (u, t) in l.iter().zip(r) { known.insert(u.to_string(), match t { Ok(Ok(t)) => match integrity::sheet_refused("", &t) { Some(why) => { self.warn(&why); "".into() } None if self.is_css(&t) => t.text.into(), None => "".into() }, _ => "".into() }); }
        }
        if new { self.invalidate() }
    }
    /// Browsers hold scripts back until the style sheets before them are there. Here only scripts that measure the page wait;
    /// big libraries mention the same names without calling them, so they do not count.
    pub async fn sheets_for(self: &Rc<Self>, src: &str) { if asks_layout(src) { self.asked.set(true); self.load_sheets().await } }
    /// Ten seconds for the server. The time in which a client holds requests back does not count.
    async fn in_time<T>(&self, f: impl Future<Output = T>) -> Option<T> {
        tokio::pin!(f);
        loop { if let Ok(r) = tokio::time::timeout(Duration::from_secs(10), &mut f).await { return Some(r) } if self.page().paused.lock().unwrap().is_empty() { return None } }
    }
    /// External CSS is fetched only when somebody needs layout or pixels.
    pub async fn load_sheets(self: &Rc<Self>) {
        let base = self.base_url(); let missing = || -> Vec<(NodeId, Url, Option<rl_net::Credentials>, String)> { let d = self.dom.borrow(); let s = self.sheets.borrow(); d.descendants(DOC).filter(|&n| d.tag(n) == "link" && !s.contains_key(&n) && is_sheet_link(&d, n)).filter_map(|n| base.join(d.attr(n, "href")?).ok().map(|u| (n, u, cors_of(d.attr(n, "crossorigin")), d.attr(n, "integrity").unwrap_or("").to_string()))).take(64).collect() };
        if missing().is_empty() { return self.load_imports().await }
        // who comes second waits for the first, and does not ask the server again
        let _turn = self.sheet_turn.lock().await; let mut l = missing();
        // the policy is asked last, it may have come while this one waited
        if self.csp.is_some() { for (n, ..) in &l { self.csp_style(*n); } let s = self.sheets.borrow(); l.retain(|x| !s.contains_key(&x.0)) }
        if l.is_empty() { return self.load_imports().await }
        let r = futures::future::join_all(l.iter().map(|(_, u, c, _)| self.in_time(self.load_text(u.as_str(), "Stylesheet", *c)))).await;
        let mut news = vec![];
        for ((n, _, _, i), t) in l.iter().zip(r) {
            let why = match &t { Some(Ok(t)) => integrity::sheet_refused(i, t), _ => None };
            // `refuse` sends the error event itself
            let t = if let Some(why) = why { self.refused_sheets.borrow_mut().insert(*n); self.refuse(*n, &why); None } else {
                let came = matches!(t, Some(Ok(_))); if !came { self.lost_sheets.borrow_mut().insert(*n); } if !self.script_sheets.borrow().contains(n) { news.push((*n, came)) } t
            };
            let t: Arc<str> = match t { Some(Ok(t)) if self.is_css(&t) => { let s: Arc<str> = t.text.into(); if t.foreign { self.foreign_sheets.borrow_mut().insert(*n, s.clone()); } s } _ => "".into() };
            self.sheets.borrow_mut().insert(*n, t);
        }
        self.invalidate(); self.load_imports().await;
        // the elements that the parser made; style_changed tells the others
        if self.has_js() && self.alive.get() { for (n, came) in news { self.hook("fire", |s| vec![v8::Integer::new(s, n as i32).into(), ops::js_str(s, if came { "load" } else { "error" }), v8::Object::new(s).into()]) } }
    }
    /// Browsers use a style sheet only as text/css, or without a type. A page in quirks mode takes any type from its own origin.
    fn is_css(&self, t: &Text) -> bool { t.mime.is_empty() || t.mime.eq_ignore_ascii_case("text/css") || !t.other && self.dom.borrow().quirks == rl_dom::Quirks::Full }
    pub async fn load_text(self: &Rc<Self>, url: &str, rtype: &str, cors: Option<rl_net::Credentials>) -> std::result::Result<Text, String> {
        let pre = if rtype == "Script" { self.preload.borrow_mut().remove(&(url.to_string(), cors)) } else { None }; if let Some(rx) = pre { if let Ok(r) = rx.await { return r } }
        self.load_text_now(url, rtype, cors).await
    }
    /// A classic script that is no UTF-8 and whose server names no encoding: its element does, or else it has that of the page.
    fn script_text(&self, n: NodeId, b: &[u8]) -> String {
        let own = self.dom.borrow().attr(n, "charset").and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes()));
        own.or_else(|| encoding_rs::Encoding::for_label(self.charset.borrow().as_bytes())).unwrap_or(encoding_rs::UTF_8).decode(b).0.into_owned()
    }
    /// Without a look at the preload list: the preload task itself uses this.
    async fn load_text_now(self: &Rc<Self>, url: &str, rtype: &str, cors: Option<rl_net::Credentials>) -> std::result::Result<Text, String> {
        let u = Url::parse(url).map_err(|e| e.to_string())?;
        if u.scheme() == "data" { let (m, b) = data_url(&u).ok_or("bad data URL")?; return Ok(Text { text: String::from_utf8_lossy(&b).into_owned(), url: url.into(), mime: m, foreign: false, other: false, opaque: false, raw: None, guess: false, nosniff: false }) }
        if u.scheme() == "blob" {
            let p = self.page(); let b = self.js(0, |s, h| { let v = [ops::js_str(s, url)]; let b = call_hook(s, h, "blobBytes", &v, &p).and_then(ops::bytes)?; Some((b, call_hook(s, h, "blobType", &v, &p)?.to_rust_string_lossy(s))) })?;
            let (b, mime) = b.ok_or("this blob: URL is not known here")?;
            return Ok(Text { text: String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string(), url: url.into(), mime: mime.split(';').next().unwrap_or("").trim().into(), foreign: false, other: false, opaque: false, raw: None, guess: false, nosniff: false })
        }
        let mut r = Request::get(u); let (kind, rtype) = match rtype { "Script" => (ResourceKind::Script, "Script"), "Worker" => (ResourceKind::Worker, "Script"), _ => (ResourceKind::Stylesheet, rtype) }; r.kind = kind; r.jar = Some(self.page().ctx.jar.clone()); r.page_url = Some(self.owner_url()); r.opaque = self.is_opaque(); r.referrer = Some(self.owner_url().to_string());
        r.cors = cors.map(|credentials| rl_net::Cors { mode: rl_net::CorsMode::Cors, credentials, unsafe_headers: vec![] });
        let hops = match kind { ResourceKind::Script => self.csp_hops(Use::ScriptElem, &self.csp.trust(url)), ResourceKind::Stylesheet => self.csp_hops(Use::StyleElem, &Trust::default()), _ => None }; r.hops = hops.clone().map(|h| h as _);
        let p = self.page(); let first = r.url.clone(); let resp = match p.request(Some(self), r, rtype, self.loader).await { Ok(r) => r, Err(e) => { self.csp_hop_failed(hops, &first); return Err(e) } };
        if kind == ResourceKind::Worker { self.set_csp(csp_frame::of(&p, &resp.headers, &resp.url)) }
        if resp.status >= 400 { return Err(format!("HTTP {}", resp.status)) }
        let (hd, resp_url, cross, mime) = (resp.headers.clone(), resp.url.clone(), resp.cross_origin, resp.mime()); let b = resp.bytes().await?; let nosniff = integrity::nosniff(&hd);
        let other = matches!(resp_url.scheme(), "http" | "https") && (cross || self.is_opaque() || self.owner_url().origin() != resp_url.origin()); let foreign = other && cors.is_none() && p.shared.cfg.net.cors;
        let mut guess = false; let text = match std::str::from_utf8(&b) { Ok(s) => s.trim_start_matches('\u{feff}').to_string(), Err(_) => { let e = hd.iter().find(|h| h.0.eq_ignore_ascii_case("content-type")).and_then(|h| h.1.split("charset=").nth(1)).and_then(|c| encoding_rs::Encoding::for_label(c.trim_matches('"').as_bytes())); if e.is_none() { guess = true } e.unwrap_or(encoding_rs::UTF_8).decode(&b).0.into_owned() } }; let raw = (text.as_bytes() != &b[..]).then_some(b);
        Ok(Text { text, url: resp_url.to_string(), mime, foreign, other, opaque: other && cors.is_none(), raw, guess, nosniff })
    }
    // ---------- parsing ----------
    pub async fn stream(self: Rc<Self>, mut r: NetResp) {
        let m = r.mime(); let p = Rc::new(RefCell::new(StreamParser::new(self.dom.clone(), true)));
        if !is_html(&m) { let h = r.headers.clone(); let mut b = vec![]; loop { match r.chunk().await { Ok(Some(c)) => b.extend_from_slice(&c), Ok(None) => break, Err(e) => { self.broke_off(e); break } } } let (t, _, _) = rl_net::decoder_for(&h, &b).decode(&b); let t = wrap(&m, &t); self.feed(&p, &t).await; return self.finish(p).await }
        let mut dec: Option<encoding_rs::Decoder> = None; let mut tail = String::new();
        while let Some(b) = match r.chunk().await { Ok(b) => b, Err(e) => {
            // only the end of the packing is missing, not of the page: browsers take that as it is
            if !(e.contains("unexpected end of file") && !e.contains("connection") && tail.trim_end().to_ascii_lowercase().ends_with("</html>")) { self.broke_off(e) }
            None
        } } {
            if !self.alive.get() { return }
            let d = dec.get_or_insert_with(|| { let e = rl_net::decoder_for(&r.headers, &b); *self.charset.borrow_mut() = e.name().into(); e.new_decoder() });
            let mut s = String::with_capacity(d.max_utf8_buffer_length(b.len()).unwrap_or(b.len() * 3)); let _ = d.decode_to_string(&b, &mut s, false);
            let last = |s: &str| { let mut i = s.len().saturating_sub(64); while !s.is_char_boundary(i) { i += 1 } i }; tail.push_str(&s[last(&s)..]); tail.drain(..last(&tail));
            self.scan(&s); self.feed(&p, &s).await;
        }
        drop(r); self.finish(p).await
    }
    /// The document ended too early. What came of it stays, and everybody who reads it is told.
    fn broke_off(&self, e: String) {
        if !self.alive.get() { return }
        match self.holder() {
            Some((p, n)) => frames::trouble(&p, n, self.url.borrow().as_str(), format!("only a part of it came: {e}")),
            // Half a page because of our own limit is an error, not a short page
            None if e.contains("bytes)") => *self.page().nav_error.borrow_mut() = Some(e),
            None => *self.broken.borrow_mut() = Some(if e.contains("ERR_TIMED_OUT") { format!("the page is still loading, only a part of it came: {e}") } else { format!("the page is incomplete, its answer broke off or is damaged: {e}") }),
        }
    }
    /// Start fetching scripts before the parser reaches them.
    fn scan(self: &Rc<Self>, s: &str) {
        let b = s.as_bytes(); let mut i = 0; let mut first = true; let mut base = None;
        while let Some(k) = find(&b[i..], b"<script") { i += k + 7; let e = find(&b[i..], b">").map(|e| i + e).unwrap_or(b.len()); let tag = &s[i..e]; i = e; if first { first = false; base = Some(self.url.borrow().clone()); if self.csp_ahead(s) { return } }
            let Some(src) = attr_in(tag, "src") else { continue }; if tag.contains("nomodule") { continue }
            if let Ok(u) = base.as_ref().unwrap().join(&src.replace("&amp;", "&")) { if !matches!(u.scheme(), "http" | "https") || self.csp.is_some() && !self.csp_preload(&u, attr_in(tag, "nonce").filter(|_| find(tag.as_bytes(), b"<script").is_none()).unwrap_or(""), attr_in(tag, "integrity").unwrap_or("")) { continue } let cors = cors_of(attr_in(tag, "crossorigin").or(tag.contains("crossorigin").then_some(""))).or_else(|| attr_in(tag, "type").is_some_and(|t| t.trim().eq_ignore_ascii_case("module")).then_some(rl_net::Credentials::SameOrigin)); let u = (u.to_string(), cors); if self.preload.borrow().contains_key(&u) { continue }
                let f = self.clone(); let u2 = u.clone(); let (tx, rx) = oneshot::channel(); tokio::task::spawn_local(async move { let r = f.load_text_now(&u2.0, "Script", u2.1).await; let _ = tx.send(r); }); self.preload.borrow_mut().insert(u, rx); } }
    }
    pub async fn feed(self: &Rc<Self>, p: &Rc<RefCell<StreamParser>>, s: &str) { self.parsing.set(true); if find(s.as_bytes(), b"<iframe").is_some() { self.tree.saw_tag.set(true) } let st = p.borrow_mut().feed(s); self.drive(p, st).await; self.after_chunk() }
    async fn drive(self: &Rc<Self>, p: &Rc<RefCell<StreamParser>>, mut st: Step) {
        while let Step::Script(id) = st {
            self.after_chunk(); let mut next = Some(id); let mut nested = false;
            loop {
                if let Some(n) = next {
                    *self.parser.borrow_mut() = Some(p.clone()); self.parser_script(n).await; *self.parser.borrow_mut() = None; if !self.alive.get() { return }
                    if std::mem::replace(&mut nested, true) && self.written_script.get().is_none() { p.borrow_mut().resume_insert() }
                } else { let w = std::mem::take(&mut *self.writes.borrow_mut()); if w.is_empty() { break } let mut p = p.borrow_mut(); p.insert(&w); p.end_insert(); }
                next = self.written_script.take().or_else(|| p.borrow_mut().take_script());
            }
            st = p.borrow_mut().resume()
        }
    }
    pub fn is_parsing(&self) -> bool { self.parsing.get() }
    fn after_chunk(self: &Rc<Self>) { self.csp_look(None); if self.tree.saw_tag.get() { frames::scan(self) } if self.has_js() { self.hook("parserInserted", |_| vec![]) } }
    pub async fn finish(self: &Rc<Self>, p: Rc<RefCell<StreamParser>>) {
        let st = p.borrow_mut().finish(); self.drive(&p, st).await; self.parsing.set(false); if !self.alive.get() { return } self.csp_look(None);
        let handlers = !self.has_js() && { let d = self.dom.borrow(); d.nodes.iter().any(|n| matches!(&n.data, NodeData::Element { attrs, .. } if attrs.iter().any(|a| a.name.local.starts_with("on")))) };
        if handlers { let _ = self.js(0, |_, _| ()); }
        frames::scan(self); self.set_state(State::Interactive);
        let list: Vec<NodeId> = { let d = self.dom.borrow(); let done = self.done_scripts.borrow(); if self.has_js() || !done.is_empty() || self.saw.get() { d.descendants(DOC).filter(|&n| d.tag(n) == "script" && !done.contains(&n)).collect() } else { vec![] } };
        for n in list { let k = self.kind(n); if matches!(k, Kind::Defer(_) | Kind::Module(_) | Kind::InlineModule) { self.done_scripts.borrow_mut().insert(n); if self.csp_kind(n, &k, true) { self.run_script(n, k).await } if !self.alive.get() { return } } }
        self.set_state(State::DomReady); let pg = self.page(); if self.tree.is_root() { pg.emit(|| PageEvent::DomContentLoaded) } else { frames::tell(self, FrameStep::DomContentLoaded) } pg.notify.notify_waiters();
        // Clients that catch requests expect to see the style sheets too; otherwise they load on first use.
        if pg.intercept.borrow().is_some() || pg.loads(ResourceKind::Stylesheet) { self.asked.set(true); self.load_sheets().await }
        if self.loads_elements() && !self.scripts_off() { let _ = self.js(0, |_, _| ()); self.hook("loadElements", |_| vec![]) }
        while self.blockers.get() > 0 { let n = pg.notify.notified(); tokio::pin!(n); n.as_mut().enable(); if self.blockers.get() == 0 || !self.alive.get() { break } n.await }
        if !self.alive.get() { return }
        self.set_state(State::Loaded); self.loaded_at.set(Some(Instant::now())); self.activity.set(Instant::now()); if self.tree.is_root() { pg.emit(|| PageEvent::Load) } else { frames::tell(self, FrameStep::Load) } pg.notify.notify_waiters();
    }
    /// Images or media are requested for every element (--load-resources).
    fn loads_elements(&self) -> bool { let p = self.page(); p.loads(ResourceKind::Image) || p.loads(ResourceKind::Media) }
    fn set_state(self: &Rc<Self>, s: State) {
        self.state.set(s);
        match s { State::Interactive => self.hook("readyState", |c| vec![ops::js_str(c, "interactive")]), State::DomReady => self.hook("domContentLoaded", |_| vec![]), State::Loaded => { self.hook("readyState", |c| vec![ops::js_str(c, "complete")]); self.hook("load", |_| vec![]) } _ => {} }
    }
    // ---------- scripts ----------
    fn kind(&self, n: NodeId) -> Kind {
        if self.scripts_off() { return Kind::None }
        let d = self.dom.borrow(); let ty = d.attr(n, "type").or(d.attr(n, "language").filter(|_| d.attr(n, "type").is_none())).unwrap_or("").trim().to_ascii_lowercase();
        let module = ty == "module"; let js = ty.is_empty() || ty.ends_with("javascript") || ty.ends_with("ecmascript") || ty.starts_with("javascript1");
        if ty == "importmap" { return Kind::ImportMap } if !module && (!js || d.attr(n, "nomodule").is_some()) { return Kind::None }
        let asy = d.attr(n, "async").is_some(); let src = d.attr(n, "src").map(|s| s.trim().to_string()); drop(d);
        match src { Some(s) => { let Ok(u) = self.base_url().join(&s) else { return Kind::None }; let u = u.to_string(); if module { if asy { Kind::AsyncModule(u) } else { Kind::Module(u) } } else if asy { Kind::Async(u) } else if self.dom.borrow().attr(n, "defer").is_some() { Kind::Defer(u) } else { Kind::Block(u) } } None if module => Kind::InlineModule, None => Kind::Inline }
    }
    /// In a <template> a script does not run; it does when script moves it into the page.
    fn sleeps(&self, n: NodeId) -> bool { let s = !self.dom.borrow().connected(n); if s { self.idle_scripts.borrow_mut().push(n) } s }
    async fn parser_script(self: &Rc<Self>, n: NodeId) {
        if self.done_scripts.borrow().contains(&n) || self.sleeps(n) { return }
        self.saw.set(true); let k = self.kind(n); if !matches!(k, Kind::Defer(_) | Kind::Module(_) | Kind::InlineModule) && !self.csp_kind(n, &k, true) { self.done_scripts.borrow_mut().insert(n); return }
        match k { Kind::None | Kind::Defer(_) | Kind::Module(_) | Kind::InlineModule => {} k @ (Kind::Async(_) | Kind::AsyncModule(_)) => { self.done_scripts.borrow_mut().insert(n); self.spawn_script(n, k) } k => { self.done_scripts.borrow_mut().insert(n); self.run_script(n, k).await } }
    }
    /// Does the policy of the page let this script run?
    fn csp_kind(self: &Rc<Self>, n: NodeId, k: &Kind, parser: bool) -> bool {
        if !self.csp.is_some() { return true }
        match k { Kind::None => true, Kind::Inline | Kind::InlineModule | Kind::ImportMap => self.csp_script(n, None, parser), Kind::Block(u) | Kind::Defer(u) | Kind::Async(u) | Kind::Module(u) | Kind::AsyncModule(u) => self.csp_script(n, Some(u), parser) }
    }
    fn spawn_script(self: &Rc<Self>, n: NodeId, k: Kind) { let f = self.clone(); let b = self.busy(); f.blockers.set(f.blockers.get() + 1); tokio::task::spawn_local(async move { let _b = b; f.run_script(n, k).await; f.blockers.set(f.blockers.get() - 1); f.poke() }); }
    async fn run_script(self: &Rc<Self>, n: NodeId, k: Kind) {
        // Use the time in which the script file is on its way to set up V8 for this page.
        if !self.has_js() && matches!(k, Kind::Block(_) | Kind::Defer(_) | Kind::Module(_)) { tokio::task::yield_now().await; let _ = self.js(0, |_, _| ()); if !self.alive.get() { return } }
        let ok = match k {
            Kind::None => return,
            Kind::ImportMap => { let t = self.dom.borrow().text_content(n); *self.import_map.borrow_mut() = ImportMap::parse(&t, &self.base_url()); return }
            Kind::Inline => { let t = self.dom.borrow().text_content(n); self.sheets_for(&t).await; let u = self.url.borrow().to_string(); self.classic(n, &t, &u, false); return }
            Kind::Block(u) | Kind::Defer(u) | Kind::Async(u) => match { let (c, i) = { let d = self.dom.borrow(); (cors_of(d.attr(n, "crossorigin")), d.attr(n, "integrity").unwrap_or("").to_string()) }; self.load_text(&u, "Script", c).await.map(|t| (integrity::script_refused(&i, &t), t)) } {
                Ok((Some(why), _)) => { self.refuse(n, &why); return }
                Ok((None, mut t)) => { if let Some(b) = t.raw.take().filter(|_| t.guess) { t.text = self.script_text(n, &b) } self.sheets_for(&t.text).await; if !self.alive.get() { return } self.classic(n, &t.text, &t.url, t.foreign); Ok(()) } Err(e) => Err(format!("{u}: {e}")) },
            Kind::Module(u) | Kind::AsyncModule(u) => match Url::parse(&u) { Ok(x) => { let c = module_cors(self.dom.borrow().attr(n, "crossorigin")); self.module(&u, &x, None, c).await.map(|_| ()) }, Err(e) => Err(e.to_string()) },
            Kind::InlineModule => { let t = self.dom.borrow().text_content(n); self.sheets_for(&t).await; let b = self.base_url(); let c = module_cors(self.dom.borrow().attr(n, "crossorigin")); let r = self.module(&format!("inline:{n}"), &b, Some(t), c).await; if let Err(e) = r { if !self.alive.get() { return } self.complain(&e); self.hook("fire", |s| { let o = v8::Object::new(s); vec![v8::Integer::new(s, n as i32).into(), ops::js_str(s, "error"), o.into()] }) } return }
        };
        if !self.alive.get() { return }
        let ty = if ok.is_ok() { "load" } else { "error" }; if let Err(e) = ok { self.complain(&e) }
        self.hook("fire", |s| { let o = v8::Object::new(s); vec![v8::Integer::new(s, n as i32).into(), ops::js_str(s, ty), o.into()] });
    }
    /// A file came and is not used: told in the console and to its element.
    fn refuse(self: &Rc<Self>, n: NodeId, why: &str) { if !self.alive.get() { return } self.warn(why); self.csp_error(n) }
    fn warn(&self, why: &str) { self.page().emit(|| PageEvent::Console { level: "error".into(), text: why.into(), args: vec![], world: MAIN_WORLD }) }
    pub fn complain(&self, e: &str) { self.page().emit(|| PageEvent::Exception { text: e.into(), stack: None, world: MAIN_WORLD }) }
    pub fn classic(self: &Rc<Self>, n: NodeId, t: &str, url: &str, foreign: bool) { let p = self.page(); let _ = self.js(0, |s, h| { let i = v8::Integer::new(s, n as i32).into(); call_hook(s, h, "currentScript", &[i], &p); self.exec(s, t, url, 0, foreign); let i = v8::Integer::new(s, -1).into(); call_hook(s, h, "currentScript", &[i], &p); }); }
    /// Loads and starts a module. The error is for the script element; one in the code goes to the page. The promise that comes back settles
    /// when the last top-level await is done: nobody but a worker waits for that.
    pub async fn module(self: &Rc<Self>, key: &str, base: &Url, src: Option<String>, cred: rl_net::Credentials) -> std::result::Result<Option<v8::Global<v8::Promise>>, String> {
        let page = self.page();
        match modules::load_graph(self, MAIN_WORLD, key, base, src, cred).await {
            Ok(()) => {} Err(modules::Fail::Load(e)) => return Err(e),
            Err(modules::Fail::Threw(b)) => { if self.alive.get() { self.hook("error", |s| vec![v8::Local::new(s, &b.value), v8::Boolean::new(s, false).into(), ops::js_str(s, &b.url), v8::Integer::new(s, b.line).into(), v8::Integer::new(s, b.column).into()]) } return Ok(None) }
        }
        self.js(0, |s, _| {
            page.rt.limit(page.shared.cfg.module_budget); v8::tc_scope!(let tc, s);
            let Some((p, _)) = modules::evaluate(self, MAIN_WORLD, tc, key) else { if let Some(e) = tc.exception() { let e = v8::Global::new(tc, e); let e = v8::Local::new(tc, &e); tc.reset(); report(tc, e, &page, false) } return None };
            // what the module throws, now or after an await, is an error of the page and no forgotten promise
            let p = v8::Local::<v8::Promise>::try_from(p).ok()?; let f = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| { let Some(c) = ops::cur() else { return }; let own = frames::own(s, c); let c = own.as_ref().unwrap_or(c); let _g = ops::enter(c); report(s, a.get(0), &c.page, false) }).build(tc)?;
            p.catch(tc, f); Some(v8::Global::new(tc, p))
        }).map_err(String::from)
    }
    pub async fn module_done(self: &Rc<Self>, p: v8::Global<v8::Promise>) {
        let page = self.page();
        loop { let n = page.notify.notified(); tokio::pin!(n); n.as_mut().enable(); if !self.alive.get() { return }
            let pending = self.js_quiet(|s| v8::Local::new(s, &p).state() == v8::PromiseState::Pending); if !pending { return } n.await }
    }
    /// Peek at V8 state without running script or waking waiters.
    fn js_quiet<R>(&self, f: impl for<'s> FnOnce(&mut v8::PinScope<'s, '_, ()>) -> R) -> R { let p = self.page(); let mut i = p.rt.isolate().expect("no script is running"); v8::scope!(let hs, &mut *i); f(hs) }
    /// document.write. Inline scripts in the text run before this returns; one with a `src` holds back what follows it.
    pub fn doc_write(self: &Rc<Self>, scope: &mut v8::PinScope, world: u32, h: &str) {
        let p = self.parser.borrow().clone(); let Some(p) = p.filter(|_| world == 0) else { return self.doc_write_late(h) };
        if self.written_script.get().is_some() { self.writes.borrow_mut().push_str(h); return }
        p.borrow_mut().insert(h); self.run_written(&p, scope); p.borrow_mut().end_insert()
    }
    /// The scripts in written text, each before the text behind it is parsed.
    fn run_written(self: &Rc<Self>, p: &Rc<RefCell<StreamParser>>, scope: &mut v8::PinScope) {
        loop {
            let n = p.borrow_mut().take_script(); let Some(n) = n else { return };
            if !self.sleeps(n) && self.done_scripts.borrow_mut().insert(n) {
                let k = self.kind(n); let later = matches!(k, Kind::Block(_) | Kind::ImportMap | Kind::Defer(_) | Kind::Module(_) | Kind::InlineModule); // asked when their turn comes
                if later || self.csp_kind(n, &k, true) { match k {
                    Kind::Inline => { let t = self.dom.borrow().text_content(n); let u = self.url.borrow().to_string(); self.exec(scope, &t, &u, 0, false); }
                    Kind::Async(u) => self.spawn_script(n, Kind::Async(u)), Kind::AsyncModule(u) => self.spawn_script(n, Kind::AsyncModule(u)),
                    Kind::Block(_) | Kind::ImportMap => { self.done_scripts.borrow_mut().remove(&n); self.written_script.set(Some(n)); return }
                    _ => { self.done_scripts.borrow_mut().remove(&n); self.saw.set(true) }
                } }
            }
            if self.written_script.get().is_some() { return }
            p.borrow_mut().resume_insert();
        }
    }
    fn doc_write_late(self: &Rc<Self>, h: &str) { if self.parsing.get() { self.writes.borrow_mut().push_str(h) } else { let b = self.dom.borrow().find_tag("body"); if b != NIL { let f = rl_dom::parse_fragment(&self.dom, b, h); self.dom.borrow_mut().insert(b, f, NIL) } } }
    // ---------- timers ----------
    pub fn start_timer(self: &Rc<Self>, world: u32, ms: f64, repeat: bool, own: bool, idle: bool) -> u32 {
        let id = self.next_timer.get(); self.next_timer.set(id + 1); let depth = self.depth.get() + 1; let ms = if ms.is_finite() { ms.clamp(0.0, 2147483647.0) } else { 0.0 }; let ms = if repeat { ms.max(1.0) } else { ms }; /* nested timers are clamped by the page side */ let d = Duration::from_micros((ms * 1000.0) as u64);
        let due = Instant::now() + d; let act = self.page().proof.tag(); if act != 0 && !own && !idle { self.page().proof.note(|s| s.timer()) } self.timers.borrow_mut().insert(id, Timer { due, repeat, depth, own, idle, act }); let weak = Rc::downgrade(self);
        tokio::task::spawn_local(async move { let mut due = due; loop {
            if d.is_zero() { tokio::task::yield_now().await } else { tokio::time::sleep_until(due.into()).await }
            let Some(f) = weak.upgrade() else { return }; // a sleeping timer must not keep a closed page in memory
            // Several timers can wake in the same tick; the one that is due first (then the older one) runs first.
            while f.alive.get() && f.timers.borrow().contains_key(&id) && f.timers.borrow().iter().any(|(k, t)| (t.due, *k) < (due, id)) { tokio::task::yield_now().await }
            if !f.alive.get() || f.page.strong_count() == 0 { return }
            { let mut t = f.timers.borrow_mut(); if !t.contains_key(&id) { return } if !repeat { t.remove(&id); } }
            f.depth.set(depth); let g = f.worlds.borrow().get(&world).and_then(|w| w.timer.clone());
            if let Some(g) = g { let p = f.page(); let q = p.clone(); let _ = q.proof.run(&q, act, || f.js(world, |s, h| { v8::tc_scope!(let tc, s); let g = v8::Local::new(tc, &g); let a = v8::Integer::new(tc, id as i32).into(); g.call(tc, h.into(), &[a]); if let Some(e) = tc.exception() { if !tc.has_terminated() { let e = v8::Global::new(tc, e); let e = v8::Local::new(tc, &e); tc.reset(); report(tc, e, &p, false) } } })); }
            f.depth.set(0); f.poke(); if !repeat { return } due = Instant::now() + d; if let Some(t) = f.timers.borrow_mut().get_mut(&id) { t.due = due }
        } }); id
    }
    /// When the next timer of an action is due
    pub fn next_of(&self, act: u32) -> Option<Instant> { self.timers.borrow().values().filter(|t| t.act == act).map(|t| t.due).min() }

}

/// Keys that move a box or the page: where they go depends on the style sheets.
fn scroll_key(name: &str, a: &serde_json::Value) -> bool { matches!(name, "press" | "keyEvent") && a[1].as_str().is_some_and(|k| matches!(k, " " | "PageUp" | "PageDown" | "Home" | "End") || k.starts_with("Arrow")) }
/// False for scripts that hold nothing but blank lines and `//` comments.
fn has_code(s: &str) -> bool { s.lines().any(|l| { let l = l.trim(); !l.is_empty() && !l.starts_with("//") }) }
#[cfg(test)]
mod tests {
    use super::has_code;
    #[test]
    fn scripts_without_code() {
        assert!(!has_code("") && !has_code("\n//# sourceURL=pptr:internal\n  // note\n"));
        assert!(has_code("// a\nwindow.x = 1") && has_code("/* a */"));
    }
}

enum Kind { None, Inline, InlineModule, ImportMap, Block(String), Defer(String), Async(String), Module(String), AsyncModule(String) }
pub fn find(h: &[u8], n: &[u8]) -> Option<usize> { if h.len() < n.len() { return None } let f = n[0]; let mut i = 0; while i + n.len() <= h.len() { if h[i] == f && h[i..i + n.len()].eq_ignore_ascii_case(n) { return Some(i) } i += 1 } None }
/// Modules always ask for permission to read files of other origins.
fn module_cors(v: Option<&str>) -> rl_net::Credentials { cors_of(v).unwrap_or(rl_net::Credentials::SameOrigin) }
/// How the `crossorigin` attribute of an element asks for its file
fn cors_of(v: Option<&str>) -> Option<rl_net::Credentials> { v.map(|v| if v.trim().eq_ignore_ascii_case("use-credentials") { rl_net::Credentials::Include } else { rl_net::Credentials::SameOrigin }) }
fn attr_in<'a>(tag: &'a str, name: &str) -> Option<&'a str> { let b = tag.as_bytes(); let mut i = 0; while let Some(k) = find(&b[i..], name.as_bytes()) { let s = i + k; let e = s + name.len(); i = e; if s > 0 && !b[s - 1].is_ascii_whitespace() && b[s - 1] != b'"' && b[s - 1] != b'\'' { continue } let r = tag[e..].trim_start(); let Some(r) = r.strip_prefix('=') else { continue }; let r = r.trim_start(); return Some(match r.as_bytes().first()? { q @ (b'"' | b'\'') => r[1..].split(*q as char).next()?, _ => r.split(|c: char| c.is_ascii_whitespace()).next()? }.trim()) } None }
pub fn call_hook<'s>(s: &mut v8::PinScope<'s, '_>, hooks: v8::Local<'s, v8::Object>, name: &str, args: &[v8::Local<'s, v8::Value>], page: &Rc<PageInner>) -> Option<v8::Local<'s, v8::Value>> {
    v8::tc_scope!(let tc, s); let k = ops::key(tc, name); let g = v8::Local::<v8::Function>::try_from(hooks.get(tc, k)?).ok()?;
    let r = g.call(tc, hooks.into(), args); if r.is_none() && !tc.has_terminated() { if let Some(e) = tc.exception() { let t = err_text(tc, e); page.emit(|| PageEvent::Exception { text: format!("{name}: {t}"), stack: None, world: ops::cur().map_or(MAIN_WORLD, |c| c.world) }) } } r
}
/// Uncaught error: window.onerror through hooks.error when present, and an event for the driver.
fn report(s: &mut v8::PinScope, e: v8::Local<v8::Value>, page: &Rc<PageInner>, foreign: bool) {
    let t = err_text(s, e); let Some(c) = ops::cur() else { return };
    let h = c.frame.worlds.borrow().get(&c.world).map(|w| w.hooks.clone());
    if let Some(h) = h { let h = v8::Local::new(s, &h); let k = ops::key(s, "error"); if let Some(g) = h.get(s, k).and_then(|g| v8::Local::<v8::Function>::try_from(g).ok()) { v8::tc_scope!(let tc, s); let e = v8::Local::new(tc, e); let b = v8::Boolean::new(tc, foreign).into(); if g.call(tc, h.into(), &[e, b]).is_some() { return } } }
    page.emit(|| PageEvent::Exception { text: t.lines().next().unwrap_or("").into(), stack: Some(t.clone()), world: c.world });
}
fn make_binding(s: &mut v8::PinScope, name: &str) {
    let d = ops::js_str(s, name);
    let f = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, _rv: v8::ReturnValue| { let Some(c) = ops::cur() else { return }; let n = a.data().to_rust_string_lossy(s); let p = match js_text::read(s, a.get(0)) { Ok(p) => p, Err(e) => return ops::throw(s, "RangeError", &e.to_string()) }; let world = frames::own(s, c).map_or(c.world, |o| o.world); if !c.page.bindings.borrow().iter().any(|b| b.0 == n && b.1.is_none_or(|w| w == world)) { return } c.page.emit(|| PageEvent::BindingCalled { name: n, payload: p, world }) }).data(d).build(s);
    if let Some(f) = f { let g = s.get_current_context().global(s); g.set(s, d, f.into()); }
}
impl Frame { pub fn add_binding(self: &Rc<Self>, name: &str, world: Option<u32>) { let l: Vec<u32> = self.worlds.borrow().keys().copied().filter(|w| world.is_none_or(|x| x == *w)).collect(); for w in l { let _ = self.js(w, |s, _| make_binding(s, name)); } } }

pub fn js_fetch(c: &Cur, a: FetchArgs) {
    c.page.proof.note(|s| s.asked(&a.method, &a.url));
    let (page, frame, world) = (c.page.clone(), c.frame.clone(), c.world); let id = a.req; let beacon = a.kind == "beacon";
    let f2 = frame.clone(); let loader = frame.loader; let busy = frame.busy();
    let hold = (matches!(a.kind.as_str(), "image" | "media") && frame.loads_elements() && frame.state.get() != State::Loaded).then(|| frames::Hold::new(&frame));
    let h = tokio::task::spawn_local(async move {
        let (_busy, _hold) = (busy, hold);
        let fail = |e: String| { let _ = frame.js(world, |s, h| { let v = [v8::Integer::new(s, id).into(), ops::js_str(s, &e)]; call_hook(s, h, "fail", &v, &page); }); };
        let u = match frame.base_url().join(&a.url) { Ok(u) => u, Err(e) => { fail(e.to_string()); return } };
        let kind = match a.kind.as_str() { "image" => Use::Img, "media" => Use::Media, _ => Use::Connect }; if world == MAIN_WORLD && !frame.csp_url(kind, &u, &Trust::default(), None) { fail("net::ERR_BLOCKED_BY_CSP".into()); frame.fetches.borrow_mut().remove(&(world, id)); return }
        let here = frame.owner_url(); let hide = page.shared.cfg.net.cors;
        let mut r = Request::get(u.clone()); r.method = a.method; r.headers = a.headers; r.body = a.body.map(Into::into); r.kind = match a.kind.as_str() { "xhr" => ResourceKind::Xhr, "beacon" => ResourceKind::Ping, "image" => ResourceKind::Image, "media" => ResourceKind::Media, _ => ResourceKind::Fetch }; r.page_url = Some(here.clone()); r.opaque = frame.is_opaque(); r.referrer = Some(here.to_string());
        r.redirect = match a.redirect.as_str() { "manual" => RedirectMode::Manual, "error" => RedirectMode::Error, _ => RedirectMode::Follow };
        let credentials = match a.credentials.as_str() { "include" => rl_net::Credentials::Include, "omit" => rl_net::Credentials::Omit, _ => rl_net::Credentials::SameOrigin };
        let mode = match a.mode.split('+').next() { _ if beacon => rl_net::CorsMode::NoCors, Some("no-cors") => rl_net::CorsMode::NoCors, Some("same-origin") => rl_net::CorsMode::SameOrigin, _ => rl_net::CorsMode::Cors };
        let mut unsafe_headers = rl_net::unsafe_headers(&r.headers);
        if a.mode.ends_with("+own") { unsafe_headers.retain(|h| !matches!(h.as_str(), "cache-control" | "pragma" | "last-event-id")) } // set by the browser, not by the script
        r.jar = Some(page.ctx.jar.clone()); r.cors = Some(rl_net::Cors { mode, credentials, unsafe_headers }); let hops = if world == MAIN_WORLD { frame.csp_hops(kind, &Trust::default()) } else { None }; r.hops = hops.clone().map(|h| h as _);
        let mut resp = match page.request(Some(&frame), r, match a.kind.as_str() { "xhr" => "XHR", "image" => "Image", "media" => "Media", _ => "Fetch" }, loader).await { Ok(r) => r, Err(e) => { frame.csp_hop_failed(hops, &u); fail(e); frame.fetches.borrow_mut().remove(&(world, id)); return } };
        if beacon { while let Ok(Some(_)) = resp.chunk().await {} return }
        // small bodies arrive whole: head, body and end go to JS in one entry
        let first = if resp.first.is_some() { resp.chunk().await.ok().flatten() } else { None }; let whole = resp.rx.is_none(); if whole { let _ = resp.chunk().await; frame.fetches.borrow_mut().remove(&(world, id)); }
        let r = frame.js(world, |s, h| {
            let i: v8::Local<v8::Value> = v8::Integer::new(s, id).into(); let mut l = Vec::with_capacity(resp.headers.len() * 2); let cross = resp.cross_origin || (here.origin() != resp.url.origin() && resp.url.scheme() != "data"); let seen: Vec<&(String, String)> = if hide && cross { rl_net::exposed(&resp.headers, credentials == rl_net::Credentials::Include).collect() } else { resp.headers.iter().collect() }; for (k, v) in seen { if !k.eq_ignore_ascii_case("set-cookie") { l.push(k.as_str()); l.push(v.as_str()) } }
            let v = [i, v8::Integer::new(s, resp.status as i32).into(), ops::js_str(s, &resp.status_text), ops::js_str(s, resp.url.as_str()), ops::str_list(s, &l), v8::Boolean::new(s, resp.cross_origin).into()]; call_hook(s, h, "response", &v, &page);
            if let Some(b) = first { let b = ops::u8a(s, b.to_vec()); call_hook(s, h, "chunk", &[i, b], &page); } if whole { call_hook(s, h, "done", &[i], &page); }
        });
        if whole || r.is_err() { return }
        loop { match resp.chunk().await {
            Ok(Some(b)) => { let _ = frame.js(world, |s, h| { let v = [v8::Integer::new(s, id).into(), ops::u8a(s, b.to_vec())]; call_hook(s, h, "chunk", &v, &page); }); }
            Ok(None) => { let _ = frame.js(world, |s, h| { let v = [v8::Integer::new(s, id).into()]; call_hook(s, h, "done", &v, &page); }); break } Err(e) => { fail(e); break } } }
        frame.fetches.borrow_mut().remove(&(world, id));
    });
    if !beacon { f2.fetches.borrow_mut().insert((world, id), h.abort_handle()); }
}
pub fn ws_open(c: &Cur, id: i32, url: String, protocols: Vec<String>) {
    c.page.proof.note(|s| s.asked("websocket", &url));
    let (page, frame, world) = (c.page.clone(), c.frame.clone(), c.world); let (tx, mut rx) = mpsc::unbounded_channel::<WsOut>(); frame.sockets.borrow_mut().insert((world, id), tx);
    let origin = frame.origin(); let jar = page.ctx.jar.clone(); let net = page.shared.net.clone(); let io = page.shared.io.clone(); let lang = page.accept_language(); let proxy = page.ctx.opts.proxy.clone();
    tokio::task::spawn_local(async move {
        let say = |kind: &str, data: Option<rl_net::WsMessage>, text: &str, code: i32| { let _ = frame.js(world, |s, h| { let d = match data { Some(rl_net::WsMessage::Text(t)) => ops::js_str(s, &t), Some(rl_net::WsMessage::Binary(b)) => ops::u8a(s, b.to_vec()), _ => ops::js_str(s, text) }; let v = [v8::Integer::new(s, id).into(), ops::js_str(s, kind), d, v8::Integer::new(s, code).into()]; call_hook(s, h, "ws", &v, &page); }); };
        if world == MAIN_WORLD && Url::parse(&url).is_ok_and(|u| !frame.csp_url(Use::Connect, &u, &Trust::default(), None)) { say("refused", None, "", 0); frame.sockets.borrow_mut().remove(&(world, id)); return }
        let conn = io.spawn(async move { let u = Url::parse(&url).map_err(|e| e.to_string())?; net.ws_connect(&u, &protocols, Some(&origin), Some(jar), lang.as_deref(), proxy.as_deref()).await.map_err(|e| e.to_string()) }).await;
        let (wtx, mut wrx) = match conn { Ok(Ok(w)) => w, Ok(Err(e)) => { say("error", None, &e, 0); say("close", None, "", 1006); return } Err(_) => return };
        loop { tokio::select! {
            o = rx.recv() => match o { Some(WsOut::Text(t)) => { let _ = wtx.send(rl_net::WsMessage::Text(t)); } Some(WsOut::Binary(b)) => { let _ = wtx.send(rl_net::WsMessage::Binary(b.into())); } Some(WsOut::Close(k, r)) => { let _ = wtx.send(rl_net::WsMessage::Close { code: k, reason: r }); } None => return },
            m = wrx.recv() => match m { Some(rl_net::WsMessage::Open { protocol }) => say("open", None, &protocol, 0), Some(rl_net::WsMessage::Close { code: k, reason: r }) => { say("close", None, &r, k as i32); break } Some(m) => say("message", Some(m), "", 0), None => { say("close", None, "", 1006); break } }
        } }
        frame.sockets.borrow_mut().remove(&(world, id));
    });
}
/// The seconds and the address of `5; url=/next`; the address is empty when the page itself is meant.
fn refresh_in(s: &str) -> Option<(f64, &str)> {
    let s = s.trim_start(); let n = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len()); let after = if n == 0 { return None } else { s[..n].split('.').next().unwrap().parse().unwrap_or(0.0) };
    let t = s[n..].trim_start().trim_start_matches([';', ',']).trim_start();
    let t = match t.get(..3) { Some(u) if u.eq_ignore_ascii_case("url") => t[3..].trim_start().strip_prefix('=').map_or(t, str::trim_start), _ => t };
    Some((after, match t.chars().next() { Some(q @ ('"' | '\'')) => t[1..].split(q).next().unwrap_or(""), _ => t.trim_end() }))
}
/// `by` is the page that asks, when that is not the one which goes away.
pub fn js_navigate(c: &Cur, by: Option<Url>, url: String, method: String, body: Option<Vec<u8>>, ctype: String, replace: bool) {
    if c.page.worker.get().is_some() { return }
    let f = &c.frame; let Ok(u) = f.base_url().join(&url) else { return };
    if u.scheme() == "javascript" { let src = String::from_utf8_lossy(&pct(&u.as_str()[11..])).into_owned(); if !csp_frame::jump(f, &src) { return } let (f, p, act) = (f.clone(), c.page.clone(), c.page.proof.tag()); tokio::task::spawn_local(async move { let _ = p.proof.run(&p, act, || f.js(0, |s, _| f.exec(s, &src, "javascript:", 0, false))); }); return }
    c.page.proof.note(|s| s.went(u.as_str()));
    let here = f.url.borrow().clone(); let by = by.unwrap_or_else(|| f.owner_url()); let (mut a, mut b) = (here, u.clone()); a.set_fragment(None); b.set_fragment(None);
    if method.eq_ignore_ascii_case("GET") && a == b && u.fragment().is_some() {
        *f.url.borrow_mut() = u.clone(); if f.tree.is_root() { let mut h = c.page.hist.borrow_mut(); let i = h.1; let e = Hist { url: u.clone(), state: None }; if replace { h.0[i] = e } else { add_hist(&mut h, e) } }
        if f.tree.is_root() { c.page.emit(|| PageEvent::NavigatedWithinDocument { url: u.to_string() }) } else { frames::tell(f, FrameStep::Moved) } let (f, p) = (f.clone(), c.page.clone());
        tokio::task::spawn_local(async move { let _ = f.js(0, |s, h| { let v = [ops::js_str(s, u.as_str())]; call_hook(s, h, "setUrl", &v, &p); }); }); return
    }
    if !f.tree.is_root() { return frames::navigate(f, u, method, body, ctype, by) }
    let max = c.page.shared.cfg.net.max_navigations; c.page.chain.set(if f.started.elapsed() > Duration::from_secs(10) { 1 } else { c.page.chain.get() + 1 });
    if max > 0 && c.page.chain.get() > max { *c.page.nav_error.borrow_mut() = Some(format!("the pages started more than {max} navigations in a row; stopped before {}", rl_net::hide_passwords(u.as_str()))); c.page.notify.notify_waiters(); return }
    let page = c.page.clone(); let mut o = NavOptions { method, body, initiator: Some(by), ..Default::default() }; if o.body.is_some() { o.headers.push(("content-type".into(), if ctype.is_empty() { "application/x-www-form-urlencoded".into() } else { ctype })) }
    let hist = if replace || f.state.get() != State::Loaded { HistMode::Replace } else { HistMode::Push };
    page.nav_pending.set(true); page.nav.set(page.nav.get() + 1); let want = page.nav.get();
    tokio::task::spawn_local(async move { if page.nav.get() != want { return } if let Err(_e) = page.navigate(u.as_str(), &o, hist).await { page.notify.notify_waiters() } });
}
pub fn history_push(c: &Cur, state: Option<Vec<u8>>, url: Option<String>, replace: bool) -> std::result::Result<(), String> {
    let f = &c.frame; let here = f.url.borrow().clone(); let u = match url { Some(u) => f.base_url().join(&u).map_err(|e| e.to_string())?, None => here.clone() };
    if u.origin() != here.origin() { return Err(format!("A history state object with URL '{u}' cannot be created in a document with origin '{}'", f.origin())) }
    c.page.proof.note(|s| s.went(u.as_str())); *f.url.borrow_mut() = u.clone(); if !f.tree.is_root() { frames::tell(f, FrameStep::Moved); return Ok(()) } { let mut h = c.page.hist.borrow_mut(); let i = h.1; let e = Hist { url: u.clone(), state }; if replace { h.0[i] = e } else { add_hist(&mut h, e) } }
    c.page.emit(|| PageEvent::NavigatedWithinDocument { url: u.to_string() }); Ok(())
}
pub fn history_go(c: &Cur, n: i32) { let p = c.page.clone(); let b = c.frame.busy(); tokio::task::spawn_local(async move { let _b = b; let _ = p.go(n, NavOptions { wait_until: WaitUntil::Commit, ..Default::default() }).await; }); }
pub fn script_inserted(s: &mut v8::PinScope, c: &Cur, n: NodeId) {
    let f = &c.frame; if f.done_scripts.borrow().contains(&n) || !connected(&f.dom.borrow(), n) { return }
    let k = f.kind(n); if let Kind::Inline = k { if f.dom.borrow().node(n).first == NIL { return } }
    f.done_scripts.borrow_mut().insert(n); if !f.csp_kind(n, &k, false) { return }
    match k { Kind::None => {} Kind::ImportMap => { let t = f.dom.borrow().text_content(n); *f.import_map.borrow_mut() = ImportMap::parse(&t, &f.base_url()) }
        Kind::Inline => { let t = f.dom.borrow().text_content(n); let u = f.url.borrow().to_string(); f.exec(s, &t, &u, 0, false); }
        // scripts added by script are async; they hold back `load` only while the page is loading
        k => { let g = f.clone(); let b = f.busy(); let hold = f.state.get() != State::Loaded; if hold { f.blockers.set(f.blockers.get() + 1) } tokio::task::spawn_local(async move { let _b = b; g.run_script(n, k).await; if hold { g.blockers.set(g.blockers.get() - 1); g.poke() } }); } }
}
/// Scripts of a template that are part of the document now.
pub fn idle_scripts(s: &mut v8::PinScope, c: &Cur) {
    let l: Vec<NodeId> = { let d = c.frame.dom.borrow(); c.frame.idle_scripts.borrow_mut().extract_if(.., |n| connected(&d, *n)).collect() }; for n in l { script_inserted(s, c, n) }
}
pub fn frame_inserted(c: &Cur, n: NodeId) { frames::inserted(&c.frame, n) }
pub fn data_text(u: &Url) -> Option<String> { let (m, b) = data_url(u)?; Some(wrap(&m, &String::from_utf8_lossy(&b))) }
type SheetList = Vec<(NodeId, Arc<str>)>;
pub fn is_sheet_link(d: &Document, n: NodeId) -> bool { d.attr(n, "disabled").is_none() && d.attr(n, "rel").is_some_and(|r| { let r = r.to_ascii_lowercase(); r.split_ascii_whitespace().any(|x| x == "stylesheet") && !r.contains("alternate") }) }
/// Addresses in a linked sheet count from the sheet, those in a style element from the page.
fn sheet_base(d: &Document, n: NodeId, page: &Url) -> Url { if d.tag(n) != "link" { return page.clone() } d.attr(n, "href").and_then(|h| page.join(h).ok()).unwrap_or_else(|| page.clone()) }
/// Sheets of one tree in document order, its shadow trees included. Adopted sheets come after the others.
fn collect_sheets(d: &Document, root: NodeId, sh: &FxHashMap<NodeId, Arc<str>>, l: &mut SheetList) {
    for n in d.descendants(root) {
        match d.tag(n) { "style" => l.push((n, sh.get(&n).cloned().unwrap_or_else(|| d.text_content(n).into()))), "link" => if let Some(s) = sh.get(&n) { l.push((n, s.clone())) }, _ => {} }
        if let NodeData::Element { shadow, .. } = &d.node(n).data { if *shadow != NIL { collect_sheets(d, *shadow, sh, l) } }
    }
    if let Some(s) = sh.get(&root) { l.push((root, s.clone())) }
}
pub fn asks_layout(src: &str) -> bool { src.len() < 100_000 && ["getBoundingClientRect", "getComputedStyle", "elementFromPoint", "getClientRects", "offsetWidth", "offsetHeight", "offsetTop", "clientWidth", "clientHeight", "scrollHeight", "IntersectionObserver", "cssRules"].iter().any(|w| src.contains(w)) }
/// The first question about layout starts the download of the linked sheets; later answers include them.
pub fn want_layout(c: &Cur) {
    if c.frame.asked.replace(true) || !c.frame.has_unloaded_sheets() { return }
    let f = c.frame.clone(); let b = f.busy(); tokio::task::spawn_local(async move { let _b = b; f.load_sheets().await });
}
pub fn style_changed(c: &Cur, n: NodeId) {
    let f = &c.frame; f.lost_sheets.borrow_mut().remove(&n); f.refused_sheets.borrow_mut().remove(&n); f.sheets.borrow_mut().remove(&n); f.foreign_sheets.borrow_mut().remove(&n); f.dom.borrow_mut().version += 1; if f.csp.is_some() && !f.csp_style(n) { return } let (link, u, hash) = { let d = f.dom.borrow(); (d.tag(n) == "link", d.attr(n, "href").map(String::from), d.attr(n, "integrity").is_some_and(|i| !i.is_empty())) };
    if !link && f.asked.get() && css_imports::any(&f.dom.borrow().text_content(n)) { let f = f.clone(); let b = f.busy(); tokio::task::spawn_local(async move { let _b = b; f.load_imports().await }); }
    if link && u.is_some() { f.script_sheets.borrow_mut().insert(n); let (f, p) = (f.clone(), c.page.clone()); let b = f.busy(); tokio::task::spawn_local(async move { let _b = b; if f.asked.get() || hash { f.load_sheets().await } else { tokio::task::yield_now().await } if f.refused_sheets.borrow().contains(&n) { return } let _ = f.js(0, |s, h| { let v = [v8::Integer::new(s, n as i32).into(), ops::js_str(s, if f.lost_sheets.borrow().contains(&n) { "error" } else { "load" }), v8::Object::new(s).into()]; call_hook(s, h, "fire", &v, &p); }); }); }
}
#[cfg(test)]
mod refresh_tests {
    #[test]
    fn the_address_of_a_refresh() {
        for (s, want) in [("0; URL='/a'", Some((0.0, "/a"))), ("5;/b", Some((5.0, "/b"))), (" 1.5 , url = \"c d\" x", Some((1.0, "c d"))), ("30", Some((30.0, ""))), ("3;url", Some((3.0, "url"))), ("x", None), ("", None), ("0;é", Some((0.0, "é")))] { assert_eq!(super::refresh_in(s), want, "{s}") }
    }
}
