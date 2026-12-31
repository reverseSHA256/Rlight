//! Send + Clone handles. Each call is a closure sent to the page's worker thread.
use crate::{Outcome, api::*, dialogs::Dialogs, input::Click, stop_script::{Leaving, Thread}, page::{HistMode, PageInner}, runtime::{self, CodeCache, Rt}};
use anyhow::{Result, anyhow};
use futures::FutureExt;
use rl_dom::NodeId;
use rl_net::{CookieJar, NetClient, NetConfig, Request};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use std::{cell::RefCell, future::Future, panic::AssertUnwindSafe, pin::Pin, rc::Rc, sync::{Arc, Mutex, Weak, atomic::{AtomicU64, AtomicUsize, Ordering}}, time::Duration};
use tokio::sync::{mpsc, oneshot};
type R<T> = Result<T>;
type LocalFut = Pin<Box<dyn Future<Output = ()>>>;
type Job = Box<dyn FnOnce(&Rc<Local>) -> LocalFut + Send>;
type Paused = Arc<Mutex<FxHashMap<u64, oneshot::Sender<InterceptAction>>>>;

pub struct Shared { pub cfg: BrowserConfig, pub identity: crate::identity::Identity, pub net: Arc<NetClient>, pub io: tokio::runtime::Handle, ids: AtomicU64, code: Arc<CodeCache>, workers: Mutex<Vec<Arc<Worker>>>, max: usize, /** one clone per page with a thread of its own */ own: Arc<()> }
impl Shared { pub fn code(&self) -> Arc<CodeCache> { self.code.clone() } pub fn next_id(&self) -> u64 { self.ids.fetch_add(1, Ordering::Relaxed) } }
struct Worker { tx: mpsc::UnboundedSender<Job>, pages: AtomicUsize, deadline: Arc<AtomicU64>, thread: Arc<Thread> }
/// Tabs of a client: the first ones are kept on threads of their own, because a dialog stops its thread. Clients with many
/// tabs mostly wait for the network, and each worker has a V8 heap, so later tabs share: this many go on one worker.
const SPREAD: usize = 4;
const PACK: usize = 4;
impl Worker {
    /// Workers that run a script right now come last, then those with more pages.
    fn load(&self) -> (bool, usize) { let n = self.pages.load(Ordering::Relaxed); (n > 0 && self.deadline.load(Ordering::Relaxed) != 0, n) }
    fn has_room(&self, most: usize) -> bool { let (busy, n) = self.load(); !busy && n < most }
}
thread_local!(static ME: RefCell<Weak<Worker>> = const { RefCell::new(Weak::new()) });
struct Local { rt: Rc<Rt>, shared: Arc<Shared>, pages: RefCell<FxHashMap<u64, Rc<PageInner>>> }
pub struct CtxInner { pub id: u64, pub opts: ContextOptions, pub jar: Arc<CookieJar>, pub local: crate::page::Kv, pub shared_workers: crate::worker::Registry, pub manners: crate::dialogs::Manners }

/// Runtime for sockets; lives for the whole process.
fn io_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(std::thread::available_parallelism().map(|n| (n.get() / 3).clamp(2, 6)).unwrap_or(2)).thread_name("rl-io").enable_all().build().expect("io runtime"))
}
fn spawn_worker(shared: &Arc<Shared>) -> Arc<Worker> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Job>(); let s = shared.clone(); let deadline = Arc::new(AtomicU64::new(0)); let d = deadline.clone(); let thread: Arc<Thread> = Default::default(); let t = thread.clone();
    let w = Arc::new(Worker { tx, deadline, thread, pages: AtomicUsize::new(0) }); let me = Arc::downgrade(&w);
    std::thread::Builder::new().name("rl-worker".into()).stack_size(16 << 20).spawn(move || {
        ME.set(me);
        let trt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("worker runtime");
        let set = tokio::task::LocalSet::new();
        set.block_on(&trt, async move {
            // V8 starts with the first page that needs it: `Rt` is created on first use
            let mut rt = Rt::new(s.cfg.script_budget, s.cfg.heap_limit_mb, s.code.clone()); rt.deadline = d; rt.thread = t;
            let local = Rc::new(Local { rt: Rc::new(rt.gc(&s.cfg.gc)), shared: s, pages: Default::default() });
            while let Some(j) = rx.recv().await { if let Ok(f) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j(&local))) { tokio::task::spawn_local(f); } }
        });
    }).expect("worker thread");
    w
}
/// Is there just one page in the whole program?
pub fn alone(s: &Shared) -> bool { matches!(&s.workers.lock().unwrap()[..], [w] if w.pages.load(Ordering::Relaxed) == 1) }
/// The page that runs on this thread is about to wait for its client: no new pages come here. True when it is the only one.
pub fn keep_thread(s: &Shared) -> bool {
    let Some(me) = ME.with_borrow(Weak::upgrade) else { return false };
    let mut w = s.workers.lock().unwrap(); w.retain(|x| !Arc::ptr_eq(x, &me)); me.pages.load(Ordering::Relaxed) <= 1
}

static ON_PAGE: std::sync::OnceLock<Box<dyn Fn(&Page) + Send + Sync>> = std::sync::OnceLock::new();
/// `f` sees every page of the process before it loads anything. Only the first call counts.
pub fn on_new_page(f: Box<dyn Fn(&Page) + Send + Sync>) { let _ = ON_PAGE.set(f); }

#[derive(Clone)] pub struct Browser(Arc<BrowserInner>);
struct BrowserInner { shared: Arc<Shared>, default: Context, saved: Mutex<Saved> }
/// What the files of --cookie-jar and --storage-dir held when this program last read or wrote them.
#[derive(Default)] struct Saved { jar: Vec<rl_net::Cookie>, cookies: Vec<rl_net::Cookie>, local: Stores }
type Stores = rustc_hash::FxHashMap<String, Vec<(String, String)>>;
#[derive(Clone)] pub struct Context { inner: Arc<CtxInner>, shared: Arc<Shared> }
#[derive(Clone)] pub struct Page(Arc<PageHandle>);
struct PageHandle { id: u64, ctx: Context, worker: Arc<Worker>, events: crate::events::Sender<Arc<PageEvent>>, paused: Paused, dialogs: Arc<Dialogs>, leaving: Arc<Leaving>, /** a tab of a client, may share its thread */ tab: bool, _own: Option<Arc<()>> }
impl Drop for PageHandle { fn drop(&mut self) { self.leaving.ask(&self.worker.thread); self.dialogs.stop_asking(); let id = self.id; let w = self.worker.clone(); let _ = self.worker.tx.send(Box::new(move |l| { if let Some(p) = l.pages.borrow_mut().remove(&id) { p.close(); w.pages.fetch_sub(1, Ordering::Relaxed); } Box::pin(async {}) })); } }

