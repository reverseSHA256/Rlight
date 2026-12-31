//! WebMCP inside the real engine, no network.
use rl_engine::*;
use serde_json::json;
use std::time::Duration;

const S: Duration = Duration::from_secs(5);
async fn page(url: &str, html: &str) -> Page {
    let b = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap();
    let p = b.new_page(PageOptions::default()).await.unwrap();
    p.goto(url, NavOptions { html: Some(html.into()), ..Default::default() }).await.unwrap(); p
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listed_called_and_stopped() {
    let p = page("https://ex.com/", "<script>const r=(name,execute)=>document.modelContext.registerTool({name,description:'d',execute});r('add',i=>i.a+i.b);r('wait',(i,o)=>new Promise(()=>o.signal.onabort=()=>window.stopped=1));r('big',()=>'x'.repeat(17e6))</script>").await;
    let l = p.tools().await.unwrap(); assert_eq!(l.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["add", "wait", "big"]); assert_eq!(l[0].origin, "https://ex.com");
    let r = p.call_tool("add", json!({"a": 1, "b": 2}), S).await.unwrap(); assert_eq!((r.status, r.output), (ToolStatus::Completed, Some(json!(3))));
    assert!(p.call_tool("wait", json!({}), Duration::from_millis(50)).await.unwrap_err().to_string().contains("50 ms")); assert_eq!(p.eval("window.stopped").await.unwrap(), json!(1));
    assert!(p.call_tool("big", json!({}), S).await.unwrap().error.unwrap().contains("16 MB"));
    assert!(p.call_tool("no", json!({}), S).await.is_err()); assert!(p.call_tool("add", json!([1]), S).await.is_err());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn number_of_tools_is_limited() {
    let p = page("https://ex.com/", "<p>").await;
    let v = p.eval("(async()=>{let n=0;for(let i=0;i<600;i++)try{await document.modelContext.registerTool({name:'t'+i,description:'d',execute(){}});n++}catch(e){return [n,e.name]}})()").await.unwrap();
    assert_eq!(v, json!([500, "QuotaExceededError"]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_in_secure_pages() {
    let ask = "['modelContext' in document,'modelContext' in navigator,document.modelContext===undefined]";
    assert_eq!(page("http://ex.com/", "<p>").await.eval(ask).await.unwrap(), json!([false, false, true]));
    assert_eq!(page("https://ex.com/", "<p>").await.eval(ask).await.unwrap(), json!([true, true, false]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_page_answers() {
    let p = page("https://ex.com/", "<script>document.modelContext.registerTool({name:'wait',description:'d',execute:()=>new Promise(()=>{})})</script>").await;
    let q = p.clone(); let t = tokio::spawn(async move { q.call_tool("wait", json!({}), S).await }); tokio::time::sleep(Duration::from_millis(100)).await; p.close().await.unwrap();
    let r = t.await.unwrap().unwrap(); assert!(r.gone); assert_eq!(r.status, ToolStatus::Canceled);
}
