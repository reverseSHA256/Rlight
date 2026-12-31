//! HTTP client for the browser: pooling, cookies, cache, address rules, blocking, robots.txt, proxies, WebSocket.
//!
//! One `NetClient` is shared by all pages. Pooled connections live on the tokio runtime that first used them, so
//! run `fetch` on one shared multi-thread runtime, not on runtimes that get blocked by page scripts.
mod bot_auth;
mod cache;
mod charset;
mod cookies;
mod cors;
mod date;
mod filter;
mod guard;
mod options;
mod received;
mod unpack;
mod robots;
mod tls;
mod ws;

pub use bot_auth::BotAuth;
pub use bytes::Bytes;
pub use charset::decoder_for;
pub use cookies::{Cookie, CookieJar, SiteContext, is_public_suffix, same_site, site_of, locked, write_private};
pub use cors::{Cors, CorsMode, Credentials, exposed, unsafe_headers};
pub use encoding_rs;
pub use guard::is_private;
pub use options::{HttpVersion, NetOptions, Overrides};
pub use url::Url;
pub use ws::{WsMessage, WsReceiver, WsSender};

use cache::{Cache, Entry, Flight, FlightGuard, Meta};
use guard::{BlockedAddr, DnsCache, GuardedResolver, IpRules};
use reqwest::{Method, header::{HeaderMap, HeaderName, HeaderValue}};
use rustc_hash::FxHashMap;
use std::{net::IpAddr, path::PathBuf, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use url::{Host, Position};

#[derive(Clone, Debug)]
pub struct NetConfig {
    pub user_agent: String,
    pub accept_language: String,
    pub proxy: Option<String>,
    pub allow_private_network: bool,
    pub obey_robots: bool,
    pub adblock_lists: Vec<PathBuf>,
    pub block_urls: Vec<String>,
    pub block_cidrs: Vec<String>, // '-' prefix = allow
    pub insecure_tls: bool,
    /// Time to response headers, and longest pause while reading a body.
    pub timeout: Duration,
    pub stealth: bool,
    pub cache_bytes: usize, // 0 = no cache
    pub options: NetOptions,
}
impl Default for NetConfig {
    fn default() -> Self {
        Self { user_agent: default_user_agent().into(), accept_language: "en-US,en;q=0.9".into(), proxy: None, allow_private_network: false, obey_robots: false, adblock_lists: vec![], block_urls: vec![],
            block_cidrs: vec![], insecure_tls: false, timeout: Duration::from_secs(30), stealth: false, cache_bytes: 256 << 20, options: Default::default() }
    }
}
pub fn default_user_agent() -> &'static str {
    if cfg!(target_os = "macos") { "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36" }
    else if cfg!(windows) { "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36" }
    else { "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36" }
}

/// `Subdocument` = iframe: ad rules apply to it, but not to `Document`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ResourceKind { Document, Subdocument, Script, Stylesheet, Fetch, Xhr, Image, /** sendBeacon */ Ping, /** main script of a worker */ Worker, /** audio and video */ Media, #[default] Other }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RedirectMode { #[default] Follow, Manual, Error }

#[derive(Clone)]
pub struct Request {
    pub url: Url, pub method: String, pub headers: Vec<(String, String)>, pub body: Option<Bytes>, pub kind: ResourceKind,
    pub referrer: Option<String>,
    /// The page that makes the request; None for navigations started by the user.
    pub page_url: Option<Url>,
    /// The page has no origin of its own, whatever its address says (a sandboxed frame): every server is another origin for it.
    pub opaque: bool,
    pub redirect: RedirectMode, pub jar: Option<Arc<CookieJar>>, pub user_agent: Option<String>, pub proxy: Option<String>,
    /// Cross-origin rules; None = not made by a script.
    pub cors: Option<Cors>,
    pub overrides: Option<Arc<Overrides>>,
    /// Asked before every redirect is followed.
    pub hops: Option<Arc<dyn Hops>>,
}
/// A page may forbid where a request is sent on to (Content-Security-Policy).
pub trait Hops: Send + Sync + std::fmt::Debug { fn allows(&self, to: &Url) -> bool; }
impl Request {
    pub fn get(url: Url) -> Self {
        Self { url, method: "GET".into(), headers: vec![], body: None, kind: ResourceKind::Document, referrer: None, page_url: None, opaque: false,
            redirect: RedirectMode::Follow, jar: None, user_agent: None, proxy: None, cors: None, overrides: None, hops: None }
    }
}

/// Can this header be sent? For the place where it is set, so that the requests do not fail later.
pub fn check_header(name: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(HeaderName::from_bytes(name.as_bytes()).is_ok(), "bad header name {name:?}");
    anyhow::ensure!(HeaderValue::from_bytes(value.as_bytes()).is_ok(), "the value of the header {name} has a line break or another control character");
    Ok(())
}

