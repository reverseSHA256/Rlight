//! Web workers. Each one has its own thread, isolate and event loop; inside it runs a `PageInner` without a
//! document, so timers, fetch, modules and sockets are the same code as in a page. A dedicated worker has one owner
//! (client 0). A shared worker has a client for every `SharedWorker` object made by the pages of its context.
use crate::{csp::{Csp, Trust, Use}, api::{InterceptAction, PageEvent, Viewport}, browser::{CtxInner, Shared}, frames, ops::{self, Cur}, page::{Bodies, Busy, Frame, PageInner, State, call_hook}, runtime::{self, Rt}};
use std::{cell::{Cell, RefCell}, collections::{BTreeMap, VecDeque}, future::Future, rc::Rc, sync::{Arc, Mutex, Weak, atomic::{AtomicI32, Ordering}}, task::{Context, Poll, Wake}, time::Duration};
use rustc_hash::FxHashMap;
use serde_json::Value;
use crate::events;
use tokio::sync::{Notify, mpsc, oneshot};
use url::Url;

/// Owner -> worker. The number is the client.
enum In {
    Message(i32, Vec<u8>),
    /// Always the first message.
    Connect(i32, mpsc::UnboundedSender<Out>, Outlet),
    Gone(i32),
    /// The client's page has new settings.
    Settings(i32, Outlet),
    /// `hooks.remote` for a DevTools client.
    Remote(Value, oneshot::Sender<anyhow::Result<Value>>),
}
/// Worker -> owner.
enum Out {
    Message(Vec<u8>),
    /// Uncaught exception inside the worker.
    Error(String),
    /// The worker's script could not be loaded.
    Failed(String),
    /// Nothing left to do after this many messages from the owner.
    Idle(u32),
}
/// Where the requests and events of a worker show up, and the request settings of that page.
#[derive(Clone)]
pub struct Outlet { pub events: events::Sender<Arc<PageEvent>>, pub paused: Arc<Mutex<FxHashMap<u64, oneshot::Sender<InterceptAction>>>>, pub bodies: Bodies, pub headers: Vec<(String, String)>, pub user_agent: Option<String>, pub hold: Option<Vec<String>>, pub intercept: Option<Vec<String>>, pub place: crate::timezone::Place, pub overrides: Option<Arc<rl_net::Overrides>>, pub loader: u64 }
/// Stopped by the owner?, and the isolate while there is one.
type Link = Arc<Mutex<(bool, Option<v8::IsolateHandle>)>>;
struct Client { tx: mpsc::UnboundedSender<Out>, outlet: Outlet, got: u32, told: Option<u32> }
/// The worker's end; set on the `PageInner` that runs inside a worker.
pub struct Inside { clients: RefCell<BTreeMap<i32, Client>>, outlet: RefCell<Outlet>, close: Notify, link: Link, shared: Option<(Key, u64)>, pub module: bool, pub label: String }
impl Inside {
    /// An uncaught error for the owner. False when there is no single owner to tell.
    pub fn report(&self, text: &str) -> bool { if self.shared.is_some() { return false } self.tell(|| Out::Error(text.into())); true }
    /// The heap is full: tell the owner and end.
    pub fn fail(&self, text: String) { self.report(&text); self.close.notify_one() }
    /// The owner stopped this worker.
    pub fn stopped(&self) -> bool { self.link.lock().unwrap().0 }
    pub fn is_shared(&self) -> bool { self.shared.is_some() }
    pub fn outlet<R>(&self, f: impl FnOnce(&Outlet) -> R) -> R { f(&self.outlet.borrow()) }
    fn tell(&self, m: impl Fn() -> Out) { for c in self.clients.borrow().values() { let _ = c.tx.send(m()); } }
    /// The page that has been connected for the longest time sees the worker's requests.
    fn choose(&self, page: &Rc<PageInner>) { if let Some(c) = self.clients.borrow().values().next() { *self.outlet.borrow_mut() = c.outlet.clone(); page.worker_settings(&c.outlet) } refresh(page) }
    /// New `SharedWorker` objects must not find this worker any more.
    fn unlist(&self, page: &PageInner) { if let Some((k, uid)) = &self.shared { let mut l = page.ctx.shared_workers.lock().unwrap(); if l.get(k).is_some_and(|e| e.uid == *uid) { l.remove(k); } } }
    /// Keeps the client list; gives back what the script has to see.
    fn sort(&self, page: &Rc<PageInner>, m: In) -> Option<In> {
        match m {
            In::Connect(id, tx, outlet) => { self.clients.borrow_mut().insert(id, Client { tx: tx.clone(), outlet: outlet.clone(), got: 0, told: None }); self.choose(page); return self.is_shared().then_some(In::Connect(id, tx, outlet)) }
            In::Gone(id) => { self.clients.borrow_mut().remove(&id); self.choose(page); return Some(In::Gone(id)) }
            In::Settings(id, o) => { if let Some(c) = self.clients.borrow_mut().get_mut(&id) { c.outlet = o } self.choose(page) }
            m => return Some(m),
        }
        None
    }
}
/// What a worker takes over from its owner.
pub struct Seed { pub shared: Arc<Shared>, pub ctx: Arc<CtxInner>, pub viewport: Viewport, /** policy for a script without a server of its own */ pub csp: Option<Arc<Csp>>, pub bypass_csp: bool }

