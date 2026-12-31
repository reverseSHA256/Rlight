//! HTTP + WebSocket front door of the CDP server.
use crate::{cdp::{Conn, Server}, accept::{Door, Visit}};
use anyhow::{Context as _, Result, bail};
use axum::{serve::ListenerExt, 
    Extension, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, RawQuery, Request, State, WebSocketUpgrade, ws::{Message, WebSocket}},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use futures::{SinkExt, StreamExt};
use rl_engine::Browser;
use serde_json::{Value, json};
use std::{net::IpAddr, path::PathBuf, sync::{Arc, atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed}}};

#[derive(Clone, Debug)]
pub struct ServeOptions {
    pub host: String,
    pub port: u16,
    pub unix_socket: Option<PathBuf>,
    pub cdp: bool,
    pub webdriver: bool,
    /// Bearer token clients must send. Falls back to env RLIGHT_CDP_TOKEN.
    pub token: Option<String>,
    /// Written once the port is open: {"pid","port","webSocketDebuggerUrl"}
    pub ready_file: Option<PathBuf>,
    /// HOST or HOST:PORT put into the URLs handed to clients
    pub advertise_host: Option<String>,
    /// Origin values that may connect; "*" = any. Empty = no web page may.
    pub allow_origins: Vec<String>,
    /// Open WebSocket connections at a time, 0 = no limit
    pub max_connections: usize,
    /// Connections that have not sent a request yet, others wait to be accepted; 0 = no limit
    pub max_pending: usize,
    /// Largest message or request body a client may send, in bytes
    pub max_message: usize,
    /// Browser.close ends the server, when nobody else has a page open
    pub closes: bool,
}
impl Default for ServeOptions {
    fn default() -> Self { Self { host: "127.0.0.1".into(), port: 9222, unix_socket: None, cdp: true, webdriver: false, token: None, ready_file: None, advertise_host: None, allow_origins: vec![], max_connections: 0, max_pending: 128, max_message: 256 << 20, closes: false } }
}

/// Checks and limits shared by CDP and WebDriver.
pub(crate) struct Guard { token: Option<String>, host: String, unix: bool, origins: Vec<String>, advertise: Option<String>, max_message: usize, max_connections: usize, open: AtomicUsize, total: AtomicU64, refused: AtomicU64, messages: AtomicU64 }
/// One counted WebSocket connection.
pub(crate) struct Slot(Arc<Guard>);
impl Drop for Slot { fn drop(&mut self) { self.0.open.fetch_sub(1, Relaxed); } }
impl Guard {
    fn slot(self: &Arc<Self>) -> Option<Slot> {
        if self.open.try_update(Relaxed, Relaxed, |n| (self.max_connections == 0 || n < self.max_connections).then_some(n + 1)).is_err() { self.refused.fetch_add(1, Relaxed); return None; }
        self.total.fetch_add(1, Relaxed);
        Some(Slot(self.clone()))
    }
    /// Start a WebSocket within the limits; its place is free again when `run` ends.
    pub(crate) fn accept<F: Future<Output = ()> + Send + 'static>(self: &Arc<Self>, ws: WebSocketUpgrade, run: impl FnOnce(WebSocket, Arc<Guard>) -> F + Send + 'static) -> Response {
        let Some(slot) = self.slot() else { return full() };
        // The library's 128 KB for reading would be kept for each connection; longer messages still arrive whole.
        ws.read_buffer_size(8 << 10).max_message_size(self.max_message).max_frame_size(self.max_message).on_upgrade(move |w| async move { let g = slot.0.clone(); run(w, g).await; drop(slot) })
    }
}
fn full() -> Response { (StatusCode::SERVICE_UNAVAILABLE, "Too many connections\n").into_response() }

