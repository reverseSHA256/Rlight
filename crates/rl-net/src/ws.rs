//! WebSocket client on top of the HTTP client's upgrade support, so proxy, TLS and address rules are shared.
use crate::{CookieJar, NetClient, NetError, ResourceKind, SiteContext, site_of};
use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue};
use std::sync::Arc;
use tokio::{io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt}, net::TcpStream, sync::mpsc};
use tokio_tungstenite::{WebSocketStream, tungstenite::{self, Message, client::IntoClientRequest, handshake::{client::generate_key, derive_accept_key}, protocol::{CloseFrame, Role}}};
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub enum WsMessage {
    /// Received once, first: the subprotocol the server chose ("" = none).
    Open { protocol: String },
    Text(String),
    Binary(Bytes),
    /// Sent: start closing. Received: the connection is closed (1006 = without a close frame).
    Close { code: u16, reason: String },
    /// Received only; a Close follows.
    Error(String),
}
pub type WsSender = mpsc::UnboundedSender<WsMessage>;
pub type WsReceiver = mpsc::Receiver<WsMessage>;

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

impl NetClient {
    /// Resolves after the handshake. Dropping the sender or the receiver closes the connection. `proxy`: as in `Request`, None = the one of the client.
    pub async fn ws_connect(&self, url: &Url, protocols: &[String], origin: Option<&str>, jar: Option<Arc<CookieJar>>, accept_language: Option<&str>, proxy: Option<&str>) -> Result<(WsSender, WsReceiver), NetError> {
        let mut http = url.clone();
        let scheme = match url.scheme() { "ws" | "http" => "http", "wss" | "https" => "https", s => return Err(NetError::Unsupported(format!("scheme {s}"))) };
        if url.scheme() != scheme { // set_scheme works between special schemes
            http.set_scheme(scheme).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        }
        http.set_fragment(None);
        let page = origin.and_then(|o| Url::parse(o).ok());
        self.check_url(&http, ResourceKind::Other, page.as_ref())?;
        let permit = self.limits.websocket()?;
        let clients = self.clients(proxy)?;
        let mut h = HeaderMap::new();
        let mut set = |k: &'static str, v: &str| match HeaderValue::from_str(v) { Ok(v) => { h.insert(k, v); Ok(()) } Err(_) => Err(NetError::Protocol(format!("bad header {k}"))) };
        set("user-agent", self.user_agent())?;
        set("cache-control", "no-cache")?;
        set("accept-language", accept_language.unwrap_or(&self.config().accept_language))?;
        if let Some(o) = origin { set("origin", o)? }
        if !protocols.is_empty() { set("sec-websocket-protocol", &protocols.join(", "))? }
        if let Some(j) = &jar {
            let c = j.header_for(&http, true, match &page {
                Some(p) if site_of(p.host_str().unwrap_or("")) != site_of(http.host_str().unwrap_or("")) => SiteContext::CrossSite,
                None if origin == Some("null") => SiteContext::CrossSite, // a sandboxed frame
                _ => SiteContext::SameSite,
            });
            if let (false, Ok(v)) = (c.is_empty(), HeaderValue::from_str(&c)) { h.insert("cookie", v); }
        }
        for (k, v) in &self.extra { h.append(k, v.clone()); }
        let store = |set: &HeaderMap| if let Some(j) = &jar { for v in set.get_all("set-cookie") { j.set_from_header(&http, &String::from_utf8_lossy(v.as_bytes())) } };
        let limit = self.config().timeout;
        // An http proxy gets a tunnel for ws:// too (RFC 6455, 4.1). reqwest makes tunnels for https and with socks only.
        let (io, protocol): (Box<dyn Io>, String) = if let Some(p) = clients.proxy.as_ref().filter(|p| p.scheme() == "http" && scheme == "http") {
            tokio::time::timeout(limit, async {
                let io = self.tunnel(p, &http).await?;
                let mut to = http.clone();
                let _ = to.set_scheme("ws");
                let mut rq = to.as_str().into_client_request().map_err(|e| NetError::Protocol(e.to_string()))?;
                rq.headers_mut().extend(h);
                match tokio_tungstenite::client_async(rq, io).await {
                    Ok((ws, resp)) => {
                        store(resp.headers());
                        let protocol = resp.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                        Ok((Box::new(ws.into_inner()) as Box<dyn Io>, protocol))
                    }
                    Err(tungstenite::Error::Http(resp)) => { store(resp.headers()); Err(NetError::Protocol(format!("WebSocket handshake: unexpected response code {}", resp.status().as_u16()))) }
                    Err(e) => Err(NetError::Protocol(format!("WebSocket handshake: {e}"))),
                }
            }).await.map_err(|_| NetError::Timeout)??
        } else {
            let key = generate_key();
            let rq = clients.ws().get(http.clone())
                .header("connection", "Upgrade").header("upgrade", "websocket").header("sec-websocket-version", "13").header("sec-websocket-key", &key).headers(h);
            let resp = tokio::time::timeout(limit, rq.send()).await.map_err(|_| NetError::Timeout)?.map_err(NetError::from_reqwest)?;
            store(resp.headers());
            let get = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            if resp.status().as_u16() != 101 { return Err(NetError::Protocol(format!("WebSocket handshake: unexpected response code {}", resp.status().as_u16()))) }
            if get("sec-websocket-accept") != derive_accept_key(key.as_bytes()) { return Err(NetError::Protocol("WebSocket handshake: wrong Sec-WebSocket-Accept".into())) }
            let protocol = get("sec-websocket-protocol");
            if !protocol.is_empty() && !protocols.contains(&protocol) { return Err(NetError::Protocol("WebSocket handshake: subprotocol was not requested".into())) }
            (Box::new(resp.upgrade().await.map_err(NetError::from_reqwest)?), protocol)
        };
        let (mut sink, mut stream) = WebSocketStream::from_raw_socket(io, Role::Client, None).await.split();
        let (tx, mut out) = mpsc::unbounded_channel::<WsMessage>();
        let (inc, rx) = mpsc::channel(1024);
        let _ = inc.try_send(WsMessage::Open { protocol });
        let writer = tokio::spawn(async move {
            while let Some(m) = out.recv().await {
                let m = match m {
                    WsMessage::Text(s) => Message::text(s),
                    WsMessage::Binary(b) => Message::Binary(b),
                    WsMessage::Close { code, reason } => {
                        let f = (code != 0 && code != 1005).then(|| CloseFrame { code: code.into(), reason: reason.into() });
                        let _ = sink.send(Message::Close(f)).await;
                        return;
                    }
                    WsMessage::Open { .. } | WsMessage::Error(_) => continue,
                };
                if sink.send(m).await.is_err() { return }
            }
            let _ = sink.send(Message::Close(None)).await;
        });
        tokio::spawn(async move {
            let _permit = permit;
            let mut close = (1006, String::new());
            loop {
                let next = tokio::select! { n = stream.next() => n, _ = inc.closed() => break };
                let m = match next {
                    Some(Ok(Message::Text(t))) => WsMessage::Text(t.as_str().to_string()),
                    Some(Ok(Message::Binary(b))) => WsMessage::Binary(b),
                    Some(Ok(Message::Close(f))) => { close = f.map_or((1005, String::new()), |f| (f.code.into(), f.reason.as_str().to_string())); continue } // keep reading: this flushes the reply
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => { if close.0 == 1006 { let _ = inc.send(WsMessage::Error(e.to_string())).await; } break }
                    None => break,
                };
                if inc.send(m).await.is_err() { break }
            }
            writer.abort();
            let _ = inc.send(WsMessage::Close { code: close.0, reason: close.1 }).await;
        });
        Ok((tx, rx))
    }
    /// A connection to the host of `to` through an http proxy.
    async fn tunnel(&self, proxy: &Url, to: &Url) -> Result<TcpStream, NetError> {
        let failed = |e: String| NetError::Connect(format!("proxy: {e}"));
        // The user named the proxy, so the address rules are not for it, as in `GuardedResolver`.
        let host = proxy.host_str().unwrap_or("").trim_matches(['[', ']']);
        let mut s = TcpStream::connect((host, proxy.port_or_known_default().unwrap_or(80))).await.map_err(|e| failed(e.to_string()))?;
        let _ = s.set_nodelay(true);
        let at = format!("{}:{}", to.host_str().unwrap_or(""), to.port_or_known_default().unwrap_or(80));
        let mut ask = format!("CONNECT {at} HTTP/1.1\r\nHost: {at}\r\nProxy-Connection: keep-alive\r\nUser-Agent: {}\r\n", self.user_agent());
        if let Some(t) = &self.config().options.proxy_bearer_token { ask += &format!("Proxy-Authorization: Bearer {t}\r\n") }
        else if !proxy.username().is_empty() || proxy.password().is_some() {
            let login = [percent(proxy.username()), b":".to_vec(), percent(proxy.password().unwrap_or(""))].concat();
            ask += &format!("Proxy-Authorization: Basic {}\r\n", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, login));
        }
        ask += "\r\n";
        s.write_all(ask.as_bytes()).await.map_err(|e| failed(e.to_string()))?;
        // One byte at a time: what follows the head belongs to the WebSocket.
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() > 16 << 10 { return Err(failed("the answer to CONNECT is too long".into())) }
            head.push(s.read_u8().await.map_err(|e| failed(format!("no answer to CONNECT: {e}")))?);
        }
        let line = String::from_utf8_lossy(&head);
        let code = line.split_whitespace().nth(1).unwrap_or("");
        if !code.starts_with('2') { return Err(failed(format!("it refused the tunnel with status {code}"))) }
        Ok(s)
    }
}
/// The bytes behind %XX in a user name or password.
fn percent(s: &str) -> Vec<u8> {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        match s.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|x| u8::from_str_radix(x, 16).ok()) { Some(c) => { out.push(c); i += 3 } None => { out.push(b[i]); i += 1 } }
    }
    out
}