#[derive(Clone, Debug)]
pub enum NetError {
    Blocked(String), Robots(String), Dns(String), Connect(String), Tls(String), Timeout, TooManyRedirects, RedirectNotAllowed,
    InvalidUrl(String), Unsupported(String), Protocol(String), Body(String),
    /// Refused by the cross-origin rules.
    Cors(String), TooLarge(usize),
}
fn refused(e: &reqwest::Error) -> bool {
    let mut c: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(x) = c { if x.downcast_ref::<std::io::Error>().is_some_and(|i| matches!(i.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset)) { return true } c = x.source() }
    false
}
impl NetError {
    /// Chrome's name for this failure.
    pub fn code(&self) -> &'static str {
        match self {
            NetError::Blocked(_) | NetError::Robots(_) => "net::ERR_BLOCKED_BY_CLIENT",
            NetError::Dns(_) => "net::ERR_NAME_NOT_RESOLVED",
            NetError::Connect(_) => "net::ERR_CONNECTION_FAILED",
            NetError::Tls(_) => "net::ERR_CERT_INVALID",
            NetError::Timeout => "net::ERR_TIMED_OUT",
            NetError::TooManyRedirects => "net::ERR_TOO_MANY_REDIRECTS",
            NetError::RedirectNotAllowed | NetError::Cors(_) | NetError::TooLarge(_) => "net::ERR_FAILED",
            NetError::InvalidUrl(_) => "net::ERR_INVALID_URL",
            NetError::Unsupported(_) => "net::ERR_UNKNOWN_URL_SCHEME",
            NetError::Protocol(_) => "net::ERR_INVALID_RESPONSE",
            NetError::Body(_) => "net::ERR_CONTENT_DECODING_FAILED",
        }
    }
    pub(crate) fn from_reqwest(e: reqwest::Error) -> Self {
        let e = e.without_url(); // whoever asked knows it, and says it once
        let mut msg = String::new();
        let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(&e);
        let mut last = String::new();
        let mut tls = false;
        while let Some(x) = cur {
            if let Some(b) = x.downcast_ref::<BlockedAddr>() { return NetError::Blocked(b.to_string()) }
            let s = x.to_string();
            tls |= s.contains("certificate") || s.contains("TLS") || s.contains("tls");
            if !s.is_empty() && s != last && !last.contains(&s) { if !msg.is_empty() { msg.push_str(": ") } msg.push_str(&s) }
            last = s;
            cur = x.source();
        }
        if e.is_timeout() { NetError::Timeout }
        else if e.is_dns() { NetError::Dns(msg) }
        else if tls { NetError::Tls(msg) }
        else if e.is_connect() { NetError::Connect(msg) }
        else if e.is_decode() || e.is_body() { NetError::Body(msg) }
        else { NetError::Protocol(msg) }
    }
}
/// The same text with `***` for the password of every address in it (`http://user:password@host/`).
pub fn hide_passwords(text: &str) -> std::borrow::Cow<'_, str> {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(i) = rest.find("://").map(|i| i + 3) {
        let end = rest[i..].find(|c: char| matches!(c, '/' | '?' | '#' | '\\' | '"' | '\'' | '<' | '>') || c.is_whitespace()).map_or(rest.len(), |n| i + n);
        // The last @ counts, as in a browser.
        let login = rest[i..end].rfind('@').map(|at| i + at);
        match login.and_then(|at| rest[i..at].find(':').map(|c| (i + c + 1, at))).filter(|(from, at)| from < at) {
            Some((from, at)) => { out.push_str(&rest[..from]); out.push_str("***"); rest = &rest[at..] }
            None => { out.push_str(&rest[..end]); rest = &rest[end..] }
        }
    }
    if out.is_empty() { return text.into() }
    out.push_str(rest);
    out.into()
}
impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.code())?;
        match self {
            NetError::Blocked(s) | NetError::Robots(s) | NetError::Dns(s) | NetError::Connect(s) | NetError::Tls(s) | NetError::InvalidUrl(s)
            | NetError::Unsupported(s) | NetError::Protocol(s) | NetError::Body(s) => write!(f, " ({})", hide_passwords(s)),
            NetError::Cors(s) => write!(f, " (blocked by CORS policy: {s})"),
            NetError::TooLarge(n) => write!(f, " (the response is larger than {n} bytes)"),
            _ => Ok(()),
        }
    }
}
impl std::error::Error for NetError {}

pub struct Response {
    /// Final URL, after redirects.
    pub url: Url,
    pub status: u16, pub status_text: String,
    /// Names are lower case.
    pub headers: Vec<(String, String)>,
    pub body: BodyStream, pub from_cache: bool,
    /// URLs that answered with a redirect, in order, with their status.
    pub redirects: Vec<(Url, u16)>,
    /// This answer or one of the redirects before it came from another origin than the page.
    pub cross_origin: bool,
}
impl Response {
    pub fn header(&self, name: &str) -> Option<&str> { self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()) }
    pub async fn bytes(self) -> Result<Bytes, NetError> { self.body.bytes().await }
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, NetError> { self.body.chunk().await }
}

/// Response body; decompressed.
pub struct BodyStream(Body);
enum Body { Empty, Full(Bytes), Net { resp: reqwest::Response, pause: Duration, tee: Option<Tee>, end: Option<Instant>, left: usize, max: usize, _permits: options::Permits } }
/// Copies the body into the cache when it has been read to the end.
struct Tee { buf: Vec<u8>, cache: Arc<Cache>, url: String, status: u16, status_text: String, headers: Vec<(String, String)>, meta: Meta }

