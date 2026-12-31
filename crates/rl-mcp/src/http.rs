//! Streamable HTTP transport: POST /mcp for messages, DELETE /mcp ends a session.
use crate::{McpOptions, rpc::{self, Rpc, ToolHost}};
use anyhow::{Context as _, Result, bail};
use axum::{Router, body::{Body, Bytes}, extract::{DefaultBodyLimit, State}, http::{HeaderMap, Method, StatusCode, header}, response::Response, routing::any};
use serde_json::Value;
use std::{collections::HashMap, net::IpAddr, sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}}, time::Instant};

struct Sess { last: Instant, busy: usize }
pub struct Http { rpc: Rpc, opts: McpOptions, sessions: Mutex<HashMap<String, Sess>> }

pub fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|i| i.is_loopback())
}
pub async fn serve(host: Arc<dyn ToolHost>, opts: McpOptions) -> Result<()> {
    let l = tokio::net::TcpListener::bind((opts.host.trim_matches(['[', ']']), opts.port)).await
        .with_context(|| format!("cannot listen on {}:{}", opts.host, opts.port))?;
    let addr = l.local_addr()?;
    if !addr.ip().is_loopback() && opts.token.is_none() {
        bail!("refusing to listen on {addr} without a token: anyone who can reach it would control the browser. Pass --token or set RLIGHT_MCP_TOKEN");
    }
    eprintln!("MCP server on http://{addr}/mcp");
    let pause = (opts.idle_timeout / 2).clamp(std::time::Duration::from_millis(500), std::time::Duration::from_secs(30));
    let st = Arc::new(Http::new(host, opts));
    let sweeper = { let st = st.clone(); tokio::spawn(async move { loop { tokio::time::sleep(pause).await; st.sweep().await; } }) };
    let app = Router::new()
        .route("/mcp", any(|State(st): State<Arc<Http>>, m: Method, h: HeaderMap, b: Bytes| async move { st.handle(m, &h, &b).await }))
        .layer(DefaultBodyLimit::max(16 << 20)).with_state(st);
    let r = axum::serve(axum::serve::ListenerExt::tap_io(l, |s| { let _ = s.set_nodelay(true); }), app).await;
    sweeper.abort();
    Ok(r?)
}

fn reply(code: StatusCode, ctype: &str, session: Option<&str>, body: String) -> Response {
    let mut b = Response::builder().status(code);
    if !body.is_empty() { b = b.header(header::CONTENT_TYPE, ctype); }
    if let Some(s) = session { b = b.header("mcp-session-id", s); }
    b.body(Body::from(body)).unwrap_or_else(|_| Response::new(Body::empty()))
}
fn fail(code: StatusCode, msg: &str) -> Response { reply(code, "application/json", None, rpc::error(Value::Null, rpc::INVALID, msg).to_string()) }
fn new_id() -> String {
    // RandomState is seeded from the system's random source; two of them give 128 bits.
    use std::hash::{BuildHasher, RandomState};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    format!("{:016x}{:016x}", RandomState::new().hash_one(n), RandomState::new().hash_one((n, std::process::id())))
}
/// "host:port" or "[v6]:port" -> host without port and brackets
fn host_of(authority: &str) -> &str {
    if let Some(r) = authority.strip_prefix('[') { return r.split(']').next().unwrap_or(""); }
    authority.rsplit_once(':').map_or(authority, |(h, _)| h)
}

impl Http {
    pub fn new(host: Arc<dyn ToolHost>, opts: McpOptions) -> Self { Self { rpc: Rpc::new(host, opts.tools.clone(), !opts.allow_run.is_empty()), opts, sessions: Mutex::default() } }

