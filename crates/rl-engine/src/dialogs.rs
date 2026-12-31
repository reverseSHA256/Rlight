//! alert, confirm, prompt and the beforeunload question, and who answers them.
//!
//! Page script stands still while a dialog is open, and V8 cannot run other pages of the same isolate in the
//! meantime (tests/dialogs.rs shows it). So a page may wait long only when it has its thread to itself:
//! - The thread of a page that opens a waiting dialog takes no new pages.
//! - Once the client has answered a dialog, new pages of that browser context get their own thread.
//! - With other pages on the thread, and for a client that has not answered yet, the wait is short.
//! - A client that let a dialog run out is not asked again until it tries to answer one.
use crate::{api::{DialogRule, PageEvent}, browser, ops::Cur};
use std::{sync::{Mutex, MutexGuard, atomic::{AtomicBool, AtomicU8, Ordering::Relaxed}, mpsc}, time::{Duration, Instant}};
use tokio::sync::Notify;

/// Accept or not, and the text for a prompt.
pub type Answer = (bool, Option<String>);
const SHORT: Duration = Duration::from_secs(3);
const LONG: Duration = Duration::from_secs(300);

/// What is known about the client of a browser context.
#[derive(Default)]
pub struct Manners(AtomicU8);
impl Manners {
    const ANSWERS: u8 = 1;
    const SILENT: u8 = 2;
    pub fn answers(&self) -> bool { self.0.load(Relaxed) == Self::ANSWERS }
    fn silent(&self) -> bool { self.0.load(Relaxed) == Self::SILENT }
    pub fn set_answers(&self, on: bool) { self.0.store(if on { Self::ANSWERS } else { 0 }, Relaxed) }
    /// Only a client that never answered counts as silent.
    fn ran_out(&self) { let _ = self.0.compare_exchange(0, Self::SILENT, Relaxed, Relaxed); }
}

struct Open { kind: String, message: String, tx: mpsc::Sender<Answer> }
/// Shared by the page on its thread and the handles of the client, which must reach it while the thread waits.
#[derive(Default)]
pub struct Dialogs { rules: Mutex<[Option<DialogRule>; 4]>, next: Mutex<Option<Answer>>, open: Mutex<Option<Open>>, opened: Notify, /** the user has clicked or typed in this document */ pub touched: AtomicBool }
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
fn slot(kind: &str) -> usize { match kind { "alert" => 0, "confirm" => 1, "prompt" => 2, _ => 3 } }
impl Dialogs {
    pub fn set_rules(&self, r: [Option<DialogRule>; 4]) { *lock(&self.rules) = r; if !r.contains(&Some(DialogRule::Ask)) { self.release() } }
    pub fn set_next(&self, a: Answer) { *lock(&self.next) = Some(a) }
    /// False when no dialog is open.
    pub fn answer(&self, a: Answer) -> bool { lock(&self.open).take().is_some_and(|o| o.tx.send(a).is_ok()) }
    pub fn current(&self) -> Option<(String, String)> { lock(&self.open).as_ref().map(|o| (o.kind.clone(), o.message.clone())) }
    /// Nobody will answer any more.
    pub fn release(&self) { *lock(&self.open) = None; }
    pub fn stop_asking(&self) { *lock(&self.rules) = Default::default(); self.release() }
    pub async fn wait_open(&self) { loop { let n = self.opened.notified(); tokio::pin!(n); n.as_mut().enable(); if lock(&self.open).is_some() { return } n.await } }
}

/// Called by page script; returns when the dialog is closed.
pub fn ask(c: &Cur, kind: &str, message: String, default: String) -> Answer {
    c.page.proof.note(|s| s.dialog(kind, &message));
    let (p, d, manners) = (&c.page, &c.page.dialogs, &c.page.ctx.manners);
    let rule = lock(&d.rules)[slot(kind)]; let next = lock(&d.next).take();
    let wait = next.is_none() && rule == Some(DialogRule::Ask) && !manners.silent() && p.events.receiver_count() > 0;
    let rx = wait.then(|| { let (tx, rx) = mpsc::channel(); *lock(&d.open) = Some(Open { kind: kind.into(), message: message.clone(), tx }); rx });
    p.emit(|| PageEvent::Dialog { kind: kind.into(), message, default: default.clone() });
    let told = rx.and_then(|rx| {
        d.opened.notify_waiters();
        let alone = browser::keep_thread(&p.shared); let from = Instant::now(); let budget = p.rt.pause();
        let r = rx.recv_timeout(if !alone { Duration::from_millis(150) } else if manners.answers() { LONG } else { SHORT });
        if matches!(r, Err(mpsc::RecvTimeoutError::Timeout)) && alone { manners.ran_out() }
        d.release(); p.rt.resume(budget); if let Some(t) = p.js_until.get() { p.js_until.set(Some(t + from.elapsed())) }
        r.ok()
    });
    let a = next.or(told).unwrap_or_else(|| match rule { Some(DialogRule::Accept) => (true, None), Some(DialogRule::Dismiss) => (false, None), _ if kind == "beforeunload" => (true, None), _ => p.dialog.borrow().clone() });
    if kind != "alert" { p.proof.note(|s| s.answered(a.0)) }
    p.emit(|| PageEvent::DialogClosed { kind: kind.into(), accepted: a.0, text: (kind == "prompt" && a.0).then(|| a.1.clone().unwrap_or(default)) });
    a
}
