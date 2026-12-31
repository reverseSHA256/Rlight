//! Less common client settings, plus the request limits built from them.
use crate::{BotAuth, NetError, ResourceKind};
use rustc_hash::FxHashMap;
use std::{path::PathBuf, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

/// `Http2`: https must be HTTP/2. Plain http and WebSockets use HTTP/1.1 in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HttpVersion { #[default] Auto, Http1, Http2 }

/// 0 = no limit, unless a field says otherwise.
#[derive(Clone, Debug)]
pub struct NetOptions {
    /// Added to every request that does not set the same header itself.
    pub headers: Vec<(String, String)>,
    pub user_agent_suffix: Option<String>,
    pub proxy_bearer_token: Option<String>,
    pub connect_timeout: Option<Duration>,
    /// Adds up the bytes of all answers as they are on the wire: headers, and bodies before they are unpacked.
    pub received: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    /// Longest time for one request, body included.
    pub transfer_timeout: Option<Duration>,
    /// The same, for script files.
    pub script_timeout: Option<Duration>,
    pub max_response_bytes: usize,
    pub max_requests: usize,
    pub max_host_requests: usize,
    /// None = no limit, 0 = no WebSockets.
    pub max_websockets: Option<usize>,
    /// Pause between page loads from one host; the first `host_burst` need no pause.
    pub host_delay: Duration,
    pub host_burst: u32,
    pub ca_files: Vec<PathBuf>, pub ca_dirs: Vec<PathBuf>,
    /// Never requested.
    pub skip: Vec<ResourceKind>,
    /// Requested for every element that names one, also when no script waits for it (image, media, style sheet). Media needs this.
    pub load: Vec<ResourceKind>,
    pub max_redirects: usize, // 0 = none allowed
    /// Page loads started by the pages themselves, one after the other.
    pub max_navigations: u32,
    /// None = only in stealth mode.
    pub block_trackers: Option<bool>,
    pub cache_dir: Option<PathBuf>, pub cache_entries: usize, // files, 0 = no limit
    pub http_version: HttpVersion,
    /// Key exchange groups offered in TLS, best first; empty = the usual ones. Holds for the whole process.
    pub tls_groups: Vec<String>,
    /// Sign every HTTP request.
    pub bot_auth: Option<BotAuth>,
    pub cors: bool,
    /// Read at the start: JSON or Netscape format.
    pub cookie_files: Vec<PathBuf>,
    /// Read at the start when it exists, written by `Browser::save_storage`.
    pub cookie_jar: Option<PathBuf>,
}
impl Default for NetOptions {
    fn default() -> Self {
        Self { headers: vec![], user_agent_suffix: None, proxy_bearer_token: None, received: None, connect_timeout: None, transfer_timeout: None, script_timeout: None, max_response_bytes: 0,
            max_requests: 0, max_host_requests: 0, max_websockets: None, host_delay: Duration::ZERO, host_burst: 1, ca_files: vec![], ca_dirs: vec![], skip: vec![], load: vec![],
            max_redirects: 20, max_navigations: 50, block_trackers: None, cache_dir: None, cache_entries: 10_000, http_version: HttpVersion::Auto, tls_groups: vec![], bot_auth: None, cors: true, cookie_files: vec![], cookie_jar: None }
    }
}
impl NetOptions {
    pub fn loads(&self, kind: ResourceKind) -> bool { !self.load.is_empty() && self.load.contains(&kind) && !self.skip.contains(&kind) }
    pub(crate) fn certificates(&self) -> anyhow::Result<Vec<reqwest::Certificate>> {
        let mut out = vec![];
        let read = |p: &PathBuf| std::fs::read(p).map_err(|e| anyhow::anyhow!("CA file {}: {e}", p.display()));
        for p in &self.ca_files {
            let c = reqwest::Certificate::from_pem_bundle(&read(p)?)?;
            anyhow::ensure!(!c.is_empty(), "CA file {}: no PEM certificate in it", p.display());
            out.extend(c);
        }
        for d in &self.ca_dirs {
            let before = out.len();
            for f in std::fs::read_dir(d).map_err(|e| anyhow::anyhow!("CA directory {}: {e}", d.display()))? {
                let p = f?.path();
                if p.is_file() { if let Ok(c) = reqwest::Certificate::from_pem_bundle(&read(&p)?) { out.extend(c) } }
            }
            anyhow::ensure!(out.len() > before, "CA directory {}: no PEM certificate in it", d.display());
        }
        Ok(out)
    }
    pub(crate) fn time_limit(&self, kind: ResourceKind) -> Option<Duration> {
        let script = self.script_timeout.filter(|_| matches!(kind, ResourceKind::Script | ResourceKind::Worker));
        match (self.transfer_timeout, script) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) }
    }
}