/// `there` with the changes from `last` to `mine`, item by item.
fn merge(mut there: Stores, mine: &Stores, last: &Stores) -> Stores {
    let none = vec![];
    for o in mine.keys().chain(last.keys().filter(|o| !mine.contains_key(*o))) {
        let (new, old) = (mine.get(o).unwrap_or(&none), last.get(o).unwrap_or(&none)); if new == old { continue }
        let (new_of, old_of): (rustc_hash::FxHashMap<&str, &str>, rustc_hash::FxHashMap<&str, &str>) = (new.iter().map(|(k, v)| (&**k, &**v)).collect(), old.iter().map(|(k, v)| (&**k, &**v)).collect());
        let to = there.entry(o.clone()).or_default();
        to.retain(|(k, v)| new_of.contains_key(&**k) || old_of.get(&**k) != Some(&&**v));
        let at: rustc_hash::FxHashMap<String, usize> = to.iter().enumerate().map(|(i, x)| (x.0.clone(), i)).collect();
        for (k, v) in new.iter().filter(|(k, v)| old_of.get(&**k) != Some(&&**v)) { match at.get(k) { Some(i) => to[*i].1 = v.clone(), None => to.push((k.clone(), v.clone())) } }
        if to.is_empty() { there.remove(o); }
    }
    there
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_storage_of_two_programs_is_merged() {
        let l = |t: &str| -> Stores { serde_json::from_str(t).unwrap() };
        let last = l(r#"{"a":[["x","1"],["gone","1"]],"b":[["k","1"]]}"#);
        assert_eq!(merge(l(r#"{"a":[["x","1"],["gone","1"],["theirs","1"]],"b":[["k","1"]],"c":[["n","1"]]}"#), &l(r#"{"a":[["x","2"],["mine","1"]]}"#), &last), l(r#"{"a":[["x","2"],["theirs","1"],["mine","1"]],"c":[["n","1"]]}"#));
        assert_eq!(merge(last.clone(), &last, &last), last);
    }
}
impl Browser {
    pub fn new(cfg: BrowserConfig) -> R<Self> {
        let identity = crate::identity::resolve(&cfg)?;
        let flags = [cfg.gc.auto_min_mb.map(|n| format!("--initial-old-space-size={n}")), cfg.v8_flags.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        if !flags.is_empty() { runtime::set_v8_flags(&flags)? }
        crate::identity::claim_process(&identity)?;
        let net = NetClient::new(NetConfig { user_agent: identity.user_agent.clone(), accept_language: identity.accept_language.clone(), proxy: cfg.proxy.clone(), allow_private_network: cfg.allow_private_network, obey_robots: cfg.obey_robots, adblock_lists: cfg.adblock_lists.clone(), block_urls: cfg.block_urls.clone(), block_cidrs: cfg.block_cidrs.clone(), insecure_tls: cfg.insecure_tls, timeout: cfg.http_timeout, stealth: cfg.stealth, options: cfg.net.clone(), ..Default::default() })?;
        let max = if cfg.workers == 0 { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) } else { cfg.workers };
        let shared = Arc::new(Shared { cfg, identity, net, io: io_runtime().handle().clone(), ids: AtomicU64::new(1), code: Default::default(), workers: Default::default(), max, own: Default::default() });
        let jar = Arc::new(CookieJar::new()); let local = crate::page::Kv::default(); let mut saved = Saved::default();
        if let Some(d) = &shared.cfg.storage_dir { std::fs::create_dir_all(d)?; let f = d.join("cookies.json"); if f.exists() { saved.cookies = jar.load(&f)? } let f = d.join("local-storage.json"); if f.exists() { saved.local = serde_json::from_slice(&std::fs::read(f)?)?; *local.lock().unwrap() = saved.local.clone() } }
        for f in &shared.cfg.net.cookie_files { if !f.is_file() { return Err(anyhow!("cookie file not found: {}", f.display())) } jar.load(f)?; }
        if let Some(f) = &shared.cfg.net.cookie_jar { saved.jar = jar.load(f)? }
        let default = Context { inner: Arc::new(CtxInner { id: 0, opts: Default::default(), jar, local, shared_workers: Default::default(), manners: Default::default() }), shared: shared.clone() };
        Ok(Browser(Arc::new(BrowserInner { shared, default, saved: Mutex::new(saved) })))
    }
    pub fn config(&self) -> &BrowserConfig { &self.0.shared.cfg }
    pub fn new_context(&self, o: ContextOptions) -> R<Context> { Ok(Context { inner: Arc::new(CtxInner { id: self.0.shared.next_id(), opts: o, jar: Arc::new(CookieJar::new()), local: Default::default(), shared_workers: Default::default(), manners: Default::default() }), shared: self.0.shared.clone() }) }
    pub fn default_context(&self) -> Context { self.0.default.clone() }
    pub async fn new_page(&self, o: PageOptions) -> R<Page> { self.0.default.new_page(o).await }
    /// Save cookies and local storage of the default context to `storage_dir` and `cookie_jar`. Several programs can share
    /// them: only what changed here is written, and what the others changed stays.
    pub fn save_storage(&self) -> R<()> {
        let mut last = self.0.saved.lock().unwrap(); let c = &self.0.default.inner; let cfg = &self.0.shared.cfg;
        if let Some(f) = &cfg.net.cookie_jar { c.jar.save(f, &mut last.jar)?; }
        let Some(d) = &cfg.storage_dir else { return Ok(()) };
        c.jar.save(&d.join("cookies.json"), &mut last.cookies)?;
        let mine = c.local.lock().unwrap().clone(); let f = d.join("local-storage.json");
        rl_net::locked(&f, || {
            let there: Option<Stores> = match std::fs::read(&f) { Ok(b) => Some(serde_json::from_slice(&b)?), Err(e) if e.kind() == std::io::ErrorKind::NotFound => None, Err(e) => return Err(e.into()) };
            if there.is_some() && mine == last.local { return Ok(()) }
            Ok(rl_net::write_private(&f, &serde_json::to_vec(&merge(there.unwrap_or_default(), &mine, &last.local))?)?)
        })?;
        last.local = mine; Ok(())
    }
    pub async fn fetch_raw(&self, url: &str) -> R<RawResponse> { self.0.default.fetch_raw(url).await }
}
impl Context {
    /// Load a resource with this context's cookies, without a page.
    pub async fn fetch_raw(&self, url: &str) -> R<RawResponse> {
        let mut r = Request::get(url::Url::parse(url)?); r.kind = rl_net::ResourceKind::Document; if let Some(l) = self.inner.opts.place.accept_language() { r.headers.push(("accept-language".into(), l)) } r.jar = Some(self.inner.jar.clone()); let net = self.shared.net.clone();
        self.shared.io.spawn(async move { let mut p = net.fetch(r).await?; let (url, status, headers) = (p.url.to_string(), p.status, std::mem::take(&mut p.headers)); Ok(RawResponse { url, status, headers, body: p.bytes().await? }) }).await?
    }
}
impl Context {
    pub fn id(&self) -> u64 { self.inner.id }
    pub async fn new_page(&self, o: PageOptions) -> R<Page> { self.allocate_page(o, false).await }
    /// A tab of a CDP client: it can show a dialog before the client has answered any, and there can be many of them.
    pub async fn new_dialog_page(&self, o: PageOptions) -> R<Page> { self.allocate_page(o, true).await }
    async fn allocate_page(&self, o: PageOptions, dialogs: bool) -> R<Page> {
        let s = &self.shared;
        // see dialogs.rs; the limit is against clients that open pages without end
        let own = (self.inner.manners.answers() && Arc::strong_count(&s.own) <= s.max * 4 + 16
            || dialogs && s.max < SPREAD && Arc::strong_count(&s.own) <= SPREAD).then(|| s.own.clone());
        let worker = if s.cfg.isolate_per_page || own.is_some() {
            let idle = if own.is_some() { let mut w = s.workers.lock().unwrap(); w.iter().position(|w| w.pages.load(Ordering::Relaxed) == 0).map(|i| w.swap_remove(i)) } else { None };
            let w = idle.unwrap_or_else(|| spawn_worker(s)); w.pages.fetch_add(1, Ordering::Relaxed); w
        } else { let mut w = s.workers.lock().unwrap(); let best = w.iter().min_by_key(|w| w.load()).cloned();
            let w = match best { Some(b) if b.has_room(if dialogs && w.len() >= SPREAD { PACK } else { 1 }) || w.len() >= s.max => b, _ => { let n = spawn_worker(s); w.push(n.clone()); n } }; w.pages.fetch_add(1, Ordering::Relaxed); w };
        let id = s.next_id(); let tab = dialogs; let events = crate::events::channel(4096); let paused: Paused = Default::default(); let dialogs: Arc<Dialogs> = Default::default(); let leaving: Arc<Leaving> = Default::default();
        let (c, e, p, d) = (self.inner.clone(), events.clone(), paused.clone(), dialogs.clone()); let gone = leaving.clone();
        worker.tx.send(Box::new(move |l| { let pg = PageInner::new(id, l.rt.clone(), l.shared.clone(), c, e, p, d, gone, o); l.pages.borrow_mut().insert(id, pg); Box::pin(async {}) })).map_err(|_| anyhow!("worker stopped"))?;
        let page = Page(Arc::new(PageHandle { id, ctx: self.clone(), worker, events, paused, dialogs, leaving, tab, _own: own }));
        if let Some(f) = ON_PAGE.get() { f(&page) }
        Ok(page)
    }
    /// Tell in advance that the client answers dialogs, or forget what was learned about it.
    pub fn answers_dialogs(&self, on: bool) { self.inner.manners.set_answers(on) }
    pub fn cookies(&self) -> Vec<Cookie> { self.inner.jar.all().into_iter().map(|c| Cookie { name: c.name, value: c.value, domain: c.domain, path: c.path, expires: c.expires, http_only: c.http_only, secure: c.secure, same_site: c.same_site }).collect() }
    /// An error when no request could carry it, such as a line break in the value.
    pub fn set_cookie(&self, c: Cookie) -> R<()> { self.inner.jar.set(rl_net::Cookie { name: c.name, value: c.value, domain: c.domain, path: c.path, expires: c.expires, http_only: c.http_only, secure: c.secure, same_site: c.same_site }) }
    pub fn delete_cookie(&self, name: &str, domain: Option<&str>, path: Option<&str>) { self.inner.jar.delete(name, domain, path) }
    pub fn clear_cookies(&self) { self.inner.jar.clear() }
    /// localStorage of every origin: (origin, items)
    pub fn local_storage(&self) -> Vec<(String, Vec<(String, String)>)> { let mut v: Vec<_> = self.inner.local.lock().unwrap().iter().filter(|(_, i)| !i.is_empty()).map(|(k, i)| (k.clone(), i.clone())).collect(); v.sort(); v }
    pub fn set_local_storage(&self, origin: &str, items: Vec<(String, String)>) { self.inner.local.lock().unwrap().insert(origin.into(), items); }
}
fn target(t: &Target) -> Value { match t { Target::Selector(s) => json!(s), Target::Node(n) => json!(n), Target::Point(x, y) => json!([x, y]) } }
impl Page {
    /// Run a closure on the page's worker and wait for its future.
    pub(crate) async fn run<T: Send + 'static, F: Future<Output = R<T>> + 'static>(&self, f: impl FnOnce(Rc<PageInner>) -> F + Send + 'static) -> R<T> {
        let (tx, rx) = oneshot::channel(); let id = self.0.id; let asked = self.0.tab.then(|| self.0.worker.thread.ask(id));
        self.0.worker.tx.send(Box::new(move |l| { let p = l.pages.borrow().get(&id).cloned(); Box::pin(async move { let _asked = asked; let r = match p { Some(p) if !p.closed.get() => match AssertUnwindSafe(async { f(p.clone()).await }).catch_unwind().await { Ok(r) => r,
            // only this page is lost, the others on the worker go on
            Err(e) => { let m = e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_default(); let _ = std::panic::catch_unwind(AssertUnwindSafe(|| p.close())); Err(anyhow!("page crashed: {m}")) } }, _ => Err(anyhow!("page is closed")) }; let _ = tx.send(r); }) })).map_err(|_| anyhow!("worker stopped"))?;
        rx.await.map_err(|_| anyhow!("page worker failed"))?
    }
    pub fn id(&self) -> u64 { self.0.id }
    pub fn context(&self) -> &Context { &self.0.ctx }
    pub fn events(&self) -> crate::events::Receiver<Arc<PageEvent>> { self.0.events.subscribe() }
    /// Number of the next event, see `events::Receiver::position`
    pub fn event_position(&self) -> u64 { self.0.events.position() }
    pub async fn goto(&self, url: &str, o: NavOptions) -> R<NavResult> { let u = url.to_string(); self.run(move |p| async move { p.goto(&u, o, HistMode::Push).await }).await }
    pub async fn reload(&self, o: NavOptions) -> R<NavResult> { self.run(move |p| async move { let u = p.cur_frame().url.borrow().to_string(); p.goto(&u, o, HistMode::Replace).await }).await }
    pub async fn can_go(&self, n: i64) -> R<bool> { self.run(move |p| async move { Ok(p.can_go(n)) }).await }
    pub async fn go_back(&self, o: NavOptions) -> R<Option<NavResult>> { self.run(move |p| async move { p.go(-1, o).await }).await }
    pub async fn go_forward(&self, o: NavOptions) -> R<Option<NavResult>> { self.run(move |p| async move { p.go(1, o).await }).await }
    pub async fn wait_until(&self, w: WaitUntil, timeout: Duration) -> R<bool> { self.run(move |p| async move { p.wait_until(w, timeout, None).await }).await }
    /// Wait for a state of the page that is there, or on its way. False when the time is over.
    pub async fn wait_state(&self, w: WaitUntil, timeout: Duration) -> R<bool> {
        self.run(move |p| async move { let end = tokio::time::Instant::now() + timeout; match p.wait_until(w, timeout, Some(Duration::from_secs(1 << 30))).await { Err(_) if tokio::time::Instant::now() >= end => Ok(false), r => r } }).await
    }
    /// Takes effect before every command sent later.
    fn tell(&self, f: impl FnOnce(&Rc<PageInner>) + Send + 'static) { let id = self.0.id; let _ = self.0.worker.tx.send(Box::new(move |l| { if let Some(p) = l.pages.borrow().get(&id) { f(p) } Box::pin(async {}) })); }
    pub fn set_overrides(&self, o: Option<Arc<rl_net::Overrides>>) { self.tell(move |p| { *p.overrides.borrow_mut() = o; crate::worker::refresh(p) }) }
    pub async fn overrides(&self) -> R<Option<Arc<rl_net::Overrides>>> { self.run(|p| async move { let o = p.overrides.borrow().clone(); Ok(o) }).await }
    pub async fn skips_images(&self) -> R<bool> { self.run(|p| async move { Ok(p.skips(rl_net::ResourceKind::Image)) }).await }
    /// A picture of the page, asked for as the page asks for its other files: cookies, headers, interception, events.
    pub async fn fetch_image(&self, url: &str) -> R<RawResponse> {
        let u = url::Url::parse(url)?;
        self.run(move |p| async move {
            let f = p.cur_frame(); let here = f.owner_url(); let mut r = Request::get(u); r.kind = rl_net::ResourceKind::Image; r.jar = Some(p.ctx.jar.clone()); r.referrer = Some(here.to_string()); r.page_url = Some(here); r.opaque = f.is_opaque();
            let mut a = p.request(None, r, "Image", f.loader).await.map_err(|e| anyhow!(e))?;
            let (url, status, headers) = (a.url.to_string(), a.status, std::mem::take(&mut a.headers)); Ok(RawResponse { url, status, headers, body: a.bytes().await.map_err(|e| anyhow!(e))? })
        }).await
    }
    pub fn set_downloads(&self, s: Option<crate::downloads::DownloadSink>) { self.tell(move |p| *p.downloads.borrow_mut() = s) }
    pub async fn content_signals(&self) -> R<Option<Vec<(String, String)>>> { self.run(|p| async move { let u = p.cur_frame().url.borrow().clone(); Ok(p.shared.net.content_signals(&u).await) }).await }
    pub async fn url(&self) -> R<String> { self.run(|p| async move { let u = p.cur_frame().url.borrow().to_string(); Ok(u) }).await }
    pub async fn title(&self) -> R<String> { self.run(|p| async move { let t = p.cur_frame().dom.borrow().title(); Ok(t) }).await }
    /// The same, but the script is stopped after `limit`, and the page can be used again.
    pub async fn eval_within(&self, js: &str, limit: Duration) -> R<Value> { let j = js.to_string(); self.run(move |p| async move { p.eval_within(&j, limit).await }).await }
    pub async fn eval(&self, js: &str) -> R<Value> { let j = js.to_string(); self.run(move |p| async move { p.eval(&j, true).await }).await }
    /// Evaluate in the main world of the document containing this node.
    pub async fn eval_for(&self, node: NodeId, js: &str) -> R<Value> {
        let js = js.to_owned();
        self.run(move |p| async move {
            let (f, _) = crate::frames::locate(&p.cur_frame(), node).ok_or_else(|| anyhow!("No node with given id found"))?;
            p.eval_in(f, &js, true).await
        }).await
    }
    pub async fn runtime(&self, c: RuntimeCmd) -> R<Value> { let (w, v) = remote_cmd(c); self.run(move |p| async move { p.remote(w, v).await }).await }
    /// The same inside a web worker of this page; `id` is from `PageEvent::WorkerStarted`.
    pub async fn worker_runtime(&self, id: u64, c: RuntimeCmd) -> R<Value> { let (_, v) = remote_cmd(c); self.run(move |p| crate::worker::remote(p, id, v)).await }
    pub async fn dump(&self, f: DumpFormat, o: DumpOptions) -> R<String> { Ok(self.dump_with_warnings(f, o).await?.0) }
    /// Child frames whose content is missing or incomplete, hidden ones too.
    /// Has the page settled, and which timers are pending? The rest of the result is empty.
    pub async fn now(&self) -> R<crate::NavResult> { self.run(|p| async move { Ok(p.outcome(Default::default())) }).await }
    pub async fn frame_warnings(&self) -> R<Vec<FrameWarning>> { self.run(|p| async move { Ok(crate::frames::warnings(&p.cur_frame())) }).await }
    /// `dump`, and the child frames that a reader would see in this part of the page but that are missing in the result.
    pub async fn dump_with_warnings(&self, f: DumpFormat, mut o: DumpOptions) -> R<(String, Vec<FrameWarning>)> {
        self.run(move |p| async move {
            let mut frame = p.cur_frame();
            if let Some(id) = o.node {
                let (owner, local) = crate::frames::locate(&frame, id).ok_or_else(|| anyhow!("No node with given id found"))?;
                frame = owner;
                o.node = Some(local);
            }
            if crate::dump::strips_hidden(&o.strip) || o.styles && matches!(f, DumpFormat::Text | DumpFormat::Markdown | DumpFormat::SemanticTree | DumpFormat::SemanticTreeText) { let mut l = vec![]; crate::frames::walk(&frame, &mut |f| l.push(f.clone())); futures::future::join_all(l.iter().map(|f| f.load_sheets())).await; }
            if matches!(f, DumpFormat::SemanticTree | DumpFormat::SemanticTreeText) && frame.has_js() { o.fields = Some(live_of(&frame.ask("live", &json!([true])).unwrap_or_default())) }
            crate::dump::dump(&frame, f, &o)
        }).await
    }
    /// What only scripts know about the page: listeners and live form values. A page without scripts has none.
    pub async fn live(&self) -> R<rl_dom::output::Live> {
        self.live_for(0).await
    }
    /// Listener and form state keyed by local node numbers in the owning document.
    pub async fn live_for(&self, node: NodeId) -> R<rl_dom::output::Live> {
        let v = self.run(move |p| async move {
            let (f, _) = crate::frames::locate(&p.cur_frame(), node).ok_or_else(|| anyhow!("No node with given id found"))?;
            if f.has_js() { f.ask("live", &json!([])) } else { Ok(Value::Null) }
        }).await?;
        Ok(live_of(&v))
    }
    /// Live state of every form field of the document that holds this node, with those in shadow trees.
    pub async fn fields(&self, node: NodeId) -> R<Vec<FieldState>> {
        let v = self.run(move |p| async move { let (f, _) = crate::frames::locate(&p.cur_frame(), node).ok_or_else(|| anyhow!("No node with given id found"))?; f.ask("fields", &json!([])) }).await?;
        let s = |x: &Value| x.as_str().unwrap_or("").to_string();
        Ok(v.as_array().into_iter().flatten().filter_map(|x| Some(FieldState { node: x[0].as_u64()? as NodeId, value: s(&x[1]), checked: x[2] == true, disabled: x[3] == true, label: s(&x[4]) })).collect())
    }
    pub async fn with_view<T: Send + 'static>(&self, f: impl FnOnce(&mut PageView) -> T + Send + 'static) -> R<T> { self.run(move |p| async move { let fr = p.cur_frame(); fr.load_sheets().await; Ok(fr.view(f)) }).await }
    /// `with_view` for the document of one frame; the numbers come from `frames`.
    pub async fn with_frame_view<T: Send + 'static>(&self, frame: u32, f: impl FnOnce(&mut PageView) -> T + Send + 'static) -> R<T> { self.run(move |p| async move { let fr = frame_of(&p, frame)?; fr.load_sheets().await; if p.cur_frame().has_js() { let _ = crate::input::place(&fr, false).await; } Ok(fr.view(f)) }).await }
    /// `with_view` for the document that holds this node. The closure gets the number that the node has there;
    /// numbers of child frames differ from those by `FrameInfo::base`.
    pub async fn with_node<T: Send + 'static>(&self, node: NodeId, f: impl FnOnce(&mut PageView, NodeId) -> T + Send + 'static) -> R<T> {
        self.run(move |p| async move { let (fr, n) = crate::frames::locate(&p.cur_frame(), node).ok_or_else(|| anyhow!("No node with given id found"))?; if n as usize >= fr.dom.borrow().nodes.len() { return Err(anyhow!("No node with given id found")) }
            fr.load_sheets().await; if n != node { crate::input::place(&fr, false).await?; } Ok(fr.view(|v| f(v, n))) }).await
    }
    /// Border box (x, y, width, height) of a node of any frame, in the coordinates of the main document.
    pub async fn node_rect(&self, node: NodeId) -> R<[f32; 4]> { self.run(move |p| async move { crate::input::rect(&p, node).await }).await }
    /// Where the window of the frame that holds this node starts in the window of the page. `show`: scroll it into view first.
    pub async fn window_of(&self, node: NodeId, show: bool) -> R<(f64, f64)> { self.run(move |p| async move { let f = crate::frames::locate(&p.cur_frame(), node).ok_or_else(|| anyhow!("No node with given id found"))?.0; crate::input::place(&f, show).await }).await }
    /// The innermost element at a point of the window, also inside frames.
    pub async fn node_at(&self, x: f64, y: f64) -> R<Option<NodeId>> { Ok(self.act("nodeAt", json!([x, y])).await?.as_u64().map(|n| n as NodeId)) }
    /// Click an element of one frame.
    pub async fn click_in(&self, frame: u32, node: NodeId) -> R<Outcome> { self.user_gesture(); self.run(move |p| async move { let f = frame_of(&p, frame)?; crate::input::click(&p, f, Click { node, at: None, button: 0, count: 1 }, true).await }).await }
    pub async fn wait_for_selector(&self, css: &str, t: Duration) -> R<NodeId> {
        let c = css.to_string();
        self.run(move |p| async move { p.wait_for(&c, std::time::Instant::now() + t).await?.ok_or_else(|| anyhow!("timed out waiting for selector {c}")) }).await
    }
    pub async fn wait_for_function(&self, js: &str, t: Duration) -> R<Value> {
        let j = js.to_string();
        self.run(move |p| async move { let end = tokio::time::Instant::now() + t; loop {
            let v = p.eval(&j, true).await?; let ok = match &v { Value::Null => false, Value::Bool(b) => *b, Value::Number(n) => n.as_f64() != Some(0.0), Value::String(s) => !s.is_empty(), _ => true }; if ok { return Ok(v) }
            if tokio::time::Instant::now() >= end { return Err(anyhow!("timed out waiting for function")) } tokio::time::sleep(Duration::from_millis(20)).await } }).await
    }
    async fn act(&self, name: &'static str, a: Value) -> R<Value> { if matches!(name, "type" | "press" | "keyEvent") || (name == "mouse" && a[0] == "mousedown") { self.user_gesture() } self.run(move |p| async move { p.action(name, a).await }).await }
    /// Selector, node or point to a node id
    async fn node(&self, t: &Target) -> R<NodeId> {
        match t { Target::Node(n) => Ok(*n), Target::Selector(s) => { let s = s.clone(); self.run(move |p| async move { let f = p.cur_frame(); let r = f.dom.borrow().query(rl_dom::DOC, &s).map_err(|e| anyhow!(e))?; r.ok_or_else(|| anyhow!("no element matches {s}")) }).await }
            Target::Point(x, y) => self.act("nodeAt", json!([x, y])).await?.as_i64().filter(|n| *n >= 0).map(|n| n as NodeId).ok_or_else(|| anyhow!("nothing at {:?}", target(t))) }
    }
    /// Clicks where nothing covers the element. An error when something does, when it is not shown, or when it is disabled.
    pub async fn click(&self, t: Target) -> R<()> { self.clicked(t, 0, 1, false).await.map(drop) }
    /// `click` that says what changed. `button`: 0 left, 1 middle, 2 right.
    pub async fn click_checked(&self, t: Target, button: i32, count: u32) -> R<Outcome> { self.clicked(t, button, count, true).await }
    /// Is a one-shot timer or a request left that may still change the page?
    pub async fn busy(&self) -> R<bool> { self.run(|p| async move { Ok(crate::frames::left(&p.cur_frame()).reason().is_some()) }).await }
    /// Outside of the window there is nothing that a mouse could be on.
    async fn inside(&self, t: &Target) -> R<()> {
        let Target::Point(x, y) = *t else { return Ok(()) }; let v = self.run(|p| async move { Ok(p.viewport.get()) }).await?;
        if x >= 0.0 && y >= 0.0 && x < v.width as f64 && y < v.height as f64 { Ok(()) } else { Err(anyhow!("the point ({x}, {y}) is outside of the window, which is {} by {} pixels", v.width, v.height)) }
    }
    async fn clicked(&self, t: Target, button: i32, count: u32, wait: bool) -> R<Outcome> {
        self.inside(&t).await?;
        let id = self.node(&t).await?; let at = if let Target::Point(x, y) = t { Some((x, y)) } else { None }; self.user_gesture();
        self.run(move |p| async move { let (f, node) = crate::frames::locate(&p.cur_frame(), id).ok_or_else(|| anyhow!("No such element"))?; crate::input::click(&p, f, Click { node, at, button, count }, wait).await }).await
    }
    /// Moves the mouse over an element where nothing covers it, or to a point of the window.
    pub async fn hover(&self, t: Target) -> R<()> {
        if let Target::Point(x, y) = t { self.inside(&t).await?; return self.dispatch_mouse("mousemove", x, y, 0).await }
        let n = self.node(&t).await?; self.run(move |p| async move { crate::input::hover(&p, n).await }).await
    }
    pub async fn fill(&self, t: Target, v: &str) -> R<()> { let n = self.node(&t).await?; self.act("fill", json!([n, v])).await.map(drop) }
    async fn node_or_focus(&self, t: Option<Target>) -> R<i64> { Ok(match t { Some(t) => self.node(&t).await? as i64, None => -1 }) }
    pub async fn type_text(&self, t: Option<Target>, v: &str) -> R<()> { let n = self.node_or_focus(t).await?; self.act("type", json!([n, v])).await.map(drop) }
    /// `type_text` that says what the fields hold afterwards. `secret`: their text is not told, only its length.
    pub async fn type_checked(&self, t: Option<Target>, v: &str, secret: bool) -> R<crate::FieldCheck> {
        let n = match t { Some(t) => Some(self.node(&t).await?), None => None }; let v = json!(v); self.user_gesture();
        self.run(move |p| async move { crate::field_check::run(&p, "type", n, v, secret).await }).await
    }
    /// The same for `fill`, `select_option` and `set_checked`.
    pub async fn fill_checked(&self, t: Target, v: crate::FieldValue, secret: bool) -> R<crate::FieldCheck> {
        let n = self.node(&t).await?; use crate::FieldValue; let (kind, v) = match v { FieldValue::Text(s) => ("fill", json!(s)), FieldValue::Choose(l) => ("choose", json!(l)), FieldValue::Tick(b) => ("tick", json!(b)) };
        self.run(move |p| async move { crate::field_check::run(&p, kind, Some(n), v, secret).await }).await
    }
    /// What the fields of that check hold now, when other fields were filled since. `node`: the one it was made for.
    pub async fn checked_again(&self, node: NodeId, c: &crate::FieldCheck) -> R<Option<crate::FieldCheck>> { let c = c.clone(); self.run(move |p| async move { Ok(crate::field_check::again(&p, node, &c)) }).await }
    pub async fn press_key(&self, t: Option<Target>, key: &str) -> R<()> { let a = Self::key_args(key)?; let n = self.node_or_focus(t).await?; self.act("press", json!([n, a.0, a.1, a.2, a.3])).await.map(drop) }
    /// The same, and says what came of it.
    pub async fn press_checked(&self, t: Option<Target>, key: &str) -> R<Outcome> {
        let a = Self::key_args(key)?; if let Some(t) = t { let n = self.node(&t).await?; self.act("toKey", json!([n])).await?; } self.user_gesture();
        let key = key.to_string(); self.run(move |p| async move { crate::input::press(&p, &key, json!([-1, a.0, a.1, a.2, a.3])).await }).await
    }
    /// `Control+a` as key, code, text and modifiers
    fn key_args(key: &str) -> R<(String, String, Value, i32)> {
        let mut m = 0; let mut k = key; while let Some((a, b)) = k.split_once('+') { if b.is_empty() { break } m |= match a { "Alt" => 1, "Control" | "Ctrl" => 2, "Meta" | "Command" => 4, "Shift" => 8, _ => return Err(anyhow!("unknown modifier {a}")) }; k = b }
        let k = if k == "Space" { " " } else { k };
        known_key(k)?;
        let code = match k { "Enter" | "Tab" | "Escape" | "Backspace" | "Delete" => k.to_string(), " " => "Space".into(), _ if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => format!("Key{}", k.to_ascii_uppercase()), _ if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => format!("Digit{k}"), _ => k.to_string() };
        let text = if k == "Enter" { json!("\r") } else if k.chars().count() == 1 && m & 6 == 0 { json!(k) } else { Value::Null };
        Ok((k.to_string(), code, text, m))
    }
    pub async fn select_option(&self, t: Target, v: &[String]) -> R<Vec<String>> { let n = self.node(&t).await?; Ok(serde_json::from_value(self.act("select", json!([n, v])).await?)?) }
    pub async fn set_checked(&self, t: Target, v: bool) -> R<()> { let n = self.node(&t).await?; self.act("check", json!([n, v])).await.map(drop) }
    /// Drags an element with the mouse to another one or to a point, and says what became of it.
    pub async fn drag(&self, from: Target, to: Target) -> R<Outcome> {
        let n = self.node(&from).await?; let to = match to { Target::Point(x, y) => Err((x, y)), t => Ok(self.node(&t).await?) }; self.user_gesture(); self.run(move |p| async move { crate::input::drag(&p, n, to).await }).await
    }
    /// Drags that the mouse starts from now on are told as `PageEvent::DragIntercepted` and go on with `drag_event`.
    /// Documents loaded from now on have no Content-Security-Policy.
    pub async fn bypass_csp(&self, on: bool) -> R<()> { self.run(move |p| async move { p.bypass_csp.set(on); Ok(()) }).await }
    pub async fn intercept_drags(&self, on: bool) -> R<()> { self.run(move |p| async move { p.drags.set(on); Ok(()) }).await }
    /// `kind`: dragEnter | dragOver | drop | dragCancel. `data` as in `PageEvent::DragIntercepted`.
    pub async fn drag_event(&self, kind: &str, x: f64, y: f64, data: &Value, modifiers: u32) -> R<()> { self.act("dragEvent", json!([kind, x, y, data.to_string(), modifiers])).await.map(drop) }
    /// Turns the wheel over an element, or where the pointer is. Says which box moved and how far.
    pub async fn scroll(&self, t: Option<Target>, dx: f64, dy: f64) -> R<Outcome> { let n = match t { Some(t) => Some(self.node(&t).await?), None => None }; self.run(move |p| async move { crate::input::scroll(&p, n, dx, dy).await }).await }
    /// Scrolls a node, its nearest ancestor that can scroll, or the page. Without a position the node comes into view.
    pub async fn scroll_to(&self, n: Option<NodeId>, x: Option<f64>, y: Option<f64>) -> R<(f64, f64, Option<NodeId>)> {
        let v = self.act("scrollNode", json!([n.map_or(-1, |n| n as i64), x, y])).await?;
        Ok((v[0].as_f64().unwrap_or(0.0), v[1].as_f64().unwrap_or(0.0), v[2].as_u64().map(|n| n as NodeId)))
    }
    pub async fn dispatch_mouse(&self, kind: &str, x: f64, y: f64, button: i32) -> R<()> { self.dispatch_click(kind, x, y, button, 0, None).await }
    pub async fn dispatch_click(&self, kind: &str, x: f64, y: f64, button: i32, count: u32, modifiers: Option<u32>) -> R<()> { self.act("mouse", json!([kind, x, y, button, count, modifiers])).await.map(drop) }
    pub async fn dispatch_key(&self, kind: &str, key: &str, code: &str, text: Option<&str>, modifiers: u32) -> R<()> { self.key_event(kind, key, code, text, modifiers, false).await }
    /// `again`: the key is held down and repeats.
    pub async fn key_event(&self, kind: &str, key: &str, code: &str, text: Option<&str>, modifiers: u32, again: bool) -> R<()> { self.act("keyEvent", json!([kind, key, code, text, modifiers, again])).await.map(drop) }
    pub async fn add_init_script(&self, src: &str, world: u32) -> R<u64> { let s = src.to_string(); self.run(move |p| async move { let id = p.shared.next_id(); p.init_scripts.borrow_mut().push((id, s, world)); Ok(id) }).await }
    /// False when there is no such script
    pub async fn remove_init_script(&self, id: u64) -> R<bool> { self.run(move |p| async move { let mut l = p.init_scripts.borrow_mut(); let n = l.len(); l.retain(|s| s.0 != id); Ok(l.len() != n) }).await }
    pub async fn add_binding(&self, name: &str, world: Option<u32>) -> R<()> { let b = (name.to_string(), world); self.run(move |p| async move { if !p.bindings.borrow().contains(&b) { p.bindings.borrow_mut().push(b.clone()) } crate::frames::add_binding(&p.cur_frame(), &b.0, world); Ok(()) }).await }
    pub async fn remove_binding(&self, name: &str) -> R<()> { let n = name.to_string(); self.run(move |p| async move { p.bindings.borrow_mut().retain(|b| b.0 != n); Ok(()) }).await }
    pub async fn set_extra_headers(&self, h: Vec<(String, String)>) -> R<()> { for (k, v) in &h { rl_net::check_header(k, v)? } self.run(move |p| async move { *p.headers.borrow_mut() = h; crate::worker::refresh(&p); Ok(()) }).await }
    pub async fn set_user_agent(&self, ua: &str) -> R<()> { rl_net::check_header("user-agent", ua)?; let u = ua.to_string(); self.run(move |p| async move { *p.user_agent.borrow_mut() = if u.is_empty() { None } else { Some(u) }; crate::worker::refresh(&p); Ok(()) }).await }
    /// IANA name for this page, its frames and workers, from now on; None = as the context.
    pub async fn set_timezone(&self, name: Option<&str>) -> R<()> { let z = name.map(crate::timezone::check).transpose()?; self.run(move |p| async move { p.place.borrow_mut().timezone = z; p.moved(); Ok(()) }).await }
    /// Locale of Intl, and with it navigator.languages and Accept-Language unless `set_languages` says otherwise.
    pub async fn set_locale(&self, tag: Option<&str>) -> R<()> { let l = tag.map(crate::timezone::check_locale).transpose()?; self.run(move |p| async move { p.place.borrow_mut().locale = l; p.moved(); Ok(()) }).await }
    /// navigator.languages and Accept-Language, written like the header.
    pub async fn set_languages(&self, l: Option<&str>) -> R<()> { let l = l.map(String::from); self.run(move |p| async move { p.place.borrow_mut().languages = l; p.moved(); Ok(()) }).await }
    /// What the page is told about the device: platform, touch (points), screen, orientation. Null = the truth.
    pub async fn set_emulation(&self, v: Value) -> R<()> { self.run(move |p| async move { p.emulate.replace(v); p.emulated(); Ok(()) }).await }
    pub async fn set_media(&self, m: MediaPrefs) -> R<()> { self.run(move |p| async move { p.media.set(m); let f = p.cur_frame(); f.invalidate(); if f.has_js() { f.hook("media", |s| vec![v8::Boolean::new(s, m.print).into(), v8::Boolean::new(s, m.dark).into(), v8::Boolean::new(s, m.reduced_motion).into()]); } Ok(()) }).await }
    pub async fn set_viewport(&self, v: Viewport) -> R<()> { self.run(move |p| async move { p.viewport.set(v); let f = p.cur_frame(); f.invalidate(); f.hook("resize", |s| vec![v8::Integer::new(s, v.width as i32).into(), v8::Integer::new(s, v.height as i32).into(), v8::Number::new(s, v.device_scale_factor as f64).into(), v8::Boolean::new(s, v.mobile).into()]); crate::frames::refit(&f); Ok(()) }).await }
    pub async fn set_intercept(&self, patterns: Option<Vec<String>>) -> R<()> { self.run(move |p| async move { *p.intercept.borrow_mut() = patterns; crate::worker::refresh(&p); Ok(()) }).await }
    /// Pause at the head of each response whose URL matches: PageEvent::ResponsePaused.
    pub async fn set_intercept_responses(&self, patterns: Option<Vec<String>>) -> R<()> { self.run(move |p| async move { *p.hold.borrow_mut() = patterns; crate::worker::refresh(&p); Ok(()) }).await }
    /// Chooses files in an `<input type=file>`, as a user would.
    pub async fn set_files(&self, node: NodeId, files: Vec<UploadFile>) -> R<()> {
        self.run(move |p| async move {
            let f = p.cur_frame();
            { let d = f.dom.borrow(); if node as usize >= d.nodes.len() || d.tag(node) != "input" || !d.attr(node, "type").is_some_and(|t| t.eq_ignore_ascii_case("file")) { return Err(anyhow!("the element is not a file input")) } }
            f.hook("files", move |s| {
                let info = json!(files.iter().map(|f| json!([f.name, f.mime, f.modified])).collect::<Vec<_>>()).to_string();
                let mut a = vec![v8::Integer::new_from_unsigned(s, node).into(), crate::ops::js_str(s, &info).into()];
                for f in files { a.push(crate::ops::u8a(s, f.data)) }
                a
            });
            Ok(())
        }).await
    }
    /// False when no request of that number waits.
    pub fn resolve_request(&self, id: u64, a: InterceptAction) -> bool { let t = self.0.paused.lock().unwrap().remove(&id); t.is_some_and(|t| t.send(a).is_ok()) }
    /// Gives up every request that still waits for the server: a navigation leaves the page as it is, a page that loads ends with what it has.
    pub async fn stop_loading(&self) -> R<()> { self.run(|p| async move { p.stop.notify_waiters(); Ok(()) }).await }
    /// The client answers all dialogs itself, with `answer_dialog`.
    pub fn hold_dialogs(&self, on: bool) { self.set_dialog_rules([on.then_some(DialogRule::Ask); 4]) }
    /// For alert, confirm, prompt and beforeunload. None: the answer of `set_dialog_answer`, and beforeunload lets the page go.
    pub fn set_dialog_rules(&self, r: [Option<DialogRule>; 4]) { self.0.dialogs.set_rules(r) }
    /// Answers the open dialog; false when none is open.
    pub fn answer_dialog(&self, accept: bool, text: Option<String>) -> bool { self.0.ctx.inner.manners.set_answers(true); self.0.dialogs.answer((accept, text)) }
    /// Answer for the next dialog, whatever kind it is; only for that one.
    pub fn next_dialog(&self, accept: bool, text: Option<String>) { self.0.dialogs.set_next((accept, text)) }
    /// Kind and message of the dialog that waits for an answer.
    pub fn open_dialog(&self) -> Option<(String, String)> { self.0.dialogs.current() }
    /// Ends when a dialog waits for an answer.
    pub async fn dialog_opened(&self) { self.0.dialogs.wait_open().await }
    /// The user did something in the page: from now on its beforeunload handler may open a dialog.
    pub fn user_gesture(&self) { self.0.dialogs.touched.store(true, Ordering::Relaxed) }
    pub async fn set_dialog_answer(&self, accept: bool, text: Option<String>) -> R<()> { self.run(move |p| async move { *p.dialog.borrow_mut() = (accept, text); Ok(()) }).await }
    pub async fn response_body(&self, id: u64) -> R<bytes::Bytes> { self.run(move |p| async move { p.bodies.lock().unwrap().0.iter().find(|b| b.0 == id).map(|b| b.1.clone()).ok_or_else(|| anyhow!("No data found for resource with given identifier")) }).await }
    pub async fn frames(&self) -> R<Vec<FrameInfo>> { self.run(|p| async move { Ok(crate::frames::list(&p.cur_frame())) }).await }
    /// A script of the page runs and has not paused for so long.
    pub fn stuck(&self, d: Duration) -> bool { self.0.worker.thread.stuck(self.0.id, &self.0.worker.deadline, d) }
    /// Closes the page unless its beforeunload handler and the client want to keep it. A page that hangs cannot be asked.
    pub async fn try_close(&self) -> R<bool> { if self.stuck(Duration::from_secs(1)) { return self.close().await.map(|_| true) } self.run(|p| async move { let go = p.may_leave(); if go { p.close() } Ok(go) }).await }
    /// The page will be closed: ends its script at once. Before closing several pages tell all of them, they may share a thread.
    pub fn leave(&self) { self.0.leaving.ask(&self.0.worker.thread); self.0.dialogs.stop_asking() }
    pub async fn close(&self) -> R<()> { self.leave(); self.run(|p| async move { p.close(); Ok(()) }).await }
    /// Ends the script that runs on the thread of this page right now, within about 50 ms. The page stays usable.
    pub fn stop_script(&self) { let d = &self.0.worker.deadline; let t = d.load(Ordering::Relaxed); if t != 0 && t != u64::MAX { let _ = d.compare_exchange(t, 1, Ordering::Relaxed, Ordering::Relaxed); } }
}
fn frame_of(p: &PageInner, id: u32) -> R<Rc<crate::page::Frame>> { crate::frames::by_uid(&p.cur_frame(), id).ok_or_else(|| anyhow!("no frame with the number {id}")) }
fn world_of(id: &str) -> Option<u32> { id.split('.').next()?.parse().ok() }
/// The world a command is for, and the command for `hooks.remote`.
fn remote_cmd(c: RuntimeCmd) -> (u32, Value) {
    match c {
        RuntimeCmd::KeepCsp(c) => { let (w, mut v) = remote_cmd(*c); v["keepCsp"] = true.into(); (w, v) }
        RuntimeCmd::Evaluate { expression, return_by_value, await_promise, world } => (world, json!({"cmd":"Evaluate","expression":expression,"returnByValue":return_by_value,"awaitPromise":await_promise,"world":world})),
        RuntimeCmd::CallFunctionOn { function, this, args, return_by_value, await_promise, world } => (this.as_deref().and_then(world_of).unwrap_or(world), json!({"cmd":"CallFunctionOn","function":function,"this":this,"args":args,"returnByValue":return_by_value,"awaitPromise":await_promise,"world":world})),
        RuntimeCmd::GetProperties { object_id, own_only } => (world_of(&object_id).unwrap_or(0), json!({"cmd":"GetProperties","objectId":object_id,"ownOnly":own_only})),
        RuntimeCmd::ReleaseObject { object_id } => (world_of(&object_id).unwrap_or(0), json!({"cmd":"ReleaseObject","objectId":object_id})),
        RuntimeCmd::ResolveNode { node, world } => (world, json!({"cmd":"ResolveNode","node":node,"world":world})),
        RuntimeCmd::NodeForObject { object_id } => (world_of(&object_id).unwrap_or(0), json!({"cmd":"NodeForObject","objectId":object_id})),
    }
}
fn live_of(v: &Value) -> rl_dom::output::Live {
    let mut l = rl_dom::output::Live::default();
    let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
    for x in list("listeners") { if let (Some(n), Some(t)) = (x[0].as_u64(), x[1].as_str()) { l.listeners.insert(n as NodeId, t.split(' ').map(str::to_string).collect()); } }
    for x in list("fields") { if let Some(n) = x[0].as_u64() { let s = |i: usize| x[i].as_str().unwrap_or("").to_string(); l.fields.insert(n as NodeId, rl_dom::output::LiveField { value: s(1), shown: s(2), checked: x[3].as_bool() }); } }
    l
}
/// A name of KeyboardEvent.key, or one character
fn known_key(k: &str) -> R<()> {
    const NAMES: &[&str] = &["Enter", "Tab", "Escape", "Backspace", "Delete", "Insert", "Home", "End", "PageUp", "PageDown", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Shift", "Control", "Alt", "AltGraph", "Meta", "CapsLock", "NumLock", "ScrollLock", "ContextMenu", "Pause", "PrintScreen", "Clear", "Help", "Select", "Execute", "Cancel", "Undo", "Redo", "Copy", "Cut", "Paste", "Find", "Again", "Props", "Dead", "Unidentified", "AudioVolumeMute", "AudioVolumeDown", "AudioVolumeUp", "MediaPlayPause", "MediaTrackNext", "MediaTrackPrevious", "Process", "Fn", "BrowserBack", "BrowserForward", "BrowserHome", "BrowserRefresh", "BrowserSearch", "BrowserStop", "BrowserFavorites", "AudioVolumeUp", "AudioVolumeDown", "AudioVolumeMute", "MediaPlayPause", "MediaStop", "MediaTrackNext", "MediaTrackPrevious", "Space"];
    let f_key = k.strip_prefix('F').is_some_and(|n| !n.starts_with(['0', '+']) && n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)));
    if k.is_empty() { return Err(anyhow!("the name of the key is empty: there is no key \"\", nothing was pressed; keys are e.g. Enter, Tab, ArrowDown, a")) } if k.chars().count() == 1 || f_key || NAMES.contains(&k) { return Ok(()) }
    match NAMES.iter().find(|n| n.eq_ignore_ascii_case(k)) { Some(n) => Err(anyhow!("unknown key: there is no key \"{k}\", nothing was pressed; it is written {n}")), None => Err(anyhow!("unknown key: there is no key \"{k}\", nothing was pressed; keys are e.g. Enter, Tab, Escape, Space, ArrowDown, F5, a, Control+a")) }
}
