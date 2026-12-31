//! Dialogs that wait for the client.
use std::cell::Cell;

thread_local!(static OTHER: Cell<Option<v8::Global<v8::Context>>> = const { Cell::new(None) }; static SEEN: Cell<i32> = const { Cell::new(-1) });
/// Stands for confirm(): runs a script of another page before it returns, as a nested event loop would.
fn nested(s: &mut v8::PinScope, _a: v8::FunctionCallbackArguments, _r: v8::ReturnValue) {
    let c = OTHER.take().unwrap(); let c = v8::Local::new(s, &c); let s = &mut v8::ContextScope::new(s, c);
    run(s, "globalThis.n = 0; Promise.resolve().then(() => { n = 1 })"); s.perform_microtask_checkpoint(); SEEN.set(run(s, "n"));
}
fn run(s: &mut v8::PinScope, js: &str) -> i32 { let t = v8::String::new(s, js).unwrap(); v8::Script::compile(s, t, None).unwrap().run(s).unwrap().int32_value(s).unwrap_or(0) }

/// Why a page with an open dialog needs a thread of its own: when the dialog was opened after an `await`, V8 runs no
/// promise callbacks of any other page of the isolate until the dialog returns, so a nested event loop is no way out.
#[test]
fn v8_runs_no_promises_of_other_pages_while_a_dialog_is_open() {
    let iso = &mut rl_engine::script_isolate(); v8::scope!(let hs, iso);
    let (one, two) = (rl_engine::script_context(hs).unwrap(), rl_engine::script_context(hs).unwrap());
    let g = v8::Global::new(hs, two);
    let s = &mut v8::ContextScope::new(hs, one);
    let f = v8::Function::new(s, nested).unwrap(); let k = v8::String::new(s, "ask").unwrap(); one.global(s).set(s, k.into(), f.into());
    OTHER.set(Some(g.clone())); run(s, "ask()"); assert_eq!(SEEN.get(), 1, "opened by plain script");
    OTHER.set(Some(g)); run(s, "Promise.resolve().then(() => ask()); 0"); s.perform_microtask_checkpoint(); assert_eq!(SEEN.get(), 0, "opened after an await");
}

use rl_engine::*;
use serde_json::json;
use std::time::{Duration, Instant};
async fn page(c: &Context, html: &str) -> Page { let p = c.new_page(PageOptions::default()).await.unwrap(); p.goto("https://ex.com/", NavOptions { html: Some(html.into()), ..Default::default() }).await.unwrap(); p }
fn browser(budget: u64) -> Browser { Browser::new(BrowserConfig { workers: 1, script_budget: Duration::from_millis(budget), ..Default::default() }).unwrap() }

#[tokio::test(flavor = "multi_thread")]
async fn a_dialog_waits_without_using_up_the_script_budget_while_other_pages_run() {
    let b = browser(500); let c = b.default_context(); c.answers_dialogs(true);
    let (a, other) = (page(&c, "a").await, page(&c, "b").await); let _rx = a.events(); a.hold_dialogs(true);
    let (a2, job) = (a.clone(), a.clone()); let job = tokio::spawn(async move { job.eval("(async () => { await 1; const r = confirm('x'); let n = 0; while (n < 1e6) n++; return [r, n] })()").await });
    tokio::time::timeout(Duration::from_secs(5), a2.dialog_opened()).await.unwrap();
    assert_eq!(a.open_dialog(), Some(("confirm".into(), "x".into())));
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(tokio::time::timeout(Duration::from_secs(1), other.eval("(async () => { await 1; return 7 })()")).await.expect("other page stands still").unwrap(), json!(7));
    assert!(a.answer_dialog(false, None)); assert!(!a.answer_dialog(false, None));
    assert_eq!(job.await.unwrap().unwrap(), json!([false, 1_000_000]));
}
#[tokio::test(flavor = "multi_thread")]
async fn the_answer_for_the_next_dialog_counts_once() {
    let b = browser(5000); let p = page(&b.default_context(), "a").await;
    p.next_dialog(true, Some("t".into())); assert_eq!(p.eval("[prompt('a', 'd'), prompt('a', 'd')]").await.unwrap(), json!(["t", "d"]));
    p.next_dialog(false, None); assert_eq!(p.eval("alert(1); [confirm('a')]").await.unwrap(), json!([true]), "an alert uses it up");
}
#[tokio::test(flavor = "multi_thread")]
async fn a_closed_page_or_a_lost_client_ends_the_wait() {
    let b = browser(5000); let c = b.default_context(); c.answers_dialogs(true); let p = page(&c, "a").await; let _rx = p.events(); p.hold_dialogs(true);
    let q = p.clone(); let job = tokio::spawn(async move { q.eval("[confirm('a')]").await }); p.dialog_opened().await; let t = Instant::now();
    p.hold_dialogs(false); assert_eq!(job.await.unwrap().unwrap(), json!([true])); p.hold_dialogs(true);
    let q = p.clone(); let job = tokio::spawn(async move { q.eval("confirm('b')").await }); p.dialog_opened().await;
    p.close().await.unwrap(); let _ = job.await; assert!(t.elapsed() < Duration::from_secs(2));
}
#[tokio::test(flavor = "multi_thread")]
async fn beforeunload_can_keep_the_page() {
    let b = browser(5000); let p = page(&b.default_context(), "<title>one</title><script>onbeforeunload = () => 'stay'</script>").await;
    p.set_dialog_rules([None, None, None, Some(DialogRule::Dismiss)]);
    let go = || p.goto("data:text/html,<title>two</title>", NavOptions::default());
    p.user_gesture(); assert!(go().await.unwrap_err().to_string().contains("ERR_ABORTED")); assert!(!p.try_close().await.unwrap()); assert_eq!(p.title().await.unwrap(), "one");
    p.set_dialog_rules([None; 4]); go().await.unwrap(); assert_eq!(p.title().await.unwrap(), "two");
}

#[tokio::test(flavor = "multi_thread")]
async fn first_dialog_does_not_block_existing_pages() {
    let b = browser(5000);
    let c = b.default_context();
    let other = page(&c, "<title>ready</title>").await;
    let p = c.new_dialog_page(Default::default()).await.unwrap();
    let _events = p.events();
    p.hold_dialogs(true);
    let q = p.clone();
    let job = tokio::spawn(async move { q.eval("confirm('first')").await });
    tokio::time::timeout(Duration::from_secs(2), p.dialog_opened()).await.unwrap();
    let title = tokio::time::timeout(Duration::from_millis(500), other.title()).await.unwrap().unwrap();
    assert_eq!(title, "ready");
    assert!(p.answer_dialog(true, None));
    assert_eq!(job.await.unwrap().unwrap(), json!(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn unload_follows_pagehide_only_on_departure() {
    let b = browser(5000);
    let p = page(&b.default_context(), "<script>onbeforeunload=()=> 'stay'; onpagehide=e=>console.log('hide '+e.persisted); onunload=()=>console.log('left')</script>").await;
    let mut events = p.events();
    p.user_gesture();
    p.set_dialog_rules([None, None, None, Some(DialogRule::Dismiss)]);
    assert!(!p.try_close().await.unwrap());
    p.set_dialog_rules([None; 4]);
    p.goto("about:blank", NavOptions::default()).await.unwrap();
    let mut seen = vec![];
    while let Ok(e) = events.try_recv() {
        if let PageEvent::Console { text, .. } = &*e { seen.push(text.clone()); }
    }
    assert_eq!(seen, ["hide false", "left"]);
}