const MAX_BODY: usize = if cfg!(test) { 1 << 20 } else { 1 << 30 }; // after decompression
impl From<Bytes> for BodyStream { fn from(b: Bytes) -> Self { BodyStream(if b.is_empty() { Body::Empty } else { Body::Full(b) }) } }
impl BodyStream {
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, NetError> {
        match &mut self.0 {
            Body::Empty => Ok(None),
            Body::Full(b) => { let b = std::mem::take(b); self.0 = Body::Empty; Ok(Some(b)) }
            Body::Net { resp, pause, tee, end, left, max, .. } => {
                let pause = end.map_or(*pause, |e| e.saturating_duration_since(Instant::now()).min(*pause));
                let c = tokio::time::timeout(pause, resp.chunk()).await.map_err(|_| NetError::Timeout)?.map_err(NetError::from_reqwest)?;
                if let Some(c) = &c { *left = left.checked_sub(c.len()).ok_or(NetError::TooLarge(*max))? }
                match &c {
                    Some(c) => if let Some(t) = tee {
                        if t.buf.len() + c.len() > t.cache.max_entry() { *tee = None } else { t.buf.extend_from_slice(c) }
                    },
                    None => {
                        if let Some(t) = tee.take() { t.cache.put(&t.url, t.status, t.status_text, t.headers, t.buf.into(), t.meta); }
                        self.0 = Body::Empty;
                    }
                }
                Ok(c)
            }
        }
    }
    pub async fn bytes(mut self) -> Result<Bytes, NetError> {
        let Some(first) = self.chunk().await? else { return Ok(Bytes::new()) };
        let Some(second) = self.chunk().await? else { return Ok(first) };
        let mut v = Vec::with_capacity((first.len() + second.len()) * 2);
        v.extend_from_slice(&first);
        v.extend_from_slice(&second);
        while let Some(c) = self.chunk().await? {
            v.extend_from_slice(&c);
        }
        Ok(v.into())
    }
}

/// The HTTP client of one proxy setting, plus an HTTP/1.1-only one (WebSocket needs it) and one that takes any version, made on first use.
pub(crate) struct Clients { http: reqwest::Client, ws: OnceLock<reqwest::Client>, any: OnceLock<reqwest::Client>, version: HttpVersion, proxy: Option<Url>, builder: Box<dyn Fn(HttpVersion) -> anyhow::Result<reqwest::Client> + Send + Sync> }
impl Clients {
    pub(crate) fn ws(&self) -> &reqwest::Client { self.ws.get_or_init(|| (self.builder)(HttpVersion::Http1).unwrap_or_else(|_| self.http.clone())) }
    /// A page can ask for another version than the usual one. HTTP/2 needs https.
    fn pick(&self, version: HttpVersion, url: &Url) -> &reqwest::Client {
        match version {
            HttpVersion::Http2 if url.scheme() != "https" => self.ws(),
            v if v == self.version => &self.http,
            HttpVersion::Http1 => self.ws(),
            v => self.any.get_or_init(|| (self.builder)(v).unwrap_or_else(|_| self.http.clone())),
        }
    }
}
pub(crate) struct AgentHeaders { ua: HeaderValue, brands: Option<(HeaderValue, HeaderValue, HeaderValue)> } // sec-ch-ua, -mobile, -platform

type RobotsSlot = Arc<tokio::sync::Mutex<Option<(Instant, Arc<robots::Robots>)>>>;
pub struct NetClient {
    cfg: NetConfig,
    rules: Arc<IpRules>, dns: Arc<DnsCache>, filter: filter::Filter, cache: Arc<Cache>,
    main: Arc<Clients>, proxied: Mutex<FxHashMap<String, Arc<Clients>>>,
    agent: AgentHeaders, robots: Mutex<FxHashMap<String, RobotsSlot>>,
    extra: HeaderMap, limits: options::Limits, preflights: cors::Preflights, signer: Option<bot_auth::Signer>,
}

fn agent_headers(ua: &str) -> Result<AgentHeaders, NetError> {
    let value = |s: &str| HeaderValue::from_str(s).map_err(|_| NetError::Protocol("bad User-Agent".into()));
    let brands = ua.split_once("Chrome/").map(|(_, r)| r.split('.').next().unwrap_or("")).filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())).map(|v| {
        let platform = if ua.contains("Android") { "Android" } else if ua.contains("Windows") { "Windows" } else if ua.contains("Mac OS X") { "macOS" } else { "Linux" };
        Ok::<_, NetError>((value(&format!("\"Chromium\";v=\"{v}\", \"Google Chrome\";v=\"{v}\", \"Not_A Brand\";v=\"24\""))?,
            HeaderValue::from_static(if ua.contains("Mobile") { "?1" } else { "?0" }), value(&format!("\"{platform}\""))?))
    }).transpose()?;
    Ok(AgentHeaders { ua: value(ua)?, brands })
}

/// The address of a proxy; http:// is added when the scheme is missing.
pub fn proxy_url(p: &str) -> anyhow::Result<Url> {
    let u = Url::parse(&if p.contains("://") { p.to_string() } else { format!("http://{p}") })?;
    anyhow::ensure!(matches!(u.scheme(), "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"), "proxy scheme {} is not supported", u.scheme());
    Ok(u)
}
/// Makes a client. A small Linux may have no certificates at all, and then no client can be made, not even for http.
/// The list of Mozilla takes their place, as WebSockets use it. Not when somebody named a file or folder with their own.
pub fn build_client(make: impl Fn() -> reqwest::Result<reqwest::ClientBuilder>) -> reqwest::Result<reqwest::Client> {
    let first = match make()?.build() { Ok(c) => return Ok(c), Err(e) => e };
    if cfg!(any(target_os = "macos", windows)) || ["SSL_CERT_FILE", "SSL_CERT_DIR"].iter().any(|v| std::env::var_os(v).is_some()) { return Err(first) }
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c).ok());
    make()?.tls_certs_only(roots).build().map_err(|_| first)
}
fn build_clients(cfg: &NetConfig, rules: &Arc<IpRules>, dns: &Arc<DnsCache>, proxy: Option<&str>) -> anyhow::Result<Arc<Clients>> {
    let proxy = proxy.map(proxy_url).transpose()?;
    let (rules, dns, insecure, connect) = (rules.clone(), dns.clone(), cfg.insecure_tls, cfg.options.connect_timeout.unwrap_or(cfg.timeout.min(Duration::from_secs(15))));
    let (certs, version) = (cfg.options.certificates()?, cfg.options.http_version);
    let bearer = cfg.options.proxy_bearer_token.as_ref().map(|t| HeaderValue::from_str(&format!("Bearer {t}"))).transpose()?;
    let named = proxy.clone();
    let builder = Box::new(move |version: HttpVersion| Ok(build_client(|| {
        let resolver = GuardedResolver { rules: rules.clone(), cache: dns.clone(), exempt: proxy.as_ref().and_then(|p| p.host_str()).map(str::to_string) };
        let mut b = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).referer(false)
            .dns_resolver(Arc::new(resolver)).pool_max_idle_per_host(512).pool_idle_timeout(Duration::from_secs(90)).connect_timeout(connect)
            .tcp_nodelay(true).tcp_keepalive(Duration::from_secs(60)).http1_title_case_headers()
            .http2_initial_stream_window_size(6 << 20).http2_initial_connection_window_size(15 << 20).tls_danger_accept_invalid_certs(insecure)
            .no_gzip().no_brotli().no_zstd().no_deflate(); // unpack.rs does it
        if let Some(p) = &proxy {
            let mut x = reqwest::Proxy::all(p.as_str())?;
            if let Some(t) = &bearer { x = x.custom_http_auth(t.clone()) }
            b = b.proxy(x);
        }
        for c in &certs { b = b.add_root_certificate(c.clone()) }
        if version == HttpVersion::Http1 { b = b.http1_only() } else if version == HttpVersion::Http2 { b = b.http2_prior_knowledge() }
        Ok(b)
    })?));
    Ok(Arc::new(Clients { http: builder(version)?, ws: OnceLock::new(), any: OnceLock::new(), version, proxy: named, builder }))
}

