//! Closing a page ends the script that runs in it, and only that one. No network.
use rl_engine::*;
use std::time::{Duration, Instant};

fn browser() -> Browser { Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap() }
async fn page(b: &Browser, html: &str) -> Page {
    let p = b.new_page(PageOptions::default()).await.unwrap();
    p.goto("https://ex.com/", NavOptions { html: Some(html.into()), ..Default::default() }).await.unwrap(); p
}
/// Closes a page in which `js` runs. The other page has the same thread and engine.
async fn close_during(js: &str) {
    let b = browser(); let other = page(&b, "<script>var n=41</script>").await; let p = page(&b, "<p>x</p>").await;
    let (q, js) = (p.clone(), js.to_string()); let running = tokio::spawn(async move { q.eval(&js).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let t = Instant::now(); let r = tokio::time::timeout(Duration::from_secs(5), p.close()).await;
    assert!(matches!(r, Ok(Ok(()))) && t.elapsed() < Duration::from_secs(1), "{r:?} after {:?}", t.elapsed());
    let _ = running.await.unwrap(); // ends in every case: with a value when the script itself came to its end
    assert_eq!(other.eval("++n").await.unwrap(), 42);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn endless_loop() { close_during("while(1);").await }
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn endless_microtasks() { close_during("(function f(){Promise.resolve().then(f)})()").await }
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn endless_alert() { close_during("for(;;)alert('hi')").await }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_script_of_another_page_is_left_alone() {
    let b = browser(); let long = page(&b, "<p>a</p>").await; let p = page(&b, "<p>b</p>").await;
    let l = long.clone(); let running = tokio::spawn(async move { l.eval("const e=Date.now()+600;while(Date.now()<e);'whole'").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    p.close().await.unwrap();
    assert_eq!(running.await.unwrap().unwrap(), "whole");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endless_unload_handler_does_not_hold_up_the_close() {
    let b = browser(); let p = page(&b, "<script>addEventListener('pagehide',()=>{while(1);})</script>").await; let other = page(&b, "<script>var n=41</script>").await;
    let t = Instant::now(); p.close().await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert_eq!(other.eval("++n").await.unwrap(), 42);
}
