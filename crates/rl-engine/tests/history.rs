//! The history of a tab: 50 entries at most, as in Chrome (seen there with history.length and history.go). No network.
use rl_engine::*;
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_oldest_entries_go() {
    let b = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap(); let p = b.new_page(PageOptions::default()).await.unwrap();
    let open = async |n: u32| p.goto(&format!("https://ex.com/{n}"), NavOptions { html: Some("<script>var n=history.length</script>".into()), ..Default::default() }).await.unwrap();
    for n in 0..60 { open(n).await; }
    assert_eq!(p.eval("n").await.unwrap(), 50);
    assert!(p.can_go(-49).await.unwrap() && !p.can_go(-50).await.unwrap());
    // entries of one document: back to the oldest that is left
    let v = p.eval("(async()=>{for(let i=0;i<60;i++)history.pushState(i,'','/s'+i);await new Promise(r=>{addEventListener('popstate',r);history.go(-49)});return [history.state,location.pathname,history.length]})()").await.unwrap();
    assert_eq!(v, json!([10, "/s10", 50]));
    assert!(!p.can_go(-1).await.unwrap() && p.can_go(49).await.unwrap());
}