fn accept(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Document | ResourceKind::Subdocument => "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8",
        ResourceKind::Stylesheet => "text/css,*/*;q=0.1",
        ResourceKind::Image => "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
        _ => "*/*",
    }
}
fn text(v: &HeaderValue) -> String {
    match std::str::from_utf8(v.as_bytes()) { Ok(s) => s.to_string(), Err(_) => v.as_bytes().iter().map(|b| *b as char).collect() }
}
impl Request {
    /// Origin of the page that asks
    pub fn page_origin(&self) -> Option<url::Origin> { self.page_url.as_ref().map(|p| if self.opaque { url::Origin::new_opaque() } else { p.origin() }) }
}
fn site_context(req: &Request, url: &Url, method: &Method) -> SiteContext {
    match &req.page_url {
        None => SiteContext::SameSite,
        Some(_) if req.opaque => SiteContext::CrossSite,
        Some(p) if p.origin() == url.origin() || same_site(p, url) => SiteContext::SameSite,
        Some(_) if req.kind == ResourceKind::Document && (method == Method::GET || method == Method::HEAD) => SiteContext::CrossSiteNavigation,
        Some(_) => SiteContext::CrossSite,
    }
}
/// `Origin` header value. It is "null" once another site has redirected to a further one (`tainted`).
fn own_origin(req: &Request, tainted: bool) -> Option<String> {
    let p = req.page_url.as_ref()?;
    Some(if tainted || req.opaque { "null".into() } else { p.origin().ascii_serialization() })
}
/// Referrer that `to` may see when `from` links to it (strict-origin-when-cross-origin).
pub fn referrer_for(from: &Url, to: &Url) -> Option<String> {
    if !network(from) { return None }
    if from.origin() == to.origin() { let mut r = from.clone(); r.set_fragment(None); let _ = r.set_username(""); let _ = r.set_password(None); return Some(r.into()) }
    (from.scheme() != "https" || to.scheme() == "https").then(|| format!("{}/", from.origin().ascii_serialization()))
}
fn network(url: &Url) -> bool { matches!(url.scheme(), "http" | "https") }

/// `data:` URL -> (media type, bytes).
pub fn parse_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).map(|_| &url[5..])?;
    let (meta, data) = rest.split('#').next()?.split_once(',')?;
    let mut raw = Vec::with_capacity(data.len());
    let b = data.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => { raw.push(h << 4 | l); i += 3 }
            (c, ..) => { raw.push(c); i += 1 }
        }
    }
    let meta = meta.trim();
    let (mime, b64) = match meta.len().checked_sub(6).and_then(|n| meta.get(n..)) {
        Some(e) if e.eq_ignore_ascii_case("base64") && meta[..meta.len() - 6].trim_end().ends_with(';') => (meta[..meta.len() - 6].trim_end().trim_end_matches(';'), true),
        _ => (meta, false),
    };
    if b64 {
        let (mut out, mut acc, mut n) = (Vec::with_capacity(raw.len() * 3 / 4), 0u32, 0);
        for c in raw {
            let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, b'=' => continue, c if c.is_ascii_whitespace() => continue, _ => return None };
            acc = acc << 6 | v as u32;
            n += 6;
            if n >= 8 { n -= 8; out.push((acc >> n) as u8) }
        }
        raw = out;
    }
    let mime = if mime.is_empty() { "text/plain;charset=US-ASCII".into() } else if mime.starts_with(';') { format!("text/plain{mime}") } else { mime.to_string() };
    Some((mime, raw))
}