/// Serves until the process ends, or a client closes the browser (`closes`). With `unix_socket` set, only the socket is opened, no TCP port.
pub async fn serve(browser: Browser, o: ServeOptions) -> Result<()> {
    if !o.cdp && !o.webdriver { bail!("no protocol was selected"); }
    let token = o.token.clone().or_else(|| std::env::var("RLIGHT_CDP_TOKEN").ok()).filter(|t| !t.is_empty());
    let webdriver = o.webdriver.then(|| crate::bidi::Registry::new(browser.clone()));
    let srv = Server::new(Some(browser));
    let app = |guard| router(o.cdp.then(|| srv.clone()), webdriver.clone(), guard);
    let guard = |unix| Arc::new(Guard { token: token.clone(), host: o.host.clone(), unix, origins: o.allow_origins.clone(), advertise: o.advertise_host.clone(), max_message: o.max_message,
        max_connections: o.max_connections, open: AtomicUsize::new(0), total: AtomicU64::new(0), refused: AtomicU64::new(0), messages: AtomicU64::new(0) });
    let guard = |unix| { let g: Arc<Guard> = guard(unix); if o.closes { let (g, w) = (g.clone(), webdriver.clone()); srv.closes(move |devtools| g.open.load(Relaxed).saturating_sub(devtools) + w.as_ref().map_or(0, |w| w.len())); } g };
    let ready = |info: &serde_json::Value| -> Result<()> {
        let Some(p) = &o.ready_file else { return Ok(()) };
        // rename, so a reader never sees half a file
        let tmp = PathBuf::from(format!("{}.{}.tmp", p.display(), std::process::id()));
        std::fs::write(&tmp, info.to_string()).and_then(|_| std::fs::rename(&tmp, p)).with_context(|| format!("cannot write {}", p.display()))
    };
    #[cfg(not(unix))] if o.unix_socket.is_some() { bail!("there are no Unix sockets on this system; use --port") }
    #[cfg(unix)] if let Some(path) = &o.unix_socket {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
            if tokio::net::UnixStream::connect(path).await.is_ok() { bail!("{} is in use by another server", path.display()); }
            std::fs::remove_file(path)?;
        }
        let l = tokio::net::UnixListener::bind(path).with_context(|| format!("cannot listen on {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        eprintln!("DevTools listening on unix:{}", path.display());
        let full = std::path::absolute(path)?; let full = full.display();
        ready(&json!({ "pid": std::process::id(), "unixSocket": full.to_string(), "webSocketDebuggerUrl": format!("ws+unix://{full}:/devtools/browser/{}", srv.browser_id) }))?;
        tokio::select! { r = axum::serve(Door::new(l, o.max_pending), app(guard(true)).into_make_service_with_connect_info::<Visit>()) => r?, _ = srv.end.notified() => {} }
        return Ok(());
    }
    let l = tokio::net::TcpListener::bind((o.host.as_str(), o.port)).await.with_context(|| format!("cannot listen on {}:{}", o.host, o.port))?;
    let addr = l.local_addr()?;
    if !addr.ip().is_loopback() && token.is_none() {
        bail!("refusing to listen on {addr} without a token: anyone who can reach it would control the browser. Pass --token or set RLIGHT_CDP_TOKEN");
    }
    if o.cdp { eprintln!("DevTools listening on ws://{addr}/devtools/browser/{}", srv.browser_id); }
    if o.webdriver { eprintln!("WebDriver BiDi listening on ws://{addr}/session, classic WebDriver on http://{addr}"); }
    if o.ready_file.is_some() {
        let host = with_port(o.advertise_host.as_deref(), addr.port()).unwrap_or_else(|| if addr.ip().is_unspecified() { format!("127.0.0.1:{}", addr.port()) } else { addr.to_string() });
        let info = json!({ "pid": std::process::id(), "port": addr.port(), "webSocketDebuggerUrl": format!("ws://{host}/devtools/browser/{}", srv.browser_id) });
        ready(&info)?;
    }
    // Answers are small. Without this Linux holds each second one back for 40 ms, about 200 ms for a new page.
    let l = l.tap_io(|s| { let _ = s.set_nodelay(true); });
    tokio::select! { r = axum::serve(Door::new(l, o.max_pending), app(guard(false)).into_make_service_with_connect_info::<Visit>()) => r?, _ = srv.end.notified() => {} }
    Ok(())
}

fn router(cdp: Option<Arc<Server>>, webdriver: Option<Arc<crate::bidi::Registry>>, guard: Arc<Guard>) -> Router {
    let mut r = Router::new();
    if let Some(s) = cdp { r = r.merge(cdp_router(s)); }
    if let Some(b) = webdriver { r = r.merge(crate::bidi::router(b)); }
    r.fallback(|| async { (StatusCode::NOT_FOUND, "Not found\n") }).layer(DefaultBodyLimit::max(guard.max_message)).layer(Extension(guard.clone())).layer(middleware::from_fn_with_state(guard, check))
}
fn cdp_router(srv: Arc<Server>) -> Router {
    Router::new()
        .route("/", get(ws_browser_root))
        .route("/metrics", get(metrics))
        .route("/json/version", get(version)).route("/json/version/", get(version))
        .route("/json", get(list)).route("/json/", get(list)).route("/json/list", get(list)).route("/json/list/", get(list))
        .route("/json/new", any(new_target))
        .route("/json/activate/{id}", any(activate))
        .route("/json/close/{id}", any(close))
        .route("/json/protocol", get(|| async { (StatusCode::NOT_FOUND, "The protocol description is not supported by this server\n") }))
        .route("/devtools/browser", get(ws_browser)).route("/devtools/browser/{id}", get(ws_browser_id))
        .route("/devtools/page/{id}", get(ws_page))
        .with_state(srv)
}

