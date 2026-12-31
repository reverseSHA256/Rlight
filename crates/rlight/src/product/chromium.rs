//! Loads one page in an installed Chrome or Chromium, over its debugging port, with a profile that is thrown away.
//! It is a plain headless Chromium: nothing hides that, and a site that refuses it stays refused.
use anyhow::{Context as _, Result, anyhow, bail};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, process::Stdio, time::{Duration, Instant}};
use tokio_tungstenite::tungstenite::Message;

pub struct Loaded { pub url: String, pub status: u16, pub headers: Vec<(String, String)>, pub html: String, pub responses: Vec<Value>, pub bytes: u64 }
pub struct Options { pub program: Option<PathBuf>, pub proxy: Option<String>, pub user_agent: Option<String>, pub private: bool, pub insecure: bool, pub timeout: Duration }

const KNOWN: &[&str] = &["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium", "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/snap/bin/chromium",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe", "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe"];
fn program(o: &Options) -> Result<PathBuf> {
    if let Some(p) = &o.program { if p.is_file() { return Ok(p.clone()) } bail!("no Chromium at {}", p.display()) }
    KNOWN.iter().map(PathBuf::from).find(|p| p.is_file()).context("no Chrome or Chromium found; give its place with --chrome")
}
struct Folder(PathBuf);
impl Drop for Folder { fn drop(&mut self) { for _ in 0..20 { if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() { return } std::thread::sleep(Duration::from_millis(50)) } } }

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
struct Session { ws: Socket, next: u64, id: Option<String>, events: Vec<Value>, end: Instant }
impl Session {
    async fn read(&mut self, until: Instant) -> Result<Option<Value>> {
        let left = until.min(self.end).saturating_duration_since(Instant::now());
        loop {
            match tokio::time::timeout(left, self.ws.next()).await { Err(_) => return Ok(None), Ok(Some(Ok(Message::Text(t)))) => return Ok(Some(serde_json::from_str(&t)?)), Ok(Some(Ok(_))) => {} Ok(_) => bail!("Chromium closed the connection") }
        }
    }
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1; let n = self.next; let mut m = json!({"id": n, "method": method, "params": params}); if let Some(s) = &self.id { m["sessionId"] = json!(s) }
        self.ws.send(Message::Text(m.to_string().into())).await?;
        loop {
            let Some(mut v) = self.read(self.end).await? else { bail!("Chromium did not answer {method} in time") };
            if v["id"] == n { if let Some(e) = v.get("error") { bail!("{method}: {}", e["message"].as_str().unwrap_or("failed")) } return Ok(v["result"].take()) }
            self.events.push(v);
        }
    }
}

/// Held while a Chromium of this program runs.
static RUNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static STOP: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// From the first Chromium on, Ctrl-C and SIGTERM end it, and its folder, before they end this program. A signal ends a program
/// without any cleaning up, and Chromium would go on alone.
fn watch_signals() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| { tokio::spawn(async {
        #[cfg(unix)]
        let term = async { match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) { Ok(mut s) => { s.recv().await; } Err(_) => std::future::pending().await } };
        #[cfg(not(unix))]
        let term = std::future::pending::<()>();
        let code = tokio::select! { Ok(()) = tokio::signal::ctrl_c() => 130, _ = term => 143 };
        STOP.notify_one();
        let _ = tokio::time::timeout(Duration::from_secs(3), RUNS.lock()).await;
        std::process::exit(code)
    }); });
}

