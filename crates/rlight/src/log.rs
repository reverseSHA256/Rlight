//! Page log on stderr. `--log-level` is the level of every area, `--log-filter` changes single areas.
use rl_agent::printable;
use rl_engine::{Page, PageEvent};
use std::{sync::{Arc, OnceLock, atomic::{AtomicUsize, Ordering}}, time::{Duration, Instant}};
use rl_engine::events::Receiver;
use tokio::sync::{broadcast::error::RecvError, mpsc};

const AREAS: [&str; 4] = ["console", "script", "net", "page"];
pub const LEVELS: [&str; 5] = ["off", "error", "warn", "info", "debug"];
const WARN: u8 = 2;
const INFO: u8 = 3;
const DEBUG: u8 = 4;
type Levels = [u8; AREAS.len()];

/// One part of `--log-filter`: `net=debug`, `net` or `-net` (hide), `+net` (show). None as area = all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rule { area: Option<usize>, level: Option<u8> }
pub fn rule(s: &str) -> Result<Rule, String> {
    let (show, rest) = match s.strip_prefix('+') { Some(r) => (true, r), None => (false, s.strip_prefix('-').unwrap_or(s)) };
    let (name, level) = match rest.split_once('=') {
        Some((n, l)) => (n, Some(LEVELS.iter().position(|x| *x == l).ok_or_else(|| format!("unknown level '{l}'; levels: {}", LEVELS.join(", ")))? as u8)),
        None => (rest, if show { None } else { Some(0) }),
    };
    let area = if name == "all" { None } else { Some(AREAS.iter().position(|a| *a == name).ok_or_else(|| format!("unknown area '{name}'; areas: {}, all", AREAS.join(", ")))?) };
    Ok(Rule { area, level })
}
/// Rules count from first to last.
fn levels(level: &str, rules: &[Rule]) -> Levels {
    let base = LEVELS.iter().position(|l| *l == level).unwrap_or(1) as u8;
    let mut out = [base; AREAS.len()];
    for r in rules { for (i, l) in out.iter_mut().enumerate() { if r.area.is_none_or(|a| a == i) { *l = r.level.unwrap_or(base) } } }
    out
}

type Watched = (Receiver<Arc<PageEvent>>, Levels);
static OPEN: AtomicUsize = AtomicUsize::new(0);
static HIDE: OnceLock<Box<dyn Fn(String) -> String + Send + Sync>> = OnceLock::new();
/// Every line goes through `f` before it is written: values that must not be seen are taken out there.
pub fn hide_with(f: impl Fn(String) -> String + Send + Sync + 'static) { let _ = HIDE.set(Box::new(f)); }
/// Logs every page from now on. Without anything to log nothing is set up.
pub fn install(level: &str, rules: &[Rule]) {
    let l = levels(level, rules);
    if l.iter().all(|l| *l < WARN) { return }
    // An own thread, so that the last lines still come out when the command is done.
    let (tx, mut rx) = mpsc::unbounded_channel::<Watched>();
    let _ = std::thread::Builder::new().name("rl-log".into()).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else { return };
        tokio::task::LocalSet::new().block_on(&rt, async move { while let Some((ev, l)) = rx.recv().await { tokio::task::spawn_local(watch(ev, l)); } });
    });
    rl_engine::on_new_page(Box::new(move |p: &Page| { OPEN.fetch_add(1, Ordering::Relaxed); let _ = tx.send((p.events(), l)); }));
}
/// Waits a moment for the lines of pages that were just closed.
pub fn finish() { let t = Instant::now(); while OPEN.load(Ordering::Relaxed) > 0 && t.elapsed() < Duration::from_millis(200) { std::thread::sleep(Duration::from_millis(2)) } }

async fn watch(mut ev: Receiver<Arc<PageEvent>>, l: Levels) {
    loop {
        match ev.recv().await {
            Ok(e) => { if let Some(s) = line(&e, &l) { let s = match HIDE.get() { Some(f) => f(s), None => s }; eprintln!("{}", printable(&rl_net::hide_passwords(&s))) } if matches!(*e, PageEvent::Closed) { break } }
            Err(RecvError::Lagged(n)) => eprintln!("[log] {n} events were lost"),
            Err(RecvError::Closed) => break,
        }
    }
    OPEN.fetch_sub(1, Ordering::Relaxed);
}
fn line(e: &PageEvent, [console, script, net, page]: &Levels) -> Option<String> {
    let when = |have: &u8, need: u8, s: &dyn Fn() -> String| (*have >= need).then(s);
    match e {
        PageEvent::Console { level, text, .. } => when(console, if level == "error" || level.starts_with("warn") { WARN } else { INFO }, &|| format!("[console.{level}] {text}")),
        PageEvent::Exception { text, stack, .. } => when(script, WARN, &|| format!("[exception] {}", stack.as_deref().unwrap_or(text))),
        PageEvent::RequestFailed { id, error, .. } => when(net, WARN, &|| format!("[request {id}] failed: {error}")),
        PageEvent::Response { id, url, status, .. } => when(net, DEBUG, &|| format!("[request {id}] {status} {url}")),
        PageEvent::Request { id, url, method, .. } => when(net, DEBUG, &|| format!("[request {id}] {method} {url}")),
        PageEvent::Navigated { url, .. } => when(page, INFO, &|| format!("[page] opened {url}")),
        PageEvent::Popup { url } => when(page, INFO, &|| format!("[page] popup {url}")),
        PageEvent::Dialog { kind, message, .. } => when(page, INFO, &|| format!("[page] {kind}: {message}")),
        PageEvent::Load => when(page, DEBUG, &|| "[page] load".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn l(level: &str, rules: &[&str]) -> Levels { levels(level, &rules.iter().map(|r| rule(r).unwrap()).collect::<Vec<_>>()) }
    #[test] fn filters() {
        assert_eq!(l("warn", &[]), [2, 2, 2, 2]);
        assert_eq!(l("error", &["net=debug", "script=off"]), [1, 0, 4, 1]);
        assert_eq!(l("debug", &["net", "-page"]), [4, 4, 0, 0]);
        assert_eq!(l("info", &["-all", "+console"]), [3, 0, 0, 0]);
        assert_eq!(l("info", &["+console", "-all"]), [0, 0, 0, 0]);
        for bad in ["", "-", "x", "net=", "net=loud", "=debug", "Net"] { assert!(rule(bad).is_err(), "{bad}") }
    }
    #[test] fn lines() {
        let e = PageEvent::Console { level: "log".into(), text: "hi".into(), world: rl_engine::MAIN_WORLD, args: vec![] };
        assert_eq!((line(&e, &[3, 0, 0, 0]).as_deref(), line(&e, &[2, 4, 4, 4])), (Some("[console.log] hi"), None));
        let e = PageEvent::RequestFailed { id: 7, error: "refused".into(), canceled: false };
        assert_eq!((line(&e, &[0, 0, 2, 0]).as_deref(), line(&e, &[4, 4, 1, 4])), (Some("[request 7] failed: refused"), None));
    }
}
