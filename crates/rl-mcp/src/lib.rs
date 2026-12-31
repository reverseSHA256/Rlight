//! MCP server: JSON-RPC 2.0 over stdio or streamable HTTP.
//! rpc.rs = protocol, http.rs = HTTP transport, tools.rs = tool list, sessions and page actions, more.rs = the other tools,
//! snapshot.rs = page text with element refs, secrets.rs = $LP_* placeholders.
mod args;
mod bridge;
mod http;
mod login;
mod page_tools;
mod recording;
mod rpc;
mod secrets;
mod snapshot;
mod tools;

use anyhow::{Result, bail};
pub use secrets::Secrets;
use rl_engine::{Browser, ContextOptions, PageOptions};
use std::{collections::HashMap, sync::{Arc, atomic::{AtomicU64, Ordering::Relaxed}}, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Clone, Debug)]
pub struct McpOptions {
    pub host: String,
    pub port: u16,
    /// Only offer these tools. None or empty = all.
    pub tools: Option<Vec<String>>,
    /// Host names accepted besides localhost and IP addresses (DNS rebinding guard).
    pub allowed_hosts: Vec<String>,
    /// Extra `Origin` values accepted, e.g. "https://app.example.com".
    pub allowed_origins: Vec<String>,
    /// Applied to the browser context of every session.
    pub context: ContextOptions,
    pub page: PageOptions,
    /// Default limit for navigation and page actions.
    pub timeout: Duration,
    pub max_sessions: usize,
    pub idle_timeout: Duration,
    /// HTTP clients must send this as a bearer token.
    pub token: Option<String>,
    /// Tools write files only below this folder. Empty = they write none.
    pub output_dir: std::path::PathBuf,
    /// The tool `run` is offered only when a folder is named here. Script files come from these folders or the output folder.
    pub allow_run: Vec<std::path::PathBuf>,
    /// The values of $LP_NAME that went into pages, to keep them out of answers and logs.
    pub secrets: std::sync::Arc<Secrets>,
}
impl Default for McpOptions {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 3000, tools: None, allowed_hosts: vec![], allowed_origins: vec![],
            context: ContextOptions::default(), page: PageOptions::default(), timeout: Duration::from_secs(30),
            max_sessions: 64, idle_timeout: Duration::from_secs(1800),
            token: None, output_dir: Default::default(), allow_run: vec![], secrets: Default::default() }
    }
}
impl McpOptions {
    pub fn check(&self) -> Result<()> {
        let all = tool_names();
        for t in self.tools.iter().flatten() {
            if !all.contains(&t.as_str()) { bail!("unknown tool \"{t}\"; known tools: {}", all.join(", ")) }
        }
        if self.allow_run.is_empty() && self.tools.iter().flatten().any(|t| t == "run") { eprintln!("note: the tool run stays off without --allow-run <DIR>"); }
        for d in &self.allow_run { if !d.is_dir() { bail!("--allow-run {}: there is no such folder", d.display()) } }
        Ok(())
    }
}

pub fn tool_names() -> Vec<&'static str> { tools::DEFS.iter().map(|d| d.name).collect() }
/// The short list for clients with little room.
pub fn slim_tools() -> Vec<String> { tools::SLIM.iter().map(|t| t.to_string()).collect() }
/// Tool definitions as sent in `tools/list`. `run`: is that tool turned on?
pub fn tool_list(filter: Option<&[String]>, run: bool) -> Vec<serde_json::Value> { tools::list(filter, run) }

pub async fn serve_http(browser: Browser, opts: McpOptions) -> Result<()> {
    opts.check()?;
    http::serve(Arc::new(tools::BrowserHost::new(browser, opts.clone(), http::is_loopback(&opts.host))), opts).await
}

pub async fn serve_stdio(browser: Browser, opts: McpOptions) -> Result<()> {
    opts.check()?;
    let host = Arc::new(tools::BrowserHost::new(browser, opts.clone(), true));
    let rpc = Arc::new(rpc::Rpc::new(host, opts.tools.clone(), !opts.allow_run.is_empty()));
    run_stdio(rpc, tokio::io::stdin(), tokio::io::stdout()).await
}