/// A web page must not be able to drive the browser: the Host check stops DNS rebinding,
/// and any Origin header means the caller is a web page.
pub(crate) fn host_allowed(host: &str, configured: &str) -> bool {
    let name = if let Some(r) = host.strip_prefix('[') { r.split(']').next().unwrap_or("") } else { host.rsplit_once(':').map_or(host, |x| x.0) };
    let name = name.to_ascii_lowercase();
    name.parse::<IpAddr>().is_ok() || name == "localhost" || name.ends_with(".localhost") || name == configured.to_ascii_lowercase()
}
fn same(a: &[u8], b: &[u8]) -> bool { a.len() == b.len() && a.iter().zip(b).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0 }
pub(crate) fn token_ok(token: &str, auth: Option<&str>, query: Option<&str>) -> bool {
    if let Some(t) = auth.and_then(|a| a.split_once(' ')).filter(|(s, _)| s.eq_ignore_ascii_case("bearer")).map(|(_, t)| t.trim()) { return same(t.as_bytes(), token.as_bytes()); }
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes()).any(|(k, v)| k == "token" && same(v.as_bytes(), token.as_bytes()))
}
async fn check(State(g): State<Arc<Guard>>, req: Request, next: Next) -> Response {
    if let Some(r) = refuse(&g, req.headers(), req.uri().query()) { return r; }
    if let Some(ConnectInfo(v)) = req.extensions().get::<ConnectInfo<Visit>>() { v.arrived() }
    next.run(req).await
}
fn refuse(g: &Guard, headers: &HeaderMap, query: Option<&str>) -> Option<Response> {
    let h = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok());
    if headers.get(header::ORIGIN).is_some_and(|o| !g.origins.iter().any(|a| a == "*" || a.trim_end_matches('/').as_bytes().eq_ignore_ascii_case(o.as_bytes()))) { return Some((StatusCode::FORBIDDEN, "Requests from web pages are rejected (Origin not on the --allow-origin list)\n").into_response()); }
    if !g.unix && !h(header::HOST).is_some_and(|x| host_allowed(x, &g.host)) { return Some((StatusCode::FORBIDDEN, "Host header must be localhost, an IP address or the configured host\n").into_response()); }
    if let Some(t) = &g.token {
        if !token_ok(t, h(header::AUTHORIZATION), query) { return Some((StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "Missing or wrong token\n").into_response()); }
    }
    None
}

