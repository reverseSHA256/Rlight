//! V8 set-up: snapshot, one isolate per worker thread, compiled-script cache, script watchdog.
use crate::ops;
use rustc_hash::FxHashMap;
use std::{borrow::Cow, cell::{Cell, RefCell, RefMut}, hash::{BuildHasher, RandomState}, sync::{Arc, Mutex, Once, OnceLock, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}}, time::{Duration, Instant}};

static FLAGS: OnceLock<String> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
/// Flags for V8; they count only when given before the first script runs. An error for one that V8 does not know.
pub fn set_v8_flags(f: &str) -> anyhow::Result<()> {
    if STARTED.load(Ordering::Relaxed) || FLAGS.set(f.into()).is_err() { return Ok(()) }
    anyhow::ensure!(!f.contains('\0'), "a V8 flag has a zero byte");
    let l = v8::V8::set_flags_from_command_line(std::iter::once("rlight").chain(f.split_whitespace()).map(String::from).collect());
    match l.get(1) { Some(x) => Err(anyhow::anyhow!("--v8-flags: V8 does not know {x}")), None => Ok(()) }
}
/// Why `src` is no script; None when it can run.
pub fn syntax_error(src: &str) -> Option<String> {
    let mut iso = script_isolate(); v8::scope!(let hs, &mut iso);
    let ctx = script_context(hs)?; let scope = &mut v8::ContextScope::new(hs, ctx); v8::tc_scope!(let tc, scope);
    let text = v8::String::new(tc, src)?;
    if v8::Script::compile(tc, text, None).is_some() { return None }
    Some(tc.exception().map_or_else(|| "it cannot be compiled".into(), |e| crate::js_text::shown(tc, e)))
}
pub fn init_v8() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        STARTED.store(true, Ordering::Relaxed);
        // V8 158 leaves the stop check out of a loop with an unrolled loop inside, such as while(1) new Array(100).fill(1):
        // nothing could end such a page. So no unrolling.
        v8::V8::set_flags_from_string("--stack-size=900 --initial-old-space-size=4 --max-semi-space-size=1 --no-turboshaft-loop-unrolling");
        if let Some(f) = FLAGS.get() { v8::V8::set_flags_from_string(f) }
        let p = v8::new_default_platform(4, false).make_shared();
        v8::V8::initialize_platform(p);
        v8::V8::initialize();
    });
}
include!(concat!(env!("OUT_DIR"), "/js_files.rs")); // JS_FILES: &[(&str, &str)], EMBEDDED: Option<&[u8]>

