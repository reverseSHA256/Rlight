//! Scripts that are stopped from another thread.
//! - A page that is being closed: its script ends at once, those of other pages on the same thread go on.
//! - Tabs of a DevTools client share threads. When a command of one tab waits for the script of another, that script has
//!   `TURN` of processor time left. A script that the client itself asked for is not cut, and without a waiting command
//!   nothing changes.
//!
//! The one who asks is on another thread and cannot know which page runs right now. So V8 is only asked to call `look`,
//! which runs on the thread of the page, between two steps of the script, and sees whose script it is.
use crate::ops;
use rustc_hash::FxHashMap;
use std::{cell::Cell, sync::{Arc, Mutex, OnceLock, atomic::{AtomicU8, AtomicU64, Ordering::{Relaxed, SeqCst}}}, time::Duration};

const CLOSING: u8 = 1;
const CUT: u8 = 2;
const LAST_WORDS: u8 = 3;
/// What was asked for before the close may still run this long, unless a script had to be stopped.
pub const REST: Duration = Duration::from_millis(200);
/// For the handlers of `pagehide` and `unload`, all together.
pub const LAST: Duration = Duration::from_secs(1);

/// What other threads may know about the scripts of one worker thread.
#[derive(Default)]
pub struct Thread { /** once the engine has started */ pub engine: OnceLock<v8::IsolateHandle>, /** whose script runs or ran last */ pub page: AtomicU64, /** when it began, see `runtime::now_ms` */ pub since: AtomicU64,
    /// Commands of tabs that share this thread, by page, that have no answer yet.
    asked: Mutex<FxHashMap<u64, usize>> }
/// How long a script may go on while others wait, in processor time: a busy computer does not make it shorter.
const TURN: Duration = Duration::from_secs(5);
/// Scripts that end sooner than this are never looked at.
const SOON: u64 = 200;
pub struct Asked(Arc<Thread>, u64);
impl Drop for Asked { fn drop(&mut self) { let mut m = self.0.asked.lock().unwrap(); if let Some(n) = m.get_mut(&self.1) { *n -= 1; if *n == 0 { m.remove(&self.1); } } } }
impl Thread {
    /// A command for this page is on its way; until the result is dropped it has no answer.
    pub fn ask(self: &Arc<Self>, page: u64) -> Asked { *self.asked.lock().unwrap().entry(page).or_default() += 1; Asked(self.clone(), page) }
    fn others_wait(&self) -> bool { let p = self.page.load(Relaxed); self.asked.lock().unwrap().keys().any(|k| *k != p) }
    /// Called by the watchdog now and then while a script runs.
    pub fn share(&self, now: u64) { if now.saturating_sub(self.since.load(Relaxed)) >= SOON && self.others_wait() { if let Some(h) = self.engine.get() { h.request_interrupt(turn, std::ptr::null_mut()); } } }
    /// The script of this page has not paused for so long. `deadline`: that of the thread, 0 while no script runs.
    pub fn stuck(&self, page: u64, deadline: &AtomicU64, d: Duration) -> bool {
        self.page.load(Relaxed) == page && deadline.load(Relaxed) != 0 && crate::runtime::now_ms().saturating_sub(self.since.load(Relaxed)) >= d.as_millis() as u64
    }
}

#[derive(Default)]
pub struct Leaving(AtomicU8);
impl Leaving {
    /// Stops the script of this page if one runs. Call it from any thread.
    pub fn ask(&self, t: &Thread) {
        if self.0.compare_exchange(0, CLOSING, SeqCst, SeqCst).is_ok() { if let Some(h) = t.engine.get() { h.request_interrupt(look, std::ptr::null_mut()); } }
    }
    pub fn asked(&self) -> bool { matches!(self.0.load(SeqCst), CLOSING | CUT) }
    /// No more scripts, because one was stopped.
    pub fn cut(&self) -> bool { self.0.load(SeqCst) == CUT }
    pub fn was_cut(&self) { let _ = self.0.compare_exchange(CLOSING, CUT, SeqCst, SeqCst); }
    /// The page closes now and its last handlers run.
    pub fn last_words(&self) { self.0.store(LAST_WORDS, SeqCst) }
}
unsafe extern "C" fn look(_: v8::UnsafeRawIsolatePtr, _: *mut std::ffi::c_void) {
    if let Some(c) = ops::cur() && c.page.leaving.asked() { c.page.rt.stop() }
}
/// Processor time of this thread.
fn used() -> Duration {
    #[cfg(unix)] { let mut t: libc::timespec = unsafe { std::mem::zeroed() }; unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }; Duration::new(t.tv_sec as u64, t.tv_nsec as u32) }
    #[cfg(windows)] {
        unsafe extern "system" { fn GetCurrentThread() -> *mut std::ffi::c_void; fn GetThreadTimes(t: *mut std::ffi::c_void, made: *mut [u32; 2], ended: *mut [u32; 2], kernel: *mut [u32; 2], user: *mut [u32; 2]) -> i32; }
        let mut t = [[0u32; 2]; 4]; let [a, b, k, u] = &mut t; unsafe { GetThreadTimes(GetCurrentThread(), a, b, k, u); }
        let n = |v: [u32; 2]| (v[1] as u64) << 32 | v[0] as u64; Duration::from_nanos((n(t[2]) + n(t[3])) * 100)
    }
    #[cfg(not(any(unix, windows)))] { Duration::from_millis(crate::runtime::now_ms()) }
}
// The script that others were first seen waiting for, and the processor time then.
thread_local!(static WAITED: Cell<(u64, Duration)> = const { Cell::new((0, Duration::ZERO)) });
unsafe extern "C" fn turn(_: v8::UnsafeRawIsolatePtr, _: *mut std::ffi::c_void) {
    let Some(c) = ops::cur() else { return }; let (rt, now) = (&c.page.rt, used());
    if c.page.asking() || !rt.thread.others_wait() { return }
    let (script, from) = WAITED.get();
    if script != rt.scripts_run.get() { WAITED.set((rt.scripts_run.get(), now)) } else if now.saturating_sub(from) >= TURN { rt.held_up.set(true); rt.stop() }
}