fn js(v: Value) -> Response { ([(header::CONTENT_TYPE, "application/json; charset=UTF-8")], Body::from(serde_json::to_string_pretty(&v).unwrap_or_default())).into_response() }
/// "host" gets the real port, "host:port" stays as it is.
fn with_port(h: Option<&str>, port: u16) -> Option<String> { h.map(|h| if h.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) { h.to_string() } else { format!("{h}:{port}") }) }
fn host_of(g: &Guard, h: &HeaderMap) -> String {
    let asked = host_header(h);
    let port = asked.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(80);
    with_port(g.advertise.as_deref(), port).unwrap_or(asked)
}
async fn metrics(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>) -> Response {
    let mut o = String::new();
    for (name, kind, help, v) in [
        ("rlight_cdp_connections", "gauge", "Open WebSocket connections", g.open.load(Relaxed) as u64),
        ("rlight_cdp_connections_total", "counter", "WebSocket connections accepted", g.total.load(Relaxed)),
        ("rlight_cdp_connections_refused_total", "counter", "WebSocket connections refused by the limit", g.refused.load(Relaxed)),
        ("rlight_cdp_messages_total", "counter", "Messages received from clients", g.messages.load(Relaxed)),
        ("rlight_targets", "gauge", "Open pages", s.targets().len() as u64),
    ] { o.push_str(&format!("# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {v}\n")); }
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], o).into_response()
}
fn host_header(h: &HeaderMap) -> String { h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost").to_string() }

async fn version(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>, h: HeaderMap) -> Response {
    let v = s.version_info().await;
    js(json!({ "Browser": v["product"], "Protocol-Version": "1.3", "User-Agent": v["userAgent"], "V8-Version": v["jsVersion"], "WebKit-Version": v["revision"],
        "webSocketDebuggerUrl": format!("ws://{}/devtools/browser/{}", host_of(&g, &h), s.browser_id) }))
}
async fn list(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>, h: HeaderMap) -> Response {
    s.ensure_page().await;
    let host = host_of(&g, &h);
    js(Value::Array(s.targets().iter().map(|t| t.http_info(&host)).collect()))
}
async fn new_target(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>, RawQuery(q): RawQuery, req: Request) -> Response {
    if req.method() != "PUT" { return (StatusCode::METHOD_NOT_ALLOWED, "Using unsafe HTTP verb to invoke /json/new. This action supports only PUT verb.\n").into_response(); }
    let host = host_of(&g, req.headers());
    // Chrome takes the whole query as the URL
    let url = q.filter(|q| !q.is_empty() && !q.starts_with("token=")).map(|q| {
        let (k, v) = q.split_once('=').unwrap_or((&q, ""));
        let raw = if k == "url" { v.to_string() } else { q.split("&token=").next().unwrap_or("").to_string() };
        if raw.contains("://") { raw } else { url::form_urlencoded::parse(format!("u={raw}").as_bytes()).next().map(|x| x.1.into_owned()).unwrap_or(raw) }
    }).unwrap_or_else(|| "about:blank".into());
    match s.create_target(None, &url, None, None).await {
        Ok(t) => js(t.http_info(&host)),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("Could not create new page: {}\n", e.message)).into_response(),
    }
}
async fn activate(State(s): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    if s.target(&id).is_some() { "Target activated".into_response() } else { (StatusCode::NOT_FOUND, format!("No such target id: {id}")).into_response() }
}
async fn close(State(s): State<Arc<Server>>, Path(id): Path<String>) -> Response {
    match s.target(&id) { Some(t) => { s.close_target(&t).await; "Target is closing".into_response() } None => (StatusCode::NOT_FOUND, format!("No such target id: {id}")).into_response() }
}
async fn ws_browser_root(s: State<Arc<Server>>, g: Extension<Arc<Guard>>, ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>) -> Response {
    match ws { Ok(ws) => ws_browser(s, g, ws).await, Err(_) => "Rlight CDP server. See /json/version\n".into_response() }
}
async fn ws_browser(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>, ws: WebSocketUpgrade) -> Response {
    s.ensure_page().await;
    g.accept(ws, move |w, g| run(w, s, None, g))
}
/// The id is new in every run: a client with an old address must not land in another browser. The short address works too.
async fn ws_browser_id(s: State<Arc<Server>>, g: Extension<Arc<Guard>>, Path(id): Path<String>, ws: WebSocketUpgrade) -> Response {
    if id != s.browser_id { return (StatusCode::NOT_FOUND, format!("No such browser id: {id}")).into_response(); }
    ws_browser(s, g, ws).await
}
async fn ws_page(State(s): State<Arc<Server>>, Extension(g): Extension<Arc<Guard>>, Path(id): Path<String>, ws: WebSocketUpgrade) -> Response {
    if s.target(&id).is_none() { return (StatusCode::NOT_FOUND, format!("No such target id: {id}")).into_response(); }
    g.accept(ws, move |w, g| run(w, s, Some(id), g))
}
async fn run(ws: WebSocket, srv: Arc<Server>, page: Option<String>, guard: Arc<Guard>) {
    let (mut tx, mut rx) = ws.split();
    let target = match page { Some(id) => match srv.target(&id) { Some(t) => Some(t), None => return }, None => None };
    let (conn, mut out) = Conn::open(srv.clone(), target);
    let writer = tokio::spawn(async move {
        // an empty message follows the answer to Browser.close
        while let Some(m) = out.recv().await { if m.is_empty() { let _ = tx.close().await; srv.end.notify_one(); return; } if tx.send(Message::Text(m.into())).await.is_err() { break; } }
        let _ = tx.close().await;
    });
    while let Some(Ok(m)) = rx.next().await {
        if matches!(m, Message::Text(_) | Message::Binary(_)) { guard.messages.fetch_add(1, Relaxed); }
        match m {
            Message::Text(t) => conn.on_message(t.as_str()).await,
            Message::Binary(b) => if let Ok(t) = std::str::from_utf8(&b) { conn.on_message(t).await },
            Message::Close(_) => break,
            _ => {}
        }
        if writer.is_finished() { break; }
    }
    conn.close().await;
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_check() {
        for ok in ["localhost:9222", "127.0.0.1:9222", "[::1]:9222", "LOCALHOST", "10.0.0.2", "box.internal:1"] { assert!(host_allowed(ok, "box.internal"), "{ok}"); }
        for bad in ["evil.com", "evil.com:9222", "localhost.evil.com", ""] { assert!(!host_allowed(bad, "127.0.0.1"), "{bad}"); }
    }
    #[test]
    fn token_check() {
        assert!(token_ok("abc", Some("Bearer abc"), None));
        assert!(token_ok("abc", None, Some("x=1&token=abc")));
        assert!(!token_ok("abc", Some("Bearer abd"), None));
        assert!(!token_ok("abc", None, None));
    }
}

#[cfg(test)]
mod transport;