fn refs() -> Cow<'static, [v8::ExternalReference]> {
    let lazy = v8::ExternalReference { pointer: lazy_getter() as *mut std::ffi::c_void };
    ops::table().into_iter().map(|(_, f)| v8::ExternalReference { function: f }).chain([lazy]).collect::<Vec<_>>().into()
}
fn lazy_getter() -> v8::AccessorNameGetterCallback { use v8::MapFnTo; lazy_class.map_fn_to() }
/// Makes the value of a name in `rl.i.lazyNames` when a script reads it for the first time. V8 then keeps it as a plain property.
fn lazy_class<'s>(scope: &mut v8::PinScope<'s, '_>, name: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<v8::Value>) {
    // the window can belong to another frame than the script
    let Some(ctx) = args.holder().get_creation_context(scope) else { return }; let scope = &mut v8::ContextScope::new(scope, ctx);
    let Some(c) = ops::cur() else { return }; let own = crate::frames::own(scope, c); let c = own.as_ref().unwrap_or(c);
    let Some(hooks) = c.frame.hooks(scope, c.world) else { return };
    if let Some(v) = crate::page::call_hook(scope, hooks, "lazyClass", &[name.into()], &c.page) { rv.set(v) }
}
/// Built-in functions that common pages use. They are in the snapshot as ready code; the others are compiled at their first use,
/// because loading all of them costs more. A line is a file and the text around the start of a function, see tools/common-functions.mjs.
static HOT: &str = include_str!("common_functions.txt");
static HOT_FOUND: AtomicUsize = AtomicUsize::new(0);
/// Where the functions of the list start in a file, counted like V8 does. One that was edited since is left out.
fn hot(name: &str, src: &str) -> Vec<i32> {
    const BEFORE: usize = 24;
    HOT.lines().filter_map(|l| l.split_once(' ')).filter(|l| l.0 == name).filter_map(|l| serde_json::from_str::<String>(l.1).ok()).filter(|t| !t.is_empty())
        .filter_map(|t| src.find(&t)).map(|i| (if src.is_ascii() { i } else { src[..i].encode_utf16().count() } + BEFORE) as i32).collect()
}
struct Hot { at: rustc_hash::FxHashSet<i32>, found: Cell<usize> }
impl Hot {
    /// Lets V8 ask for each function whether to compile it now. `Source` has the two fields of V8 for that, but no way to set them.
    fn give(&self, s: &mut v8::script_compiler::Source) {
        const { assert!(size_of::<v8::script_compiler::Source>() == 13 * size_of::<usize>()) }
        extern "C" fn wanted(at: i32, hot: *mut std::ffi::c_void) -> bool { let h = unsafe { &*(hot as *const Hot) }; let y = h.at.contains(&at); if y { h.found.set(h.found.get() + 1) } y }
        let f = s as *mut v8::script_compiler::Source as *mut usize;
        unsafe { *f.add(8) = wanted as *const () as usize; *f.add(9) = self as *const Hot as usize }
    }
}
/// The snapshot holds a context with all web APIs. Context data 0 = the `rl` object.
pub fn build_snapshot() -> Vec<u8> {
    let mut iso = v8::Isolate::snapshot_creator(Some(refs()), None);
    {
        v8::scope!(let hs, &mut iso);
        let ctx = v8::Context::new(hs, Default::default());
        let bare = v8::Context::new(hs, Default::default());
        let scope = &mut v8::ContextScope::new(hs, ctx);
        let rl = v8::Object::new(scope);
        let op = v8::Object::new(scope);
        for (n, f) in ops::table() {
            let t = v8::FunctionTemplate::builder_raw(f).constructor_behavior(v8::ConstructorBehavior::Throw).build(scope);
            let g = t.get_function(scope).unwrap(); let k = ops::key(scope, n);
            op.set(scope, k, g.into());
        }
        for (n, v) in [("op", op), ("hooks", v8::Object::new(scope)), ("i", v8::Object::new(scope))] { let k = ops::key(scope, n); rl.set(scope, k, v.into()); }
        // No prototype: a getter that a page puts on Object.prototype would get these objects as `this`
        let null = v8::null(scope).into(); for n in ["op", "hooks", "i"] { let k = ops::key(scope, n); if let Some(Ok(o)) = rl.get(scope, k).map(v8::Local::<v8::Object>::try_from) { assert_eq!(o.set_prototype(scope, null), Some(true)) } } rl.set_prototype(scope, null);
        let global = ctx.global(scope);
        for (name, src) in JS_FILES {
            v8::tc_scope!(let tc, scope);
            const HEAD: &str = "(function(rl,globalThis){";
            let text = v8::String::new(tc, &format!("{HEAD}{src}\n}})")).unwrap();
            let nm = ops::js_str(tc, &format!("rlight:{name}"));
            let org = v8::ScriptOrigin::new(tc, nm, 0, 0, false, 0, None, false, false, false, None);
            let mut s = v8::script_compiler::Source::new(text, Some(&org));
            let hot = Hot { at: hot(name, src).into_iter().map(|a| a + HEAD.len() as i32).collect(), found: Cell::new(0) };
            hot.give(&mut s);
            let ok = v8::script_compiler::compile_unbound_script(tc, &mut s, v8::script_compiler::CompileOptions::ConsumeCompileHints, v8::script_compiler::NoCacheReason::NoReason)
                .and_then(|u| u.bind_to_current_context(tc).run(tc)).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok())
                .and_then(|f| f.call(tc, global.into(), &[rl.into(), global.into()]));
            HOT_FOUND.fetch_add(hot.found.get(), Ordering::Relaxed);
            if ok.is_none() {
                let m = tc.stack_trace().map(|s| s.to_rust_string_lossy(tc)).or_else(|| tc.exception().map(|e| crate::js_text::shown(tc, e))).unwrap_or_default();
                let line = tc.message().and_then(|m| m.get_line_number(tc)).unwrap_or(0);
                eprintln!("rlight: built-in script {name} failed at line {line}: {m}");
            }
        }
        let k = ops::key(scope, "i"); let i = rl.get(scope, k).and_then(|i| v8::Local::<v8::Object>::try_from(i).ok()).unwrap(); let k = ops::key(scope, "lazyNames");
        if let Some(Ok(l)) = i.get(scope, k).map(v8::Local::<v8::Array>::try_from) { for n in 0..l.length() {
            let n: v8::Local<v8::Name> = l.get_index(scope, n).unwrap().try_into().unwrap(); let none = v8::undefined(scope).into();
            assert_eq!(global.set_lazy_data_property_with_data(scope, n, lazy_class, none, v8::PropertyAttribute::DONT_ENUM, v8::SideEffectType::HasSideEffect, v8::SideEffectType::HasSideEffect), Some(true));
        } }
        i.delete(scope, k.into());
        scope.set_default_context(ctx);
        let i = scope.add_context_data(ctx, rl);
        assert_eq!(i, 0);
        assert_eq!(scope.add_context(bare), BARE);
    }
    iso.create_blob(v8::FunctionCodeHandling::Keep).expect("snapshot").to_vec()
}
/// Snapshot index of a context with plain JavaScript only: no web APIs, no native ops.
const BARE: usize = 0;
/// An isolate for automation scripts. All isolates of a process share V8's read-only heap, so they must all start
/// from the same snapshot: mixing in one without it aborts the process.
pub fn script_isolate() -> v8::OwnedIsolate {
    init_v8();
    v8::Isolate::new(v8::Isolate::create_params().snapshot_blob(v8::StartupData::from(snapshot())).external_references(refs()))
}
pub fn script_context<'s>(scope: &v8::PinScope<'s, '_, ()>) -> Option<v8::Local<'s, v8::Context>> { v8::Context::from_snapshot(scope, BARE, Default::default()) }
/// Changes whenever the built-in JS or the native table changes. Raise the number when the layout of the snapshot changes.
/// The system is part of it: V8 ends the program when it gets a snapshot of another one, as in a build for Windows on a Mac.
pub fn snapshot_key() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    1u32.hash(&mut h);
    for (n, s) in JS_FILES { n.hash(&mut h); s.hash(&mut h) }
    for (n, _) in ops::table() { n.hash(&mut h) }
    HOT.hash(&mut h);
    (std::env::consts::OS, std::env::consts::ARCH).hash(&mut h);
    3u8.hash(&mut h); // raise when `build_snapshot` itself changes
    v8::V8::get_version().hash(&mut h);
    h.finish()
}
/// Blob file = 8 byte key + V8 data. An outdated embedded blob is ignored and rebuilt in memory.
pub fn snapshot() -> &'static [u8] {
    static S: OnceLock<Cow<'static, [u8]>> = OnceLock::new();
    S.get_or_init(|| {
        if let Some(e) = EMBEDDED { if e.len() > 8 && e[..8] == snapshot_key().to_le_bytes() {
            let d = &e[8..]; if v8::StartupData::from(d).is_valid() { return Cow::Borrowed(d) } } }
        Cow::Owned(build_snapshot())
    })
}
/// How many functions of the list V8 met while it built the snapshot, and how many the list has.
pub fn common_functions() -> (usize, usize) { (HOT_FOUND.load(Ordering::Relaxed), HOT.lines().count()) }
pub fn snapshot_file() -> Vec<u8> {
    init_v8(); let mut v = snapshot_key().to_le_bytes().to_vec(); v.extend(build_snapshot());
    let (found, all) = common_functions();
    if found * 10 < all * 8 { eprintln!("note: only {found} of the {all} functions in common_functions.txt were found, pages start slower; run tools/common-functions.mjs") }
    v
}