pub async fn load(url: &str, o: &Options) -> Result<Loaded> {
    let bin = program(o)?; let end = Instant::now() + o.timeout;
    watch_signals(); let runs = RUNS.lock().await; // goes last, after the folder
    let dir = Folder(std::env::temp_dir().join(format!("rlight-chromium-{}", std::process::id()))); let _ = std::fs::remove_dir_all(&dir.0); std::fs::create_dir_all(&dir.0)?;
    let mut c = tokio::process::Command::new(&bin);
    c.args(["--headless=new", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "--disable-gpu", "--disable-extensions", "--disable-sync", "--disable-background-networking", "--disable-component-update", "--disable-default-apps", "--mute-audio", "--window-size=1280,720", "--blink-settings=imagesEnabled=false"]);
    c.arg(format!("--user-data-dir={}", dir.0.display()));
    if let Some(p) = &o.proxy { let u = url::Url::parse(&if p.contains("://") { p.clone() } else { format!("http://{p}") })?; if !u.username().is_empty() { bail!("Chromium cannot take a proxy with a user name") } c.arg(format!("--proxy-server={p}")); }
    if let Some(u) = &o.user_agent { c.arg(format!("--user-agent={u}")); }
    if o.insecure { c.arg("--ignore-certificate-errors"); }
    // Rlight's own rule: no private addresses. Names that lead to one are caught below, before their content is used.
    if !o.private { let mut r: Vec<String> = ["localhost", "*.localhost", "127.*", "10.*", "192.168.*", "169.254.*", "0.0.0.0", "[::1]", "[fc*", "[fd*", "[fe80*"].iter().map(|h| h.to_string()).collect(); r.extend((16..32).map(|n| format!("172.{n}.*"))); c.arg(format!("--host-resolver-rules={}", r.iter().map(|h| format!("MAP {h} ~NOTFOUND")).collect::<Vec<_>>().join(", "))); }
    c.arg("about:blank").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = c.spawn().with_context(|| format!("cannot start {}", bin.display()))?;
    let r = tokio::select! { r = visit(url, o, &dir.0, end, &mut child) => Some(r), _ = STOP.notified() => None };
    let _ = child.kill().await; // waits for the end, so that the folder can go
    match r { Some(r) => r, None => { drop((child, dir, runs)); std::future::pending().await } } // the program ends now
}
async fn visit(url: &str, o: &Options, dir: &Path, end: Instant, child: &mut tokio::process::Child) -> Result<Loaded> {
    let f = dir.join("DevToolsActivePort");
    let (port, path) = loop {
        if let Some((p, w)) = std::fs::read_to_string(&f).ok().and_then(|t| { let (p, w) = t.split_once('\n')?; w.starts_with('/').then(|| (p.to_string(), w.trim().to_string())) }) { break (p, w) }
        if let Some(s) = child.try_wait()? { bail!("Chromium ended at once: {s}") }
        if Instant::now() > end { bail!("Chromium did not start in time") }
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    let conf = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(256 << 20)).max_frame_size(Some(256 << 20));
    let (ws, _) = tokio_tungstenite::connect_async_with_config(format!("ws://127.0.0.1:{port}{path}"), Some(conf), true).await.context("cannot reach Chromium")?;
    let mut s = Session { ws, next: 0, id: None, events: vec![], end };
    let t = s.call("Target.getTargets", json!({})).await?;
    let id = t["targetInfos"].as_array().and_then(|a| a.iter().find(|t| t["type"] == "page")).map(|t| t["targetId"].clone()).ok_or_else(|| anyhow!("Chromium has no page"))?;
    s.id = Some(s.call("Target.attachToTarget", json!({"targetId": id, "flatten": true})).await?["sessionId"].as_str().context("no session")?.into());
    s.call("Network.enable", json!({"maxTotalBufferSize": 64 << 20, "maxResourceBufferSize": 16 << 20})).await?; s.call("Page.enable", json!({})).await?;
    let nav = s.call("Page.navigate", json!({"url": url})).await?;
    if let Some(e) = nav["errorText"].as_str().filter(|e| !e.is_empty()) { bail!("Chromium: {e}") }
    let (mut open, mut data, mut sum): (HashSet<String>, Vec<String>, HashMap<String, u64>) = Default::default();
    let (mut loaded, mut status, mut headers, mut quiet) = (false, 0, vec![], Instant::now()); let main = nav["loaderId"].as_str().unwrap_or("").to_string();
    let mut hidden = None;
    let mut cap = Instant::now() + super::LOAD; // pages that never stop loading are taken as they are
    loop {
        let calm = loaded && open.is_empty(); let until = if calm { quiet + Duration::from_millis(700) } else { cap.min(end - Duration::from_secs(2).min(o.timeout / 4)) }.min(cap);
        if Instant::now() > cap { break }
        let e = if s.events.is_empty() { match s.read(until).await? { Some(e) => e, None => break } } else { s.events.remove(0) };
        let p = &e["params"]; let id = p["requestId"].as_str().unwrap_or("").to_string();
        match e["method"].as_str().unwrap_or("") {
            "Network.requestWillBeSent" => {
                if let Some(r) = p.get("redirectResponse") { *sum.entry(format!("{id} before")).or_default() += r["encodedDataLength"].as_f64().unwrap_or(0.0) as u64 }
                if !p["request"]["url"].as_str().unwrap_or("").starts_with("data:") && p["type"] != "EventSource" { open.insert(id); quiet = Instant::now() }
            }
            "Network.responseReceived" => {
                let r = &p["response"]; if let Some(ip) = r["remoteIPAddress"].as_str() { if !o.private && o.proxy.is_none() && private(ip) { hidden = Some(ip.to_string()); break } }
                *sum.entry(id.clone()).or_default() = r["encodedDataLength"].as_f64().unwrap_or(0.0) as u64;
                if p["type"] == "Document" && p["frameId"] == nav["frameId"] { status = r["status"].as_u64().unwrap_or(0) as u16; headers = r["headers"].as_object().map(|h| h.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
                    // A refusal is a refusal: nothing is waited for.
                    if status >= 400 || crate::challenge::from_headers(status, &headers).is_some() { cap = cap.min(Instant::now() + Duration::from_millis(500)) } }
                else if r["mimeType"].as_str().is_some_and(|m| m.contains("json")) { data.push(id) }
            }
            "Network.dataReceived" => *sum.entry(id).or_default() += p["encodedDataLength"].as_f64().unwrap_or(0.0) as u64,
            "Network.loadingFinished" => { sum.insert(id.clone(), p["encodedDataLength"].as_f64().unwrap_or(0.0) as u64); open.remove(&id); quiet = Instant::now() }
            "Network.loadingFailed" => { open.remove(&id); quiet = Instant::now(); if id == main { bail!("Chromium: {}", p["errorText"].as_str().unwrap_or("the page did not load")) } }
            "Page.loadEventFired" => { loaded = true; quiet = Instant::now(); cap = quiet + super::QUIET }
            _ => {}
        }
    }
    if let Some(ip) = hidden { bail!("address blocked by network policy: {ip}") }
    let v = s.call("Runtime.evaluate", json!({"expression": "[location.href, document.documentElement.outerHTML]", "returnByValue": true})).await?;
    let v = &v["result"]["value"]; let mut responses = vec![];
    for id in data.iter().take(200) { if let Ok(b) = s.call("Network.getResponseBody", json!({"requestId": id})).await { if b["base64Encoded"] != true { responses.extend(serde_json::from_str::<Value>(b["body"].as_str().unwrap_or("")).ok()) } } }
    Ok(Loaded { url: v[0].as_str().unwrap_or(url).into(), status, headers, html: v[1].as_str().unwrap_or("").into(), responses, bytes: sum.values().sum() })
}
fn private(ip: &str) -> bool {
    match ip.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(i)) => i.is_private() || i.is_loopback() || i.is_link_local() || i.is_unspecified() || i.octets()[0] == 100 && (64..128).contains(&i.octets()[1]),
        Ok(std::net::IpAddr::V6(i)) => i.is_loopback() || i.is_unspecified() || (i.segments()[0] & 0xfe00) == 0xfc00 || (i.segments()[0] & 0xffc0) == 0xfe80 || i.to_ipv4_mapped().is_some_and(|i| private(&i.to_string())),
        Err(_) => false,
    }
}
#[cfg(test)]
mod tests { use super::private; #[test] fn addresses() { for i in ["127.0.0.1", "10.1.2.3", "172.20.0.1", "[::1]", "fd00::1", "::ffff:192.168.1.1", "100.64.0.1"] { assert!(private(i), "{i}") } for i in ["8.8.8.8", "172.32.0.1", "2606:4700::1111", ""] { assert!(!private(i), "{i}") } } }