/// One JSON message per line. Tool calls of one browser session run in order, different ones in parallel.
async fn run_stdio(rpc: Arc<rpc::Rpc>, input: impl tokio::io::AsyncRead + Unpin, mut output: impl tokio::io::AsyncWrite + Unpin + Send + 'static) -> Result<()> {
    const CONN: &str = "stdio";
    let (out, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        while let Some(mut l) = out_rx.recv().await {
            l.push('\n');
            if output.write_all(l.as_bytes()).await.is_err() || output.flush().await.is_err() { break; }
        }
    });
    let mut queues: HashMap<String, (tokio::sync::mpsc::UnboundedSender<serde_json::Value>, tokio::task::JoinHandle<()>, u64, Arc<AtomicU64>)> = HashMap::new();
    let mut lines = BufReader::new(input).split(b'\n');
    while let Some(line) = lines.next_segment().await? {
        if line.iter().all(u8::is_ascii_whitespace) { continue; }
        let msg: serde_json::Value = match serde_json::from_slice(&line) {
            Ok(v) => v,
            Err(e) => { let _ = out.send(rpc::error(serde_json::Value::Null, rpc::PARSE, &format!("parse error: {e}")).to_string()); continue; }
        };
        if matches!(msg.get("method").and_then(|m| m.as_str()), Some("tools/call" | "resources/read")) {
            let tool = msg["params"]["name"].as_str().unwrap_or(""); let key = tools::session_name(tool, &msg["params"]["arguments"]); let closes = matches!(tool, "session_close" | "browser_close");
            let q = queues.entry(key.clone()).or_insert_with(|| {
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
                let (rpc, out) = (rpc.clone(), out.clone()); let done: Arc<AtomicU64> = Default::default(); let ended = done.clone();
                (tx, tokio::spawn(async move {
                    while let Some(m) = rx.recv().await {
                        if let Some(r) = rpc.handle(CONN, m).await { let _ = out.send(r.to_string()); }
                        ended.fetch_add(1, Relaxed);
                    }
                }), 0, done)
            });
            // The end of a session waits for its last call, but not for a page that hangs.
            if closes && q.3.load(Relaxed) + 1 == q.2 {
                let (rpc, done, last) = (rpc.clone(), q.3.clone(), q.2);
                tokio::spawn(async move { while done.load(Relaxed) < last && !rpc.host.end_stuck(CONN, &key).await { tokio::time::sleep(std::time::Duration::from_millis(50)).await } });
            }
            q.2 += 1; let _ = q.0.send(msg);
        } else if let Some(r) = rpc.handle(CONN, msg).await { let _ = out.send(r.to_string()); }
    }
    // End of input: finish what was asked, then close the pages.
    for (_, (tx, task, ..)) in queues { drop(tx); let _ = task.await; }
    rpc.host.close_conn(CONN).await;
    drop(out);
    let _ = writer.await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[tokio::test]
    async fn stdio_answers_in_order_and_survives_bad_lines() {
        let rpc = Arc::new(rpc::Rpc::new(Arc::new(rpc::tests::Echo::default()), None, true));
        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "", "{bad",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"goto","arguments":{"url":"a"}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"goto","arguments":{"url":"b"}}}"#,
        ].join("\n");
        let (w, mut r) = tokio::io::duplex(1 << 16);
        run_stdio(rpc, input.as_bytes(), w).await.unwrap();
        let mut s = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut r, &mut s).await.unwrap();
        let v: Vec<Value> = s.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(v.iter().map(|m| m["id"].clone()).collect::<Vec<_>>(), [json!(1), Value::Null, json!(2), json!(3)]);
        assert_eq!(v[1]["error"]["code"], -32700);
    }
    #[test]
    fn unknown_tool_in_filter_is_an_error() {
        assert!(McpOptions { tools: Some(vec!["nope".into()]), ..Default::default() }.check().is_err());
        assert!(McpOptions { tools: Some(vec!["goto".into()]), ..Default::default() }.check().is_ok());
    }
}