/// Settings of one page that differ from those of the client; None = as the client is set up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides { pub obey_robots: Option<bool>, pub http_version: Option<HttpVersion>, /// Resource types to load or not
    pub load: Vec<(ResourceKind, bool)> }
impl Overrides {
    pub fn loads(&self, kind: ResourceKind) -> Option<bool> { self.load.iter().find(|(k, _)| *k == kind).map(|(_, on)| *on) }
    pub fn set_load(&mut self, kind: ResourceKind, on: bool) { self.load.retain(|(k, _)| *k != kind); self.load.push((kind, on)) }
}

type PerHost<T> = Mutex<FxHashMap<String, T>>;
pub(crate) struct Limits { all: Option<Arc<Semaphore>>, hosts: PerHost<Arc<Semaphore>>, per_host: usize, pub ws: Option<Arc<Semaphore>>, next: PerHost<Instant>, delay: Duration, burst: u32 }
/// Held until the body has been read or dropped.
pub(crate) type Permits = (Option<OwnedSemaphorePermit>, Option<OwnedSemaphorePermit>);
impl Limits {
    pub fn new(o: &NetOptions) -> Self {
        let sem = |n: usize| Arc::new(Semaphore::new(n.min(Semaphore::MAX_PERMITS)));
        Self { all: (o.max_requests > 0).then(|| sem(o.max_requests)), hosts: Default::default(), per_host: o.max_host_requests, ws: o.max_websockets.map(sem),
            next: Default::default(), delay: o.host_delay, burst: o.host_burst.max(1) }
    }
    pub async fn enter(&self, url: &Url) -> Permits {
        // The host comes first: a request waiting for its host must not use up a general place.
        let host = if self.per_host > 0 {
            let s = {
                let mut m = self.hosts.lock().unwrap();
                if m.len() > 10_000 { m.retain(|_, s| Arc::strong_count(s) > 1) }
                m.entry(host_key(url)).or_insert_with(|| Arc::new(Semaphore::new(self.per_host))).clone()
            };
            s.acquire_owned().await.ok()
        } else { None };
        let all = match &self.all { Some(s) => s.clone().acquire_owned().await.ok(), None => None };
        (host, all)
    }
    /// Wait for this host's turn.
    pub async fn pace(&self, url: &Url) {
        if self.delay.is_zero() { return }
        let at = turn(&mut self.next.lock().unwrap(), &host_key(url), Instant::now(), self.delay, self.burst);
        tokio::time::sleep_until(at.into()).await
    }
    pub fn websocket(&self) -> Result<Option<OwnedSemaphorePermit>, NetError> {
        self.ws.clone().map(|s| s.try_acquire_owned().map_err(|_| NetError::Blocked("too many WebSockets".into()))).transpose()
    }
}
fn host_key(u: &Url) -> String { format!("{}:{}", u.host_str().unwrap_or(""), u.port_or_known_default().unwrap_or(0)) }
fn turn(m: &mut FxHashMap<String, Instant>, host: &str, now: Instant, delay: Duration, burst: u32) -> Instant {
    if m.len() > 10_000 { m.retain(|_, t| *t > now) }
    let t = m.entry(host.to_string()).or_insert(now);
    let base = (*t).max(now);
    *t = base + delay;
    base.checked_sub(delay * (burst - 1)).map_or(now, |x| x.max(now))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turns_follow_delay_and_burst() {
        let (mut m, now, d) = (FxHashMap::default(), Instant::now(), Duration::from_secs(1));
        let t: Vec<u64> = (0..4).map(|_| turn(&mut m, "a", now, d, 2).duration_since(now).as_secs()).collect();
        assert_eq!(t, [0, 0, 1, 2]);
        assert_eq!(turn(&mut m, "b", now, d, 2), now);
        assert_eq!(turn(&mut m, "a", now + d * 9, d, 2), now + d * 9);
    }
}