/// Compiled scripts, for all threads. The first look at a script only notes it: with one page nobody would use a copy of its code.
/// The second one makes the copy, the next ones use it.
#[derive(Default)]
pub struct CodeCache(Mutex<FxHashMap<u64, Option<Arc<Vec<u8>>>>>);
impl CodeCache {
    /// The code of a script, and whether to `keep` it after the script is compiled.
    pub fn look(&self, h: u64) -> (Option<Arc<Vec<u8>>>, bool) {
        let mut m = self.0.lock().unwrap(); if let Some(c) = m.get(&h) { return (c.clone(), c.is_none()) }
        if m.len() >= 1024 { m.clear() } m.insert(h, None); (None, false)
    }
    pub fn keep(&self, h: u64, code: &[u8]) { self.0.lock().unwrap().insert(h, Some(Arc::new(code.to_vec()))); }
}
/// Keyed hash (random per process), so a page cannot aim for collisions with another page's script.
pub fn source_hash(url: &str, src: &str) -> u64 { static R: OnceLock<RandomState> = OnceLock::new(); R.get_or_init(RandomState::new).hash_one((url, src)) }

pub struct Rt {
    iso: RefCell<Option<v8::OwnedIsolate>>, // made on first use, or by `warm`
    spare: RefCell<Option<v8::Global<v8::Context>>>,
    guard: Box<Guard>, // after `iso`: V8 calls it until the isolate is gone
    heap_mb: usize, dead: Cell<u32>, live: Cell<u32>, gc_floor: usize, quiet: usize,
    pub scripts: RefCell<FxHashMap<u64, v8::Global<v8::UnboundScript>>>,
    pub code: Arc<CodeCache>,
    pub deadline: Arc<AtomicU64>, // ms since EPOCH, 0 = idle
    /// The watchdog stopped a script. V8 itself has forgotten it when the script has unwound.
    pub stopped: Arc<AtomicBool>,
    /// For the threads that may stop a script here.
    pub thread: Arc<crate::stop_script::Thread>,
    /// Number of the running script. | It was stopped because others waited.
    pub scripts_run: Cell<u64>, pub held_up: Cell<bool>,
    pub budget: Duration,
    pub depth: Cell<u32>,
}
fn epoch() -> Instant { static E: OnceLock<Instant> = OnceLock::new(); *E.get_or_init(Instant::now) }
pub fn now_ms() -> u64 { epoch().elapsed().as_millis() as u64 + 1 }
type Watched = (v8::IsolateHandle, Arc<AtomicU64>, Arc<AtomicBool>, Arc<crate::stop_script::Thread>);
static WATCHED: Mutex<Vec<Watched>> = Mutex::new(Vec::new());
fn watch(w: Watched) {
    static ONCE: Once = Once::new();
    WATCHED.lock().unwrap().push(w);
    ONCE.call_once(|| { std::thread::Builder::new().name("rl-watchdog".into()).spawn(|| loop {
        std::thread::sleep(Duration::from_millis(50));
        let n = now_ms();
        WATCHED.lock().unwrap().retain(|(h, d, s, th)| { let t = d.load(Ordering::Relaxed); if t == u64::MAX { return false } if t != 0 && n > t { s.store(true, Ordering::Relaxed); h.terminate_execution(); } else if t != 0 { th.share(n) } true });
    }).ok(); });
}
/// V8 stores pointers in 4 bytes here, so the heaps of all isolates together lie in one block of 4 GB, and V8 ends the process
/// when that is used up. So the limits of all isolates together stay below this; the rest is for gaps and for `UNWIND`.
/// An isolate starts with a small limit and takes more when it needs it. What is not in use goes back when a page closes.
const ALL_HEAPS: usize = 3000 << 20;
const FIRST: usize = 64 << 20;
/// Room for a stopped script to unwind.
const UNWIND: usize = 64 << 20;
/// Room for the longest text of V8, 2^29 letters of two bytes, in one piece.
const LONGEST: usize = 1100 << 20;
/// What one isolate took from the purse.
#[derive(Default)]
struct Share(Cell<usize>);
impl std::ops::Deref for Share { type Target = Cell<usize>; fn deref(&self) -> &Cell<usize> { &self.0 } }
impl Drop for Share { fn drop(&mut self) { PURSE.give(self.get()) } }
struct Purse(AtomicUsize);
static PURSE: Purse = Purse(AtomicUsize::new(0));
impl Purse {
    /// The first limit of an isolate: smaller when many of them are there. It is always given.
    /// V8 collects garbage before it asks for more, so the limit lies above `quiet`, the size below which it must not.
    fn open(&self, max: usize, quiet: usize) -> usize {
        let left = ALL_HEAPS.saturating_sub(self.0.load(Ordering::Relaxed));
        let n = FIRST.min(left / 16).max((quiet / 2 * 3).min(left / 4)).max(MIN_HEAP_MB << 20).min(max); self.0.fetch_add(n, Ordering::Relaxed); n
    }
    /// Up to `want` more bytes; None when less than `least` is left.
    fn take(&self, want: usize, least: usize) -> Option<usize> {
        let mut got = 0;
        self.0.try_update(Ordering::Relaxed, Ordering::Relaxed, |t| { got = want.min(ALL_HEAPS.saturating_sub(t)); (got >= least).then_some(t + got) }).ok().map(|_| got)
    }
    fn give(&self, n: usize) { self.0.fetch_sub(n, Ordering::Relaxed); }
}
/// Watches the V8 heap of one isolate. V8 calls it on the thread that runs the scripts.
#[derive(Default)]
struct Guard {
    iso: Cell<Option<v8::UnsafeRawIsolatePtr>>, handle: std::cell::OnceCell<v8::IsolateHandle>, max: usize,
    running: Cell<bool>, full: Cell<bool>, raised: Cell<Option<usize>>,
    /// taken from the purse; the first limit; the purse was empty
    share: Share, first: Cell<usize>, shared_out: Cell<bool>,
}
impl Guard {
    fn used(&self) -> usize { self.iso.get().map_or(usize::MAX, |mut p| unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut_unchecked(&mut p) }.get_heap_statistics().used_heap_size()) }
    fn check(&self) {
        let Some(mut p) = self.iso.get() else { return };
        let s = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut_unchecked(&mut p) }.get_heap_statistics();
        // V8 itself gives up at about 90%, after many slow collections. Buffers that do not go through `Buffers`
        // (resizable ones) count as external memory.
        if s.used_heap_size() < self.max / 10 * 9 && s.external_memory() < self.max.saturating_mul(3) { return }
        self.shared_out.set(false); self.stop();
    }
    fn stop(&self) { if self.running.get() { self.full.set(true); if let Some(h) = self.handle.get() { h.terminate_execution(); } } }
}
unsafe extern "C" fn near_heap_limit(data: *mut std::ffi::c_void, current: usize, initial: usize) -> usize {
    // V8 also calls this when it could not get memory for an ArrayBuffer. The heap is small then and the script goes on.
    let g = unsafe { &*(data as *const Guard) };
    // One object can be larger than all the rest: V8 joins the parts of a long text in one piece. It ends the process when there is
    // no room for that before the call, or when the heap is above the new limit after it.
    let used = g.used();
    if used < current / 2 { g.raised.set(Some(initial)); return current + LONGEST }
    let over = used.saturating_sub(current);
    if current < g.max {
        let left = g.max - current;
        if let Some(n) = PURSE.take(current.max(over + UNWIND).min(left), (4 << 20).max(over).min(left)) { g.share.set(g.share.get() + n); if n > over { return current + n } }
        else { g.shared_out.set(true); g.stop(); }
    } else { g.check(); }
    g.raised.set(Some(initial));
    // V8 ends the process unless the limit goes up.
    current + over + UNWIND
}
/// After each full collection: what is left is in use.
unsafe extern "C" fn after_gc(_: v8::UnsafeRawIsolatePtr, _: v8::GCType, _: v8::GCCallbackFlags, data: *mut std::ffi::c_void) { unsafe { &*(data as *const Guard) }.check() }
/// ArrayBuffer memory lies outside the V8 heap, so it has its own limit: twice the heap limit per isolate.
/// Above it the script gets a RangeError.
struct Buffers { used: AtomicUsize, max: usize }
fn layout(len: usize) -> Option<std::alloc::Layout> { std::alloc::Layout::from_size_align(len.max(1), 16).ok() }
impl Buffers {
    unsafe fn take(&self, len: usize, alloc: unsafe fn(std::alloc::Layout) -> *mut u8) -> *mut std::ffi::c_void {
        let Some(l) = layout(len) else { return std::ptr::null_mut() };
        if self.used.fetch_add(len, Ordering::Relaxed).saturating_add(len) <= self.max { let p = unsafe { alloc(l) }; if !p.is_null() { return p.cast() } }
        self.used.fetch_sub(len, Ordering::Relaxed);
        std::ptr::null_mut()
    }
}
unsafe extern "C" fn buf_zeroed(b: &Buffers, len: usize) -> *mut std::ffi::c_void { unsafe { b.take(len, std::alloc::alloc_zeroed) } }
unsafe extern "C" fn buf_raw(b: &Buffers, len: usize) -> *mut std::ffi::c_void { unsafe { b.take(len, std::alloc::alloc) } }
unsafe extern "C" fn buf_free(b: &Buffers, p: *mut std::ffi::c_void, len: usize) {
    if p.is_null() { return }
    if let Some(l) = layout(len) { unsafe { std::alloc::dealloc(p.cast(), l) } b.used.fetch_sub(len, Ordering::Relaxed); }
}
unsafe extern "C" fn buf_drop(b: *const Buffers) { drop(unsafe { Box::from_raw(b as *mut Buffers) }) }
/// V8 cannot start with much less.
pub const MIN_HEAP_MB: usize = 16;
fn buffers(heap_mb: usize) -> v8::UniqueRef<v8::Allocator> {
    static V: v8::RustAllocatorVtable<Buffers> = v8::RustAllocatorVtable { allocate: buf_zeroed, allocate_uninitialized: buf_raw, free: buf_free, drop: buf_drop, max_allocation_size: None };
    let b = Box::into_raw(Box::new(Buffers { used: AtomicUsize::new(0), max: (heap_mb.max(MIN_HEAP_MB) << 20).saturating_mul(2) }));
    unsafe { v8::new_rust_allocator(b, &V) }
}
unsafe extern "C" fn on_reject(msg: v8::PromiseRejectMessage) {
    v8::callback_scope!(unsafe scope, &msg);
    let Some(c) = ops::cur() else { return };
    let p = v8::Global::new(scope, msg.get_promise());
    match msg.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => { if let Some(v) = msg.get_value() { let v = v8::Global::new(scope, v); let w = crate::frames::own(scope, c).filter(|o| std::rc::Rc::ptr_eq(&o.frame, &c.frame)).map_or(c.world, |o| o.world); c.frame.rejected.borrow_mut().push((p, v, w)) } }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => c.frame.rejected.borrow_mut().retain(|x| x.0 != p),
        _ => {}
    }
}
impl Rt {
    pub fn new(budget: Duration, heap_mb: usize, code: Arc<CodeCache>) -> Self {
        Rt { iso: RefCell::new(None), spare: RefCell::new(None), guard: Box::new(Guard { max: heap_mb.max(MIN_HEAP_MB) << 20, ..Default::default() }), gc_floor: 0, quiet: 0, heap_mb, dead: Cell::new(0), live: Cell::new(0), scripts: Default::default(), code, deadline: Arc::new(AtomicU64::new(0)), stopped: Default::default(), thread: Default::default(), scripts_run: Cell::new(0), held_up: Cell::new(false), budget, depth: Cell::new(0) }
    }
    /// Closed pages do not make V8 collect garbage while the heap is smaller than this.
    pub fn gc(mut self, o: &crate::api::GcOptions) -> Self {
        self.gc_floor = (o.request_min_mb as usize) << 20; self.quiet = self.gc_floor.max((o.auto_min_mb.unwrap_or(0) as usize) << 20); self
    }
    /// Starts V8 and makes the context of the next page, for a page that waits for its server. Nothing when V8 runs already.
    pub fn warm(&self) {
        if !matches!(self.iso.try_borrow(), Ok(i) if i.is_none()) { return }
        let Some(mut iso) = self.isolate() else { return };
        v8::scope!(let hs, &mut *iso);
        let c = v8::Context::new(hs, Default::default()); *self.spare.borrow_mut() = Some(v8::Global::new(hs, c));
    }
    /// The context that `warm` made, once.
    pub fn spare(&self) -> Option<v8::Global<v8::Context>> { self.spare.borrow_mut().take() }
    /// The isolate, started when needed. None while a script is running on this thread.
    pub fn isolate(&self) -> Option<RefMut<'_, v8::OwnedIsolate>> {
        let mut g = self.iso.try_borrow_mut().ok()?;
        if g.is_none() { *g = Some(self.start()) }
        RefMut::filter_map(g, |g| g.as_mut()).ok()
    }
    fn start(&self) -> v8::OwnedIsolate {
        init_v8();
        let first = PURSE.open(self.guard.max, self.quiet); self.guard.share.set(first); self.guard.first.set(first);
        let params = v8::Isolate::create_params().snapshot_blob(v8::StartupData::from(snapshot())).external_references(refs()).heap_limits(0, first).array_buffer_allocator(buffers(self.heap_mb));
        let mut iso = v8::Isolate::new(params);
        iso.set_promise_reject_callback(on_reject);
        iso.set_modify_code_generation_from_strings_callback(crate::csp_frame::code_from_text); iso.set_allow_wasm_code_generation_callback(crate::csp_frame::wasm);
        iso.set_host_import_module_dynamically_callback(crate::modules::dynamic_import);
        iso.set_host_initialize_import_meta_object_callback(crate::modules::import_meta);
        self.guard.iso.set(Some(unsafe { iso.as_raw_isolate_ptr() })); let _ = self.guard.handle.set(iso.thread_safe_handle());
        let _ = self.thread.engine.set(iso.thread_safe_handle());
        iso.add_near_heap_limit_callback(near_heap_limit, self.guard_ptr());
        iso.add_gc_epilogue_callback(after_gc, self.guard_ptr(), v8::GCType::kGCTypeMarkSweepCompact);
        watch((iso.thread_safe_handle(), self.deadline.clone(), self.stopped.clone(), self.thread.clone()));
        iso
    }
    fn guard_ptr(&self) -> *mut std::ffi::c_void { &*self.guard as *const Guard as *mut _ }
    /// Did the script that just ran fill the heap?
    pub fn heap_full(&self) -> bool { self.guard.full.get() }
    /// The heaps of all pages together were too large, not this one alone.
    pub fn heaps_shared_out(&self) -> bool { self.guard.shared_out.get() }
    /// Call it after a script, when no isolate is borrowed. True when the script filled the heap: close its page.
    pub fn settle_heap(&self) -> bool {
        let full = self.guard.full.replace(false);
        if full { self.dead.set(u32::MAX) } // the memory is needed at once
        else if self.guard.raised.take().is_some() { self.restore_limit(self.guard.share.get()) }
        full
    }
    fn restore_limit(&self, limit: usize) {
        let Ok(mut g) = self.iso.try_borrow_mut() else { return }; let Some(i) = g.as_mut() else { return };
        i.remove_near_heap_limit_callback(near_heap_limit, limit); i.add_near_heap_limit_callback(near_heap_limit, self.guard_ptr());
        // V8 keeps a higher limit when more is in use.
        let (had, now) = (self.guard.share.get(), i.get_heap_statistics().heap_size_limit().max(self.guard.first.get()));
        if now < had { PURSE.give(had - now); self.guard.share.set(now) }
    }
    /// A context was made; `context_gone` takes it back.
    pub fn context_made(&self) { self.live.set(self.live.get() + 1) }
    /// A page was closed: tell V8, so that it frees the memory of old pages early.
    pub fn context_gone(&self) {
        self.live.set(self.live.get().saturating_sub(1));
        let Ok(mut g) = self.iso.try_borrow_mut() else { return }; let Some(i) = g.as_mut() else { return };
        i.context_disposed_notification(v8::ContextDependants::NoDependants);
        // V8 waits very long before it frees closed pages: ask for it.
        if self.dead.get() < collect_after(self.live.get()) { self.dead.set(self.dead.get() + 1); return }
        if self.dead.get() != u32::MAX && self.gc_floor > 0 && i.get_heap_statistics().used_heap_size() < self.gc_floor { return }
        let full = self.dead.replace(0) == u32::MAX;
        // When V8 was already marking, the first collection only ends that and keeps what the closed page held. The next
        // page would be blamed for a full heap then.
        for _ in 0..if full { 2 } else { 1 } { i.memory_pressure_notification(v8::MemoryPressureLevel::Critical); i.memory_pressure_notification(v8::MemoryPressureLevel::None); }
        drop(g);
        if self.guard.raised.take().is_some() || self.guard.share.get() > self.guard.first.get() { self.restore_limit(self.guard.first.get()) }
    }
    /// Ends the running script. Call it on the thread of the script.
    pub fn stop(&self) { self.stopped.store(true, Ordering::Relaxed); if let Some(h) = self.thread.engine.get() { h.terminate_execution(); } }
    /// Move the end of the running script closer.
    pub fn limit(&self, left: Duration) { let t = now_ms() + left.as_millis() as u64; if self.deadline.load(Ordering::Relaxed) > t { self.deadline.store(t, Ordering::Relaxed) } }
    /// Stop the clock of the running script while it waits for a person; `resume` gives it the time that was left.
    pub fn pause(&self) -> Option<u64> { let t = self.deadline.swap(0, Ordering::Relaxed); (t != 0).then(|| t.saturating_sub(now_ms()).max(1)) }
    pub fn resume(&self, left: Option<u64>) { if let Some(l) = left { self.deadline.store(now_ms() + l, Ordering::Relaxed) } }
    pub fn arm(&self) { if self.depth.get() == 0 { self.guard.running.set(true); self.scripts_run.set(self.scripts_run.get() + 1); let n = now_ms(); self.thread.since.store(n, Ordering::Relaxed); self.deadline.store(n + self.budget.as_millis() as u64, Ordering::Relaxed) } self.depth.set(self.depth.get() + 1) }
    pub fn disarm(&self) { self.depth.set(self.depth.get() - 1); if self.depth.get() == 0 { self.guard.running.set(false); self.deadline.store(0, Ordering::Relaxed) } }
}
impl Drop for Rt { fn drop(&mut self) { self.scripts.borrow_mut().clear(); self.deadline.store(u64::MAX, Ordering::Relaxed) } }