/// A running worker. Dropping the last reference stops it, also in the middle of a script.
struct Core { tx: mpsc::UnboundedSender<In>, next: AtomicI32, isolate: Link, _stop: oneshot::Sender<()> }
impl Drop for Core { fn drop(&mut self) { let mut i = self.isolate.lock().unwrap(); i.0 = true; if let Some(h) = i.1.take() { h.terminate_execution(); } } }
/// The owner's end: one client of a worker.
pub struct Handle { core: Arc<Core>, client: i32, posted: Cell<u32>, busy: RefCell<Option<Busy>>, /// number for DevTools clients
    target: Option<(u64, events::Sender<Arc<PageEvent>>)> }
impl Drop for Handle { fn drop(&mut self) {
    if self.client != 0 { let _ = self.core.tx.send(In::Gone(self.client)); }
    if let Some((id, tx)) = &self.target { let _ = tx.send(Arc::new(PageEvent::WorkerStopped { id: *id })); }
} }
/// Origin, script address, name.
type Key = (String, String, String);
pub struct Entry { uid: u64, module: bool, core: Weak<Core> }
/// The shared workers of a browser context.
pub type Registry = Mutex<FxHashMap<Key, Entry>>;

const MAX_WORKERS: usize = 64;

/// `url` is what to load, `seen` the address the worker sees (they differ for blob: workers).
pub struct Ask { pub id: i32, pub url: String, pub module: bool, pub seen: String, pub name: String, pub shared: bool }
pub fn start(c: &Cur, a: Ask) {
    let (page, frame, world, id) = (c.page.clone(), c.frame.clone(), c.world, a.id);
    let (otx, mut orx) = mpsc::unbounded_channel();
    // the pages see dedicated workers as targets; a worker's own workers and shared workers are not shown
    let target = (!a.shared && page.worker.get().is_none()).then(|| (page.shared.next_id(), page.events.clone()));
    if let Some((id, _)) = &target { page.emit(|| PageEvent::WorkerStarted { id: *id, url: a.seen.clone(), name: a.name.clone() }) }
    let r = if page.skips(rl_net::ResourceKind::Worker) { Err("loading of workers is switched off".into()) } else if world == crate::MAIN_WORLD && Url::parse(&a.seen).is_ok_and(|u| !frame.csp_url(Use::Worker, &u, &Trust::default(), None)) { Err(format!("{}: net::ERR_BLOCKED_BY_CSP", a.seen)) } else if frame.workers.borrow().len() >= MAX_WORKERS { Err(format!("a page can run at most {MAX_WORKERS} workers")) } else { connect(&page, &frame, a, &otx) };
    match r {
        Ok((core, client)) => { frame.workers.borrow_mut().insert((world, id), Handle { core, client, posted: Cell::new(0), busy: RefCell::new(Some(frame.busy())), target }); }
        Err(e) => { let _ = otx.send(Out::Failed(e)); if let Some((id, _)) = target { page.emit(|| PageEvent::WorkerStopped { id }) } }
    }
    drop(otx);
    let weak = Rc::downgrade(&frame); let failed = (!frame.workers.borrow().contains_key(&(world, id))).then(|| frame.busy()); drop(frame);
    tokio::task::spawn_local(async move {
        let _failed = failed; // the page waits for the bad news
        while let Some(o) = orx.recv().await {
            let Some(frame) = weak.upgrade() else { return };
            let (kind, data) = match o {
                Out::Idle(n) => { let b = frame.workers.borrow().get(&(world, id)).filter(|h| h.posted.get() == n).and_then(|h| h.busy.borrow_mut().take()); drop(b); continue }
                Out::Message(b) => ("message", Ok(b)), Out::Error(t) => ("error", Err(t)), Out::Failed(t) => ("failed", Err(t)),
            };
            if kind != "failed" && !frame.workers.borrow().contains_key(&(world, id)) { return }
            let _ = frame.js(world, |s, h| { let d = match data { Ok(b) => ops::u8a(s, b), Err(t) => ops::js_str(s, &t) }; let v = [v8::Integer::new(s, id).into(), ops::js_str(s, kind), d]; call_hook(s, h, "worker", &v, &page); });
        }
        // the worker ended by itself
        if let Some(f) = weak.upgrade() { let h = f.workers.borrow_mut().remove(&(world, id)); drop(h); }
    });
}
/// Starts a worker, or finds the shared one that already runs.
fn connect(page: &Rc<PageInner>, frame: &Rc<Frame>, a: Ask, otx: &mpsc::UnboundedSender<Out>) -> Result<(Arc<Core>, i32), String> {
    let hello = |core: &Arc<Core>| { let n = core.next.fetch_add(1, Ordering::Relaxed); core.tx.send(In::Connect(n, otx.clone(), page.outlet(frame.loader))).ok().map(|_| n) };
    if !a.shared { let core = spawn(page, frame.csp.get(), a, None)?; let n = hello(&core).ok_or("the worker did not start")?; return Ok((core, n)) }
    let origin = match frame.origin() { o if o == "null" => format!("null {} {} {}", page.id, frame.tree.uid, frame.loader), o => o };
    let (key, uid, module) = ((origin, a.seen.clone(), a.name.clone()), page.shared.next_id(), a.module);
    let mut l = page.ctx.shared_workers.lock().unwrap();
    let there = l.get(&key).and_then(|e| Some((e.core.upgrade()?, e.module)));
    if let Some((core, m)) = there {
        if m != module { return Err(format!("{}: this shared worker already runs with another type", a.seen)) }
        if let Some(n) = hello(&core) { return Ok((core, n)) }
    }
    l.retain(|_, e| e.core.strong_count() > 0);
    let core = spawn(page, frame.csp.get(), a, Some((key.clone(), uid)))?; let n = hello(&core).ok_or("the worker did not start")?;
    l.insert(key, Entry { uid, module, core: Arc::downgrade(&core) }); Ok((core, n))
}
fn spawn(page: &Rc<PageInner>, csp: Option<Arc<Csp>>, a: Ask, shared: Option<(Key, u64)>) -> Result<Arc<Core>, String> {
    let (tx, mut rx) = mpsc::unbounded_channel(); let (stop, stopped) = oneshot::channel::<()>(); let isolate: Link = Default::default();
    let core = Arc::new(Core { tx, next: AtomicI32::new(shared.is_some() as i32), isolate: isolate.clone(), _stop: stop });
    let seed = Seed { shared: page.shared.clone(), ctx: page.ctx.clone(), viewport: page.viewport.get(), csp: if a.url.starts_with("data:") { csp } else { None }, bypass_csp: page.bypass_csp.get() }; let seen = Url::parse(&a.seen).map_err(|e| e.to_string())?;
    std::thread::Builder::new().name("rl-webworker".into()).stack_size(8 << 20).spawn(move || {
        let cfg = &seed.shared.cfg; let rt = Rc::new(Rt::new(cfg.script_budget, cfg.heap_limit_mb, seed.shared.code()).gc(&cfg.gc));
        { let mut i = isolate.lock().unwrap(); if i.0 { return } i.1 = rt.isolate().map(|i| i.thread_safe_handle()); }
        let trt = match tokio::runtime::Builder::new_current_thread().enable_all().build() { Ok(t) => t, Err(e) => { if let Some(In::Connect(_, tx, _)) = rx.blocking_recv() { let _ = tx.send(Out::Failed(format!("no event loop for the worker: {e}"))); } return } };
        let set = tokio::task::LocalSet::new(); let (rt2, link) = (rt.clone(), isolate.clone());
        set.block_on(&trt, async move {
            let Some(In::Connect(n, tx, outlet)) = rx.recv().await else { return };
            let inside = Inside { clients: Default::default(), outlet: RefCell::new(outlet.clone()), close: Notify::new(), link, shared, module: a.module, label: a.name };
            let page = PageInner::for_worker(seed, rt2, inside, seen, &outlet); let frame = page.cur_frame(); let me = page.worker.get().unwrap();
            let early = me.sort(&page, In::Connect(n, tx, outlet)).into_iter().collect();
            tokio::select! { biased; _ = stopped => {} _ = me.close.notified() => {} _ = live(&page, &frame, a.url, a.module, early, rx) => {} }
            me.unlist(&page); frame.kill();
        });
        drop(set); // tasks hold V8 handles: they go before the isolate
        isolate.lock().unwrap().1 = None; drop(rt);
    }).map_err(|e| format!("no thread for the worker: {e}"))?;
    Ok(core)
}
/// Load and run the worker's script.
async fn load(frame: &Rc<Frame>, url: &str, module: bool) -> Result<(), String> {
    let mut seen = frame.url.borrow().clone(); let t = frame.load_text(url, "Worker", None).await.map_err(|e| format!("{seen}: {e}"))?;
    if let Ok(u) = Url::parse(&t.url) { if matches!(u.scheme(), "http" | "https") { if u.origin() != seen.origin() { return Err(format!("{seen}: redirected to another origin")) } seen = u; *frame.url.borrow_mut() = seen.clone(); } }
    if module { crate::modules::script_type(&t.mime).map_err(|e| format!("{seen}: {e}"))?; if let Some(p) = frame.module(seen.as_str(), &seen, Some(t.text), rl_net::Credentials::SameOrigin).await? { frame.module_done(p).await } Ok(()) } else { frame.classic(rl_dom::NIL, &t.text, seen.as_str(), false); Ok(()) }
}
/// The life of a worker: load, run, then answer messages.
async fn live(page: &Rc<PageInner>, frame: &Rc<Frame>, url: String, module: bool, mut early: VecDeque<In>, mut rx: mpsc::UnboundedReceiver<In>) {
    let me = page.worker.get().unwrap();
    // pages may come and go while the script is on its way
    let r = { let l = load(frame, &url, module); tokio::pin!(l); loop { tokio::select! { r = &mut l => break r, m = rx.recv() => { let Some(m) = m else { return }; early.extend(me.sort(page, m)) } } } };
    if let Err(e) = r { me.unlist(page); while let Ok(m) = rx.try_recv() { me.sort(page, m); } me.tell(|| Out::Failed(e.clone())); return }
    frame.state.set(State::Loaded);
    loop {
        while let Some(m) = early.pop_front() { handle(page, frame, me, m) }
        let n = page.notify.notified(); tokio::pin!(n); n.as_mut().enable();
        if rx.is_empty() && frame.quiet() { for c in me.clients.borrow_mut().values_mut() { if c.told != Some(c.got) { c.told = Some(c.got); let _ = c.tx.send(Out::Idle(c.got)); } } }
        tokio::select! { m = rx.recv() => { let Some(m) = m else { return }; early.extend(me.sort(page, m)) } _ = &mut n => {} }
    }
}
fn handle(page: &Rc<PageInner>, frame: &Rc<Frame>, me: &Inside, m: In) {
    // clients are the numbers from 0 down for the script; its own workers count up from 1
    let tell = |id: i32, kind: &str, b: Vec<u8>| frame.hook("worker", |s| vec![v8::Integer::new(s, -id).into(), ops::js_str(s, kind), ops::u8a(s, b)]);
    match m {
        In::Message(id, b) => { if let Some(c) = me.clients.borrow_mut().get_mut(&id) { c.got += 1 } tell(id, "message", b) }
        In::Connect(id, ..) => { let _ = frame.js(0, |_, _| ()); tell(id, "connect", vec![]) }
        In::Gone(id) => tell(id, "gone", vec![]),
        In::Remote(cmd, tx) => { let p = page.clone(); tokio::task::spawn_local(async move { let _ = tx.send(p.remote(0, cmd).await); }); }
        In::Settings(..) => {}
    }
}
pub fn post(c: &Cur, id: i32, b: Vec<u8>) {
    if let (true, Some(w)) = (id <= 0, c.page.worker.get()) { if let Some(o) = w.clients.borrow().get(&-id) { let _ = o.tx.send(Out::Message(b)); } return }
    if let Some(h) = c.frame.workers.borrow().get(&(c.world, id)) { h.posted.set(h.posted.get() + 1); h.busy.borrow_mut().get_or_insert_with(|| c.frame.busy()); let _ = h.core.tx.send(In::Message(h.client, b)); }
}
/// `soon`: a worker is about to end itself; from now on no new page may connect to it.
pub fn stop(c: &Cur, id: i32, soon: bool) {
    if let (0, Some(w)) = (id, c.page.worker.get()) { w.unlist(&c.page); if !soon { w.close.notify_one() } return }
    let h = c.frame.workers.borrow_mut().remove(&(c.world, id)); drop(h);
}
/// Tells the running workers of a page about its new request settings.
pub fn refresh(page: &Rc<PageInner>) { for f in frames::all(&page.cur_frame()) { for h in f.workers.borrow().values() { let _ = h.core.tx.send(In::Settings(h.client, page.outlet(f.loader))); } } }
/// Runs a DevTools command inside a worker of this page.
pub async fn remote(page: Rc<PageInner>, target: u64, cmd: Value) -> anyhow::Result<Value> {
    let (tx, rx) = oneshot::channel(); let mut cmd = Some((cmd, tx));
    for f in frames::all(&page.cur_frame()) { for h in f.workers.borrow().values() { if h.target.as_ref().is_some_and(|t| t.0 == target) { if let Some((c, tx)) = cmd.take() { let _ = h.core.tx.send(In::Remote(c, tx)); } } } }
    drop(cmd); rx.await.map_err(|_| anyhow::anyhow!("the worker has ended"))?
}
/// Waits on this thread, without its event loop, until the future is done or `stopped` says so.
fn wait_here<F: Future>(f: F, stopped: impl Fn() -> bool) -> Option<F::Output> {
    struct Me(std::thread::Thread); impl Wake for Me { fn wake(self: Arc<Self>) { self.0.unpark() } }
    let w = Arc::new(Me(std::thread::current())).into(); let mut cx = Context::from_waker(&w); let f = tokio::task::unconstrained(f); tokio::pin!(f);
    loop { if let Poll::Ready(r) = f.as_mut().poll(&mut cx) { return Some(r) } if stopped() { return None } std::thread::park_timeout(Duration::from_millis(100)) }
}
/// importScripts: the worker owns its thread, so it can wait here for the network.
pub fn import_script(s: &mut v8::PinScope, c: &Cur, url: &str) {
    let Some(me) = c.page.worker.get() else { ops::throw(s, "InvalidStateError", "importScripts is only for workers"); return };
    // waiting is not script time
    if Url::parse(url).is_ok_and(|u| !c.frame.csp_url(Use::ScriptElem, &u, &Trust::default(), None)) { return ops::throw(s, "NetworkError", &format!("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '{url}' failed to load: net::ERR_BLOCKED_BY_CSP")) }
    let was = c.page.rt.deadline.swap(0, Ordering::Relaxed); let t0 = runtime::now_ms();
    let got = wait_here(c.frame.load_text(url, "Script", None), || me.stopped()).unwrap_or_else(|| Err("request stopped".into()));
    c.page.rt.deadline.store(was + (runtime::now_ms() - t0), Ordering::Relaxed);
    let got = got.and_then(|t| crate::integrity::script_refused("", &t).map_or(Ok(t), Err));
    match got { Ok(t) => { runtime::run_classic(&c.page.rt, s, &t.text, url, 0, false); } Err(e) => ops::throw(s, "NetworkError", &format!("Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at '{url}' failed to load: {e}")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waits_for_another_thread() {
        let (tx, rx) = oneshot::channel(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(20)); let _ = tx.send(7); });
        assert_eq!(wait_here(rx, || false), Some(Ok(7)));
    }
    #[test]
    fn gives_up_when_stopped() { let (_tx, rx) = oneshot::channel::<()>(); assert!(wait_here(rx, || true).is_none()); }
    /// Inside a tokio task every channel read costs budget, and an empty budget would never be filled up again here.
    #[test]
    fn waits_often_inside_one_task() {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async { tokio::spawn(async { for i in 0..500 { let (tx, rx) = oneshot::channel(); let _ = tx.send(i); assert_eq!(wait_here(rx, || false), Some(Ok(i))); } }).await.unwrap() });
    }
}