impl NetClient {
    pub fn new(mut cfg: NetConfig) -> anyhow::Result<Arc<Self>> {
        if let Some(s) = cfg.options.user_agent_suffix.as_deref().filter(|s| !s.is_empty()) { cfg.user_agent = format!("{} {s}", cfg.user_agent) }
        let mut extra = HeaderMap::new();
        for (k, v) in &cfg.options.headers { extra.append(HeaderName::from_bytes(k.as_bytes())?, HeaderValue::from_bytes(v.as_bytes())?); }
        let rules = Arc::new(IpRules::new(cfg.allow_private_network, &cfg.block_cidrs)?);
        let dns = Arc::new(DnsCache::default());
        let mut filter = filter::Filter::new(&cfg.block_urls, cfg.options.block_trackers.unwrap_or(cfg.stealth));
        for p in &cfg.adblock_lists {
            let t = std::fs::read(p).map_err(|e| anyhow::anyhow!("ad block list {}: {e}", p.display()))?;
            filter.add_list(&String::from_utf8_lossy(&t));
        }
        let signer = cfg.options.bot_auth.as_ref().map(bot_auth::Signer::new).transpose()?;
        tls::use_groups(&cfg.options.tls_groups)?;
        let main = build_clients(&cfg, &rules, &dns, cfg.proxy.as_deref())?;
        Ok(Arc::new(Self { agent: agent_headers(&cfg.user_agent)?, cache: Cache::with_dir(cfg.cache_bytes, cfg.options.cache_dir.clone(), cfg.options.cache_entries)?, extra, limits: options::Limits::new(&cfg.options), preflights: Default::default(), rules, dns, filter, main,
            proxied: Default::default(), robots: Default::default(), signer, cfg }))
    }
    pub fn config(&self) -> &NetConfig { &self.cfg }
    pub fn user_agent(&self) -> &str { &self.cfg.user_agent }

    pub(crate) fn clients(&self, proxy: Option<&str>) -> Result<Arc<Clients>, NetError> {
        let Some(p) = proxy.filter(|p| Some(*p) != self.cfg.proxy.as_deref()) else { return Ok(self.main.clone()) };
        let mut m = self.proxied.lock().unwrap();
        if let Some(c) = m.get(p) { return Ok(c.clone()) }
        let c = build_clients(&self.cfg, &self.rules, &self.dns, Some(p)).map_err(|e| NetError::Connect(format!("proxy: {e}")))?;
        m.insert(p.to_string(), c.clone());
        Ok(c)
    }

    /// Scheme, literal address and block list checks. Host names are checked again when they resolve.
    pub fn check_url(&self, url: &Url, kind: ResourceKind, page: Option<&Url>) -> Result<(), NetError> { self.check_with(url, kind, page, None) }
    /// Is this resource type switched off?
    pub fn skips(&self, kind: ResourceKind, o: Option<&Overrides>) -> bool { !o.and_then(|o| o.loads(kind)).unwrap_or_else(|| !self.cfg.options.skip.contains(&kind)) }
    fn check_with(&self, url: &Url, kind: ResourceKind, page: Option<&Url>, o: Option<&Overrides>) -> Result<(), NetError> {
        if !network(url) { return Err(NetError::Unsupported(format!("scheme {}", url.scheme()))) }
        if self.skips(kind, o) { return Err(NetError::Blocked(format!("loading of this resource type is switched off: {url}"))) }
        let ip = match url.host() {
            Some(Host::Ipv4(i)) => Some(IpAddr::V4(i)),
            Some(Host::Ipv6(i)) => Some(IpAddr::V6(i)),
            Some(Host::Domain(d)) => {
                let d = d.trim_end_matches('.');
                (d == "localhost" || d.ends_with(".localhost")).then_some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
            }
            None => return Err(NetError::InvalidUrl(url.to_string())),
        };
        if ip.is_some_and(|i| !self.rules.allowed(i)) { return Err(NetError::Blocked(format!("address blocked by network policy: {}", url.host_str().unwrap_or("")))) }
        if self.filter.blocked(url, kind, page) { return Err(NetError::Blocked(format!("URL matches a block rule: {url}"))) }
        Ok(())
    }