/// How many closed pages wait for the next collection. A collection walks everything that is still open, so with many
/// open pages it has to free more to be worth it. Otherwise the CPU time of a page grows with the number of open pages.
fn collect_after(live: u32) -> u32 { live.saturating_mul(2).max(1) }

/// Compile (through the per-isolate and the shared cache) and run a classic script. `foreign`: of another origin that did not
/// allow this page to read it. V8 marks the errors of such a script, see `mutedError`.
pub fn run_classic<'s>(rt: &Rt, scope: &mut v8::PinScope<'s, '_>, src: &str, url: &str, line: i32, foreign: bool) -> Option<v8::Local<'s, v8::Value>> {
    use v8::script_compiler as sc;
    let big = src.len() > 1024;
    let h = if big { source_hash(url, src) ^ foreign as u64 } else { 0 };
    if big { if let Some(u) = rt.scripts.borrow().get(&h) { let u = v8::Local::new(scope, u); return u.bind_to_current_context(scope).run(scope) } }
    let text = v8::String::new(scope, src)?;
    let nm = ops::js_str(scope, url);
    let org = v8::ScriptOrigin::new(scope, nm, line, 0, !foreign, 0, None, foreign, false, false, None);
    if !big { return v8::Script::compile(scope, text, Some(&org))?.run(scope) }
    let (cached, keep) = rt.code.look(h);
    let unbound = match &cached {
        Some(c) => { let mut s = sc::Source::new_with_cached_data(text, Some(&org), sc::CachedData::new(c)); sc::compile_unbound_script(scope, &mut s, sc::CompileOptions::ConsumeCodeCache, sc::NoCacheReason::NoReason)? }
        None => { let mut s = sc::Source::new(text, Some(&org)); sc::compile_unbound_script(scope, &mut s, sc::CompileOptions::NoCompileOptions, sc::NoCacheReason::NoReason)? }
    };
    { let g = v8::Global::new(scope, unbound); let mut m = rt.scripts.borrow_mut(); if m.len() >= 256 { m.clear() } m.insert(h, g); }
    let r = unbound.bind_to_current_context(scope).run(scope);
    if keep && let Some(c) = unbound.create_code_cache() { rt.code.keep(h, &c) }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_warm_engine_has_one_context_ready() {
        let rt = Rt::new(Duration::from_secs(1), 64, Default::default());
        assert!(rt.spare().is_none());
        rt.warm(); assert!(rt.spare().is_some() && rt.spare().is_none());
        rt.warm(); assert!(rt.spare().is_none(), "V8 runs already");
    }
    #[test] fn a_script_is_copied_at_its_second_look() {
        let c = CodeCache::default();
        assert_eq!(c.look(7), (None, false)); // one page: no copy
        assert_eq!(c.look(7), (None, true));
        c.keep(7, b"code");
        assert_eq!(c.look(7), (Some(Arc::new(b"code".to_vec())), false));
        assert_eq!(c.look(8), (None, false));
    }
    #[test] fn collections_grow_rarer_with_open_pages() {
        assert_eq!([0, 1, 3, 4, 13].map(collect_after), [1, 2, 6, 8, 26]);
        assert_eq!(collect_after(u32::MAX), u32::MAX); // no overflow
    }
}