    /// A page that rebinds its DNS name to us still sends that name as Host, so only IP addresses, localhost
    /// and configured names pass. Origin must be local, the same as Host, or configured.
    fn guard(&self, h: &HeaderMap) -> Result<(), &'static str> {
        let auth = h.get(header::HOST).and_then(|v| v.to_str().ok()).ok_or("Host header is missing")?;
        let host = host_of(auth);
        let named = |n: &str| self.opts.allowed_hosts.iter().any(|a| a.eq_ignore_ascii_case(n)) || self.opts.host.eq_ignore_ascii_case(n);
        if !(is_loopback(host) || host.parse::<IpAddr>().is_ok() || named(host) || named(auth)) { return Err("Host is not allowed"); }
        let Some(o) = h.get(header::ORIGIN) else { return Ok(()) };
        let o = o.to_str().map_err(|_| "Origin is not allowed")?;
        if self.opts.allowed_origins.iter().any(|a| a.trim_end_matches('/').eq_ignore_ascii_case(o)) { return Ok(()); }
        let u = url::Url::parse(o).map_err(|_| "Origin is not allowed")?;
        let oh = u.host_str().unwrap_or("");
        let same = o.split_once("://").is_some_and(|(_, a)| a.eq_ignore_ascii_case(auth));
        if matches!(u.scheme(), "http" | "https") && (is_loopback(oh) || same) { Ok(()) } else { Err("Origin is not allowed") }
    }
    async fn sweep(&self) {
        let old: Vec<String> = {
            let mut s = self.sessions.lock().unwrap();
            let ids: Vec<String> = s.iter().filter(|(_, v)| v.busy == 0 && v.last.elapsed() > self.opts.idle_timeout).map(|(k, _)| k.clone()).collect();
            for i in &ids { s.remove(i); }
            ids
        };
        for i in old { self.rpc.host.close_conn(&i).await; }
    }
    pub async fn handle(&self, method: Method, h: &HeaderMap, body: &[u8]) -> Response {
        if let Err(m) = self.guard(h) { return fail(StatusCode::FORBIDDEN, m); }
        if let Some(t) = &self.opts.token {
            let sent = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|a| a.split_once(' ')).filter(|(s, _)| s.eq_ignore_ascii_case("bearer")).map_or("", |(_, t)| t.trim());
            // Compare all bytes, so the time taken says nothing about the token.
            let same = sent.len() == t.len() && sent.bytes().zip(t.bytes()).fold(0, |x, (a, b)| x | (a ^ b)) == 0;
            if !same {
                let mut r = fail(StatusCode::UNAUTHORIZED, "missing or wrong bearer token");
                r.headers_mut().insert(header::WWW_AUTHENTICATE, header::HeaderValue::from_static("Bearer"));
                return r;
            }
        }
        let sid = match h.get("mcp-session-id").map(|v| v.to_str()) {
            None => None,
            Some(Ok(s)) if (1..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic()) => Some(s.to_string()),
            _ => return fail(StatusCode::BAD_REQUEST, "Mcp-Session-Id is not valid"),
        };
        if method == Method::DELETE {
            let Some(s) = sid else { return fail(StatusCode::BAD_REQUEST, "Mcp-Session-Id is missing") };
            if self.sessions.lock().unwrap().remove(&s).is_none() { return fail(StatusCode::NOT_FOUND, "unknown session"); }
            self.rpc.host.close_conn(&s).await;
            return reply(StatusCode::NO_CONTENT, "", None, String::new());
        }
        if method != Method::POST {
            let mut r = fail(StatusCode::METHOD_NOT_ALLOWED, "use POST or DELETE");
            r.headers_mut().insert(header::ALLOW, header::HeaderValue::from_static("POST, DELETE"));
            return r;
        }
        // Browsers can send text/plain across origins without asking first; JSON they cannot.
        let ct = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !ct.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json") { return fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Content-Type must be application/json"); }
        if let Some(v) = h.get("mcp-protocol-version") {
            if !v.to_str().is_ok_and(|v| rpc::VERSIONS.contains(&v)) { return fail(StatusCode::BAD_REQUEST, "MCP-Protocol-Version is not supported"); }
        }
        let msg: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(e) => return reply(StatusCode::BAD_REQUEST, "application/json", None, rpc::error(Value::Null, rpc::PARSE, &format!("parse error: {e}")).to_string()),
        };
        let init = rpc::is_initialize(&msg) || msg.as_array().is_some_and(|a| a.iter().any(rpc::is_initialize));
        if init { self.sweep().await; }
        let sid = {
            let mut s = self.sessions.lock().unwrap();
            let id = match sid {
                Some(id) if s.contains_key(&id) => id,
                Some(_) if !init => return fail(StatusCode::NOT_FOUND, "unknown session; send initialize again"),
                None if !init => return fail(StatusCode::BAD_REQUEST, "Mcp-Session-Id is missing; send initialize first"),
                other => {
                    if s.len() >= self.opts.max_sessions { return fail(StatusCode::SERVICE_UNAVAILABLE, "too many sessions; close one with DELETE"); }
                    let id = other.unwrap_or_else(new_id);
                    s.insert(id.clone(), Sess { last: Instant::now(), busy: 0 });
                    id
                }
            };
            s.get_mut(&id).unwrap().busy += 1;
            id
        };
        let busy = Busy(self, sid.clone());
        let res = self.rpc.handle(&sid, msg).await;
        drop(busy);
        // DELETE while the call ran: the call may have opened a page again.
        if !self.sessions.lock().unwrap().contains_key(&sid) { self.rpc.host.close_conn(&sid).await; }
        let Some(res) = res else { return reply(StatusCode::ACCEPTED, "", Some(&sid), String::new()) };
        let accept = h.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
        if accept.contains("text/event-stream") && !accept.contains("application/json") && !accept.contains("*/*") {
            return reply(StatusCode::OK, "text/event-stream", Some(&sid), format!("event: message\ndata: {res}\n\n"));
        }
        reply(StatusCode::OK, "application/json", Some(&sid), res.to_string())
    }
}
struct Busy<'a>(&'a Http, String);
impl Drop for Busy<'_> {
    fn drop(&mut self) { if let Some(s) = self.0.sessions.lock().unwrap().get_mut(&self.1) { s.busy = s.busy.saturating_sub(1); s.last = Instant::now(); } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::tests::Echo;
    fn srv() -> (Arc<Echo>, Http) { let e = Arc::new(Echo::default()); (e.clone(), Http::new(e, McpOptions { max_sessions: 2, ..Default::default() })) }
    fn hdr(kv: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("host", "127.0.0.1:3000".parse().unwrap()); h.insert("content-type", "application/json".parse().unwrap());
        for (k, v) in kv { h.insert(*k, v.parse().unwrap()); }
        h
    }
    const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    const PING: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
    fn sid(r: &Response) -> String { r.headers()["mcp-session-id"].to_str().unwrap().into() }

    #[tokio::test]
    async fn sessions() {
        let (e, s) = srv();
        let a = sid(&s.handle(Method::POST, &hdr(&[]), INIT).await);
        let b = sid(&s.handle(Method::POST, &hdr(&[]), INIT).await);
        assert_ne!(a, b);
        assert_eq!(sid(&s.handle(Method::POST, &hdr(&[("mcp-session-id", &a)]), INIT).await), a);
        assert_eq!(s.handle(Method::POST, &hdr(&[]), INIT).await.status(), 503);
        assert_eq!(s.handle(Method::POST, &hdr(&[("mcp-session-id", &a)]), PING).await.status(), 200);
        assert_eq!(s.handle(Method::POST, &hdr(&[]), PING).await.status(), 400);
        assert_eq!(s.handle(Method::DELETE, &hdr(&[("mcp-session-id", &a)]), b"").await.status(), 204);
        assert_eq!(s.handle(Method::POST, &hdr(&[("mcp-session-id", &a)]), PING).await.status(), 404);
        assert_eq!(*e.closed.lock().unwrap(), [a]);
        let n = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert_eq!(s.handle(Method::POST, &hdr(&[("mcp-session-id", &b)]), n).await.status(), 202);
        assert_eq!(s.handle(Method::GET, &hdr(&[]), b"").await.status(), 405);
    }
    #[tokio::test]
    async fn rebinding_guard() {
        let (_, s) = srv();
        for (h, ok) in [
            (hdr(&[("host", "evil.com:3000")]), false), (hdr(&[("host", "localhost:3000")]), true), (hdr(&[("host", "[::1]:3000")]), true),
            (hdr(&[("host", "localhost.evil.com")]), false), (hdr(&[("host", "10.0.0.5:3000"), ("origin", "http://6.6.6.6")]), false),
            (hdr(&[("origin", "https://evil.com")]), false), (hdr(&[("origin", "null")]), false), (hdr(&[("origin", "http://localhost:5173")]), true),
            (hdr(&[("host", "10.0.0.5:3000"), ("origin", "http://10.0.0.5:3000")]), true),
        ] { assert_eq!(s.guard(&h).is_ok(), ok, "{h:?}"); }
        assert_eq!(s.handle(Method::POST, &hdr(&[("content-type", "text/plain")]), INIT).await.status(), 415);
    }
}