    pub async fn fetch(&self, req: Request) -> Result<Response, NetError> {
        if req.url.scheme() == "data" {
            let (mime, data) = parse_data_url(req.url.as_str()).ok_or_else(|| NetError::InvalidUrl("bad data: URL".into()))?;
            return Ok(Response { url: req.url, status: 200, status_text: "OK".into(), headers: vec![("content-type".into(), mime)], body: Bytes::from(data).into(), from_cache: false, redirects: vec![], cross_origin: false });
        }
        let clients = self.clients(req.proxy.as_deref())?;
        let custom = match req.user_agent.as_deref() { Some(u) if u != self.cfg.user_agent => Some(agent_headers(u)?), _ => None };
        let agent = custom.as_ref().unwrap_or(&self.agent);
        let mut method = Method::from_bytes(req.method.as_bytes()).map_err(|_| NetError::Protocol(format!("bad method {}", req.method)))?;
        let mut user = HeaderMap::with_capacity(req.headers.len());
        for (k, v) in &req.headers {
            let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_bytes(v.as_bytes())) else { return Err(NetError::Protocol(format!("bad header {k}"))) };
            if matches!(k.as_str(), "content-length" | "connection" | "transfer-encoding" | "keep-alive" | "upgrade" | "te") { continue }
            user.append(k, v);
        }
        let mut url = req.url.clone();
        let mut body = req.body.clone();
        let mut redirects = vec![];
        let page = req.page_origin();
        let without_cookies = req.cors.as_ref().map(|_| Request { jar: None, ..req.clone() });
        let rules = req.cors.as_ref().filter(|_| self.cfg.options.cors);
        let over = req.overrides.as_deref();
        let robots = over.and_then(|o| o.obey_robots).unwrap_or(self.cfg.obey_robots);
        let (mut cross, mut tainted) = (false, false); // both stay true after a redirect back
        if req.kind == ResourceKind::Document { self.check_with(&url, req.kind, None, over)?; self.limits.pace(&url).await }
        loop {
            self.check_with(&url, req.kind, req.page_url.as_ref(), over)?;
            cross |= page.as_ref().is_some_and(|p| *p != url.origin());
            let origin = if cross { own_origin(&req, tainted) } else { None };
            if let (Some(c), Some(o)) = (rules.filter(|_| cross), &origin) {
                if c.mode == CorsMode::SameOrigin { return Err(NetError::Cors("a request in same-origin mode went to another origin".into())) }
                if c.mode == CorsMode::Cors { self.preflight(&req, c, &clients, agent, &url, &method, o).await? }
            }
            let send = match (&req.cors, &without_cookies) { (Some(c), Some(w)) if c.credentials == Credentials::Omit || (cross && c.credentials == Credentials::SameOrigin) => w, _ => &req };
            if robots { self.check_robots(&url, &clients, agent, &req.overrides).await? }
            let mut r = self.hop(send, &clients, agent, &url, &method, &user, body.as_ref(), tainted).await?;
            if let (Some(c), Some(o)) = (rules.filter(|c| cross && c.mode == CorsMode::Cors), &origin) { cors::readable(&r, o, c.credentials == Credentials::Include)? }
            let next = if matches!(r.status, 301 | 302 | 303 | 307 | 308) { r.header("location").map(str::to_string) } else { None };
            let Some(loc) = next.filter(|_| req.redirect != RedirectMode::Manual) else { r.redirects = redirects; r.cross_origin = cross; return Ok(r) };
            if req.redirect == RedirectMode::Error { return Err(NetError::RedirectNotAllowed) }
            if redirects.len() >= self.cfg.options.max_redirects { return Err(NetError::TooManyRedirects) }
            let mut to = url.join(&loc).map_err(|_| NetError::InvalidUrl(loc))?;
            if to.fragment().is_none() { to.set_fragment(url.fragment()) }
            if req.hops.as_ref().is_some_and(|h| !h.allows(&to)) { return Err(NetError::Blocked("net::ERR_BLOCKED_BY_CSP: a redirect that the policy of the page forbids".into())) }
            if (r.status == 303 && method != Method::HEAD && method != Method::GET) || (matches!(r.status, 301 | 302) && method == Method::POST) {
                method = Method::GET;
                body = None;
                for h in ["content-type", "content-encoding", "content-language", "content-location"] { user.remove(h); }
            }
            tainted |= to.origin() != url.origin() && page.as_ref().is_some_and(|p| *p != url.origin());
            if rules.is_some_and(|c| c.mode == CorsMode::Cors) && !(to.username().is_empty() && to.password().is_none()) && (cross || page.as_ref().is_some_and(|p| *p != to.origin())) {
                return Err(NetError::Cors("a redirect to an address with a login in it".into()))
            }
            if to.origin() != url.origin() { for h in ["authorization", "cookie", "host", "proxy-authorization"] { user.remove(h); } }
            // Read a short redirect body so that the connection can be used again.
            if let Body::Net { resp, .. } = &mut r.body.0 { if resp.content_length().is_some_and(|n| n < 16384) { let _ = tokio::time::timeout(Duration::from_millis(200), async { while let Ok(Some(_)) = resp.chunk().await {} }).await; } }
            redirects.push((std::mem::replace(&mut url, to), r.status));
        }
    }

    /// The headers a request will go out with, for clients that watch: those of the caller, our own, and the cookies of now.
    /// What the connection adds (`host`, `content-length`) is not among them.
    pub fn outgoing(&self, req: &Request) -> Vec<(String, String)> {
        let custom = req.user_agent.as_deref().filter(|u| *u != self.cfg.user_agent).and_then(|u| agent_headers(u).ok());
        let mut user = HeaderMap::new(); for (k, v) in &req.headers { if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_bytes(v.as_bytes())) { user.append(k, v); } }
        let method = Method::from_bytes(req.method.as_bytes()).unwrap_or(Method::GET);
        self.headers(req, custom.as_ref().unwrap_or(&self.agent), &req.url, &method, &user, false).iter().map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect()
    }
    fn headers(&self, req: &Request, agent: &AgentHeaders, url: &Url, method: &Method, user: &HeaderMap, tainted: bool) -> HeaderMap {
        let mut h = HeaderMap::with_capacity(16 + user.len());
        let page = req.page_url.as_ref();
        let doc = matches!(req.kind, ResourceKind::Document | ResourceKind::Subdocument);
        if let Some((brands, mobile, platform)) = &agent.brands {
            h.insert("sec-ch-ua", brands.clone());
            h.insert("sec-ch-ua-mobile", mobile.clone());
            h.insert("sec-ch-ua-platform", platform.clone());
        }
        if doc { h.insert("upgrade-insecure-requests", HeaderValue::from_static("1")); }
        h.insert("user-agent", agent.ua.clone());
        h.insert("accept", HeaderValue::from_static(accept(req.kind)));
        let ctx = site_context(req, url, method);
        let site = match page {
            None => "none",
            Some(_) if req.page_origin().is_some_and(|p| p == url.origin()) => "same-origin",
            Some(_) if ctx == SiteContext::SameSite => "same-site",
            Some(_) => "cross-site",
        };
        let fetchy = matches!(req.kind, ResourceKind::Fetch | ResourceKind::Xhr) || req.cors.as_ref().is_some_and(|c| c.mode == CorsMode::Cors);
        h.insert("sec-fetch-site", HeaderValue::from_static(site));
        h.insert("sec-fetch-mode", HeaderValue::from_static(if doc { "navigate" } else if req.kind == ResourceKind::Worker { "same-origin" } else if fetchy { "cors" } else { "no-cors" }));
        if req.kind == ResourceKind::Document { h.insert("sec-fetch-user", HeaderValue::from_static("?1")); }
        h.insert("sec-fetch-dest", HeaderValue::from_static(match req.kind {
            ResourceKind::Document => "document", ResourceKind::Subdocument => "iframe", ResourceKind::Script => "script", ResourceKind::Stylesheet => "style", ResourceKind::Image => "image",
            ResourceKind::Worker => "worker", ResourceKind::Media => "video", _ => "empty",
        }));
        h.insert("accept-encoding", HeaderValue::from_static(if user.contains_key("range") { "identity" } else { "gzip, deflate, br, zstd" }));
        if let Ok(v) = HeaderValue::from_str(&self.cfg.accept_language) { h.insert("accept-language", v); }
        if let Some(r) = req.referrer.as_deref().and_then(|r| Url::parse(r).ok()).filter(network) {
            if let Some(v) = referrer_for(&r, url).and_then(|v| HeaderValue::from_str(&v).ok()) { h.insert("referer", v); }
        }
        if page.is_some() {
            if (fetchy && site != "same-origin") || !(method == Method::GET || method == Method::HEAD) {
                if let Some(v) = own_origin(req, tainted).and_then(|o| HeaderValue::from_str(&o).ok()) { h.insert("origin", v); }
            }
        }
        if let Some(j) = &req.jar {
            let c = j.header_for(url, true, ctx);
            if !c.is_empty() { if let Ok(v) = HeaderValue::from_bytes(c.as_bytes()) { h.insert("cookie", v); } }
        }
        for k in self.extra.keys() { h.remove(k); }
        for (k, v) in &self.extra { h.append(k, v.clone()); }
        if !user.is_empty() { h.extend(user.clone()) }
        h
    }

    /// One request without following redirects.
    #[allow(clippy::too_many_arguments)]
    async fn hop(&self, req: &Request, clients: &Clients, agent: &AgentHeaders, url: &Url, method: &Method, user: &HeaderMap, body: Option<&Bytes>, tainted: bool) -> Result<Response, NetError> {
        let mut h = self.headers(req, agent, url, method, user, tainted);
        let cacheable = self.cache.enabled() && *method == Method::GET && body.is_none() && url.password().is_none()
            && !["range", "authorization", "cache-control", "pragma", "if-none-match", "if-modified-since", "if-match", "if-range", "if-unmodified-since"].iter().any(|n| user.contains_key(*n));
        if !cacheable { return self.send(req, clients, url, method, h, body, None).await }

        let subresource = matches!(req.kind, ResourceKind::Script | ResourceKind::Worker | ResourceKind::Stylesheet | ResourceKind::Image);
        let jar = req.jar.as_ref().map_or(0, |j| j.id);
        let key = &url[..Position::AfterQuery];
        let mut old = None;
        let mut guard: Option<FlightGuard> = None;
        for attempt in 0..2 {
            old = self.cache.get(key, jar, &h);
            if let Some(e) = old.as_ref().filter(|e| e.fresh()) { return Ok(from_entry(url, e)) }
            if !subresource || attempt == 1 { break }
            match self.cache.flight(key, if h.contains_key("cookie") { jar } else { 0 }) {
                // It may have been stored between the lookup and here.
                Flight::Lead(g) => { guard = Some(g); if let Some(e) = self.cache.get(key, jar, &h).filter(|e| e.fresh()) { return Ok(from_entry(url, &e)) } break }
                Flight::Wait(mut rx) => { let _ = rx.changed().await; }
            }
        }
        if let Some(e) = &old {
            if let Some(v) = e.meta.etag.as_deref().and_then(|v| HeaderValue::from_str(v).ok()) { h.insert("if-none-match", v); }
            if let Some(v) = e.meta.last_modified.as_deref().and_then(|v| HeaderValue::from_str(v).ok()) { h.insert("if-modified-since", v); }
        }
        let mut r = self.send(req, clients, url, method, h.clone(), None, Some((key, &h, jar, subresource))).await?;
        if let (304, Some(e)) = (r.status, &old) {
            return Ok(from_entry(url, &self.cache.refresh(key, e, &r.headers, &h, jar, subresource)));
        }
        // Others wait for this one: read it all now, so that they never depend on how fast the caller reads.
        if guard.is_some() && matches!(&r.body.0, Body::Net { tee: Some(_), .. }) { r.body = r.body.bytes().await?.into() }
        Ok(r)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(&self, req: &Request, clients: &Clients, url: &Url, method: &Method, h: HeaderMap, body: Option<&Bytes>, store: Option<(&str, &HeaderMap, u64, bool)>) -> Result<Response, NetError> {
        let idempotent = body.is_none() && matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
        let permits = self.limits.enter(url).await;
        let end = self.cfg.options.time_limit(req.kind).map(|t| Instant::now() + t);
        let max = match self.cfg.options.max_response_bytes { 0 => MAX_BODY, n => n };
        let version = req.overrides.as_ref().and_then(|o| o.http_version).unwrap_or(clients.version);
        let http2 = version == HttpVersion::Http2 && url.scheme() == "https";
        let http = clients.pick(version, url);
        let (mut attempt, mut busy) = (0, 0u32);
        let resp = loop {
            let mut h = h.clone();
            if let Some(s) = &self.signer { s.sign(&mut h, url)? } // here, so that a second attempt has its own nonce
            let mut rq = http.request(method.clone(), url.clone()).headers(h);
            if let Some(b) = body { rq = rq.body(b.clone()) } else if matches!(*method, Method::POST | Method::PUT | Method::PATCH) { rq = rq.header("content-length", "0") }
            match tokio::time::timeout(end.map_or(self.cfg.timeout, |e| e.saturating_duration_since(Instant::now()).min(self.cfg.timeout)), rq.send()).await.map_err(|_| NetError::Timeout)? {
                Ok(r) => break r,
                // A pooled connection can be closed by the server just as it is used again.
                Err(e) if attempt == 0 && idempotent && !e.is_connect() && !e.is_timeout() && e.is_request() => attempt += 1,
                // A server with a full queue refuses connections for a moment.
                Err(e) if busy < 3 && e.is_connect() && refused(&e) => { busy += 1; tokio::time::sleep(Duration::from_millis(15 << (2 * busy - 2))).await }
                Err(e) => return Err(match NetError::from_reqwest(e) {
                    NetError::Connect(m) if http2 && m.contains("NoApplicationProtocol") => NetError::Connect("the server does not offer HTTP/2, the only version allowed".into()),
                    NetError::Protocol(m) if http2 && m.contains("http2 error") => NetError::Protocol(format!("{m}; only HTTP/2 is allowed, and the server may not speak it")),
                    e => e,
                }),
            }
        };
        let resp = match &self.cfg.options.received { Some(n) => received::count(resp, n.clone()), None => resp };
        let resp = unpack::unpack(resp).await.map_err(NetError::Protocol)?;
        let status = resp.status().as_u16();
        if let Some(j) = &req.jar { for v in resp.headers().get_all("set-cookie") { j.set_from_response(url, &text(v), site_context(req, url, method)) } }
        let headers: Vec<(String, String)> = resp.headers().iter().map(|(k, v)| (k.as_str().to_string(), text(v))).collect();
        let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
        let tee = store.and_then(|(key, sent, jar, sub)| {
            if resp.content_length().is_some_and(|n| n as usize > self.cache.max_entry()) { return None }
            let meta = cache::storable(status, &headers, sent, jar, sub)?;
            Some(Tee { buf: Vec::with_capacity(resp.content_length().unwrap_or(0) as usize), cache: self.cache.clone(), url: key.to_string(), status, status_text: status_text.clone(), headers: headers.clone(), meta })
        });
        let empty = *method == Method::HEAD || matches!(status, 204 | 304);
        if !empty && resp.content_length().is_some_and(|n| n > max as u64) { return Err(NetError::TooLarge(max)) }
        let body = if empty { BodyStream(Body::Empty) } else { BodyStream(Body::Net { resp, pause: self.cfg.timeout, tee, end, left: max, max, _permits: permits }) };
        Ok(Response { url: url.clone(), status, status_text, headers, body, from_cache: false, redirects: vec![], cross_origin: false })
    }

    async fn check_robots(&self, url: &Url, clients: &Clients, agent: &AgentHeaders, over: &Option<Arc<Overrides>>) -> Result<(), NetError> {
        if url.path() == "/robots.txt" { return Ok(()) }
        let origin = url.origin().ascii_serialization();
        let slot = {
            let mut m = self.robots.lock().unwrap();
            if m.len() > 20_000 { m.clear() }
            m.entry(origin).or_default().clone()
        };
        let mut g = slot.lock().await;
        let rules = match &*g {
            Some((t, r)) if t.elapsed() < Duration::from_secs(3600) => r.clone(),
            _ => { let r = Arc::new(self.load_robots(url, clients, agent, over).await); *g = Some((Instant::now(), r.clone())); r }
        };
        drop(g);
        if rules.allowed(&url[Position::BeforePath..Position::AfterQuery]) { Ok(()) } else { Err(NetError::Robots(format!("robots.txt disallows {url}"))) }
    }
    /// The Content-Signal preferences in the robots.txt of this origin; None when that file was not asked for or the site did not answer.
    pub async fn content_signals(&self, url: &Url) -> Option<Vec<(String, String)>> {
        let slot = self.robots.lock().unwrap().get(&url.origin().ascii_serialization()).cloned()?;
        let g = slot.lock().await;
        g.as_ref().filter(|(_, r)| r.answered).map(|(_, r)| r.signals.clone())
    }
    async fn load_robots(&self, url: &Url, clients: &Clients, agent: &AgentHeaders, over: &Option<Arc<Overrides>>) -> robots::Robots {
        let Ok(mut at) = url.join("/robots.txt") else { return robots::Robots::allow_all() };
        let mut req = Request::get(at.clone());
        req.kind = ResourceKind::Other;
        req.overrides = over.clone();
        for _ in 0..6 {
            if self.check_url(&at, ResourceKind::Other, None).is_err() { break }
            // When the host cannot be reached, the page request itself reports the error.
            let Ok(mut r) = self.hop(&req, clients, agent, &at, &Method::GET, &HeaderMap::new(), None, false).await else { break };
            match r.status {
                200..=299 => {
                    let mut b = vec![];
                    while b.len() < 512 << 10 { match r.chunk().await { Ok(Some(c)) => b.extend_from_slice(&c), Ok(None) => break, Err(_) => return robots::Robots::deny_all() } }
                    b.truncate(512 << 10);
                    return robots::Robots::parse(&String::from_utf8_lossy(&b), "rlight");
                }
                300..=399 => match r.header("location").and_then(|l| at.join(l).ok()) { Some(n) => at = n, None => break },
                400..=499 => return robots::Robots::missing(),
                500..=599 => return robots::Robots::deny_all(),
                _ => break,
            }
        }
        robots::Robots::allow_all()
    }
}

fn from_entry(url: &Url, e: &Entry) -> Response {
    Response { url: url.clone(), status: e.status, status_text: e.status_text.clone(), headers: e.headers.clone(), body: e.body.clone().into(), from_cache: true, redirects: vec![], cross_origin: false }
}

#[cfg(test)]
mod tests;
