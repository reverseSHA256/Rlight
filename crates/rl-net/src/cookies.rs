//! Cookie jar, one per browser context.
use crate::date;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::{RwLock, atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed}}};
use url::{Host, Url};

/// `domain` starts with a dot for cookies that also apply to subdomains.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Cookie {
    pub name: String, pub value: String, pub domain: String, pub path: String,
    pub expires: Option<f64>, pub http_only: bool, pub secure: bool, pub same_site: Option<String>,
}

/// How the request relates to the page that makes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteContext { SameSite, CrossSiteNavigation, CrossSite }

/// Browsers take no control character in a cookie. A tab would also break the columns of a cookie file.
fn control(b: u8) -> bool { b < 32 || b == 127 }
impl Cookie {
    /// Why no request can carry it.
    fn fault(&self) -> Option<&'static str> {
        let has = |s: &str| s.bytes().any(|b| control(b) || b == b';');
        Some(if has(&self.name) || self.name.contains('=') { "its name has a character that is not allowed (a line break or other control character, ; or =)" }
            else if has(&self.value) { "its value has a character that is not allowed (a line break or other control character, or ;)" }
            else if has(&self.domain) || has(&self.path) { "its domain or path has a character that is not allowed" }
            else if self.name.is_empty() && self.value.is_empty() { "it has neither a name nor a value" } else { return None })
    }
}

struct Stored { c: Cookie, seq: u64 }

pub struct CookieJar {
    map: RwLock<FxHashMap<String, Vec<Stored>>>, // key: domain without the leading dot
    len: AtomicUsize,
    seq: AtomicU64,
    pub(crate) id: u64, // cache partition
}
static JAR_ID: AtomicU64 = AtomicU64::new(1);
impl Default for CookieJar {
    fn default() -> Self { Self { map: Default::default(), len: AtomicUsize::new(0), seq: AtomicU64::new(0), id: JAR_ID.fetch_add(1, Relaxed) } }
}

const MAX_PER_DOMAIN: usize = 180;
const SHARED_HOSTS: &[&str] = &["github.io", "gitlab.io", "herokuapp.com", "vercel.app", "netlify.app", "pages.dev", "workers.dev", "web.app",
    "firebaseapp.com", "blogspot.com", "cloudfront.net", "s3.amazonaws.com", "azurewebsites.net", "appspot.com", "fly.dev", "onrender.com",
    "myshopify.com", "ngrok.io", "ngrok.app", "ngrok-free.app", "surge.sh", "glitch.me", "r2.dev", "github.dev", "run.app", "wordpress.com"];

/// Small stand-in for the public suffix list: single labels, "co.uk"-like pairs and big shared hosts.
pub fn is_public_suffix(d: &str) -> bool {
    match d.rsplit_once('.') {
        None => true,
        Some((sld, tld)) => SHARED_HOSTS.contains(&d)
            || (tld.len() == 2 && matches!(sld, "co" | "com" | "org" | "net" | "gov" | "edu" | "ac" | "ne" | "or" | "go" | "gob" | "nom" | "mil" | "ltd" | "plc" | "me" | "sch" | "nhs" | "gen" | "firm" | "ind" | "nic" | "res" | "gouv" | "govt" | "school" | "id" | "asn" | "ad" | "ed" | "gr" | "lg")),
    }
}
/// Registrable domain ("a.b.example.co.uk" -> "example.co.uk"); IPs and suffixes map to themselves.
pub fn site_of(host: &str) -> &str {
    if host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok() { return host }
    let mut cur = host;
    let mut prev = host;
    loop {
        if is_public_suffix(cur) { return prev }
        prev = cur;
        match cur.split_once('.') { Some((_, r)) => cur = r, None => return prev }
    }
}
pub fn same_site(a: &Url, b: &Url) -> bool {
    match (a.host_str(), b.host_str()) { (Some(x), Some(y)) => a.scheme() == b.scheme() && site_of(x) == site_of(y), _ => false }
}
fn trustworthy(u: &Url) -> bool {
    matches!(u.scheme(), "https" | "wss") || matches!(u.host(), Some(Host::Domain(d)) if d == "localhost" || d.ends_with(".localhost"))
        || matches!(u.host(), Some(Host::Ipv4(i)) if i.is_loopback()) || matches!(u.host(), Some(Host::Ipv6(i)) if i.is_loopback())
}
fn path_match(req: &str, p: &str) -> bool {
    req.starts_with(p) && (req.len() == p.len() || p.ends_with('/') || req.as_bytes()[p.len()] == b'/')
}

fn parse_file(text: &str) -> anyhow::Result<Vec<Cookie>> {
    let t = text.trim_start_matches('\u{feff}').trim();
    if t.starts_with(['[', '{']) {
        let mut v: serde_json::Value = serde_json::from_str(t)?;
        if v.is_object() { v = v["cookies"].take() }
        let list = v.as_array().ok_or_else(|| anyhow::anyhow!("no list of cookies in it"))?;
        return list.iter().enumerate().map(|(i, c)| {
            let s = |k: &str| c[k].as_str().map(str::to_string);
            let b = |k: &str, l: &str| c[k].as_bool().or(c[l].as_bool()).unwrap_or(false);
            let (Some(name), Some(value), Some(mut domain)) = (s("name"), s("value"), s("domain")) else { anyhow::bail!("cookie {} needs name, value and domain", i + 1) };
            if c["hostOnly"] == false && !domain.starts_with('.') { domain.insert(0, '.') }
            let same_site = s("same_site").or(s("sameSite")).and_then(|x| match x.to_ascii_lowercase().as_str() { "strict" => Some("Strict".into()), "lax" => Some("Lax".into()), "none" | "no_restriction" => Some("None".into()), _ => None });
            Ok(Cookie { name, value, domain, path: s("path").unwrap_or_else(|| "/".into()), expires: c["expires"].as_f64().or(c["expirationDate"].as_f64()), http_only: b("http_only", "httpOnly"), secure: b("secure", "secure"), same_site })
        }).collect();
    }
    let mut out = vec![];
    for (i, l) in t.lines().enumerate() {
        let (http_only, l) = match l.strip_prefix("#HttpOnly_") { Some(r) => (true, r), None => (false, l) };
        if l.starts_with('#') || l.trim().is_empty() { continue }
        let f: Vec<&str> = l.trim_end_matches('\r').split('\t').collect();
        anyhow::ensure!(f.len() >= 6, "line {} is not a Netscape cookie line (7 fields split by tabs)", i + 1);
        let host = f[0].trim_start_matches('.');
        let expires: f64 = f[4].trim().parse().map_err(|_| anyhow::anyhow!("line {}: bad expiry time", i + 1))?;
        out.push(Cookie { name: f[5].into(), value: f.get(6).copied().unwrap_or("").into(), domain: if f[1].eq_ignore_ascii_case("TRUE") { format!(".{host}") } else { host.into() },
            path: f[2].into(), expires: (expires > 0.0).then_some(expires), http_only, secure: f[3].eq_ignore_ascii_case("TRUE"), same_site: None });
    }
    Ok(out)
}

impl CookieJar {
    pub fn new() -> Self { Self::default() }
    pub fn is_empty(&self) -> bool { self.len.load(Relaxed) == 0 }

    /// `Cookie:` header value for this URL ("" when none match).
    pub fn cookies_for(&self, url: &Url, include_http_only: bool) -> String { self.header_for(url, include_http_only, SiteContext::SameSite) }

    pub fn header_for(&self, url: &Url, include_http_only: bool, site: SiteContext) -> String {
        if self.is_empty() { return String::new() }
        let Some(host) = url.host_str() else { return String::new() };
        let (secure, path, now) = (trustworthy(url), url.path(), date::now());
        let map = self.map.read().unwrap();
        let mut hits: Vec<&Stored> = vec![];
        let is_ip = !matches!(url.host(), Some(Host::Domain(_)));
        let mut d = host;
        loop {
            if let Some(v) = map.get(d) {
                hits.extend(v.iter().filter(|s| {
                    let c = &s.c;
                    (d.len() == host.len() || c.domain.starts_with('.')) && (include_http_only || !c.http_only) && (secure || !c.secure)
                        && c.expires.is_none_or(|e| e > now) && path_match(path, &c.path)
                        && match site {
                            SiteContext::SameSite => true,
                            SiteContext::CrossSiteNavigation => !c.same_site.as_deref().is_some_and(|x| x.eq_ignore_ascii_case("strict")),
                            SiteContext::CrossSite => c.same_site.as_deref().is_some_and(|x| x.eq_ignore_ascii_case("none")),
                        }
                }));
            }
            if is_ip { break }
            match d.split_once('.') { Some((_, r)) => d = r, None => break }
        }
        hits.sort_by(|a, b| b.c.path.len().cmp(&a.c.path.len()).then(a.seq.cmp(&b.seq)));
        let mut out = String::new();
        for s in hits {
            if !out.is_empty() { out.push_str("; ") }
            if !s.c.name.is_empty() { out.push_str(&s.c.name); out.push('=') }
            out.push_str(&s.c.value);
        }
        out
    }

    /// Store one `Set-Cookie` header value.
    pub fn set_from_header(&self, url: &Url, header: &str) { self.set_header(url, header, true) }
    /// Same, for a response to a request in context `site`: cookies that would not be sent there are not stored either.
    pub fn set_from_response(&self, url: &Url, header: &str, site: SiteContext) {
        let none = || header.split(';').skip(1).any(|p| p.split_once('=').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("samesite") && v.trim().eq_ignore_ascii_case("none")));
        if site != SiteContext::CrossSite || none() { self.set_from_header(url, header) }
    }
    /// Same for `document.cookie = ..`: HttpOnly cookies can neither be made nor replaced.
    pub fn set_from_script(&self, url: &Url, header: &str) { self.set_header(url, header, false) }

    fn set_header(&self, url: &Url, header: &str, http: bool) {
        if header.len() > 8192 { return }
        let Some(host) = url.host_str() else { return };
        let mut parts = header.split(';');
        let nv = parts.next().unwrap_or("");
        let (name, value) = nv.split_once('=').unwrap_or(("", nv));
        // blanks and tabs around them are taken off, one inside is a fault, as in Chrome
        let blank = [' ', '\t']; let (name, value) = (name.trim_matches(blank), value.trim_matches(blank));
        if (name.is_empty() && value.is_empty()) || name.len() + value.len() > 4096 || name.bytes().chain(value.bytes()).any(control) { return }
        let mut c = Cookie { name: name.into(), value: value.into(), domain: host.into(), ..Default::default() };
        let (mut max_age, mut partitioned) = (None, false);
        for p in parts {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let v = v.trim();
            match k.trim().to_ascii_lowercase().as_str() {
                "expires" => c.expires = date::parse(v).or(c.expires),
                "max-age" => if let Ok(n) = v.parse::<f64>() { max_age = Some(n) },
                "domain" => {
                    let d = v.trim_start_matches('.').to_ascii_lowercase();
                    if d.is_empty() { continue }
                    if d == host { if !is_public_suffix(&d) && matches!(url.host(), Some(Host::Domain(_))) { c.domain = format!(".{d}") } continue }
                    let covers = host.strip_suffix(d.as_str()).is_some_and(|r| r.ends_with('.')) && matches!(url.host(), Some(Host::Domain(_)));
                    if !covers || is_public_suffix(&d) { return }
                    c.domain = format!(".{d}");
                }
                "path" => c.path = if v.starts_with('/') { v.into() } else { String::new() },
                "secure" => c.secure = true,
                "httponly" => c.http_only = true,
                "partitioned" => partitioned = true,
                "samesite" => c.same_site = match v.to_ascii_lowercase().as_str() { "strict" => Some("Strict".into()), "lax" => Some("Lax".into()), "none" => Some("None".into()), _ => None },
                _ => {}
            }
        }
        if let Some(n) = max_age { c.expires = Some(if n <= 0.0 { 0.0 } else { date::now() + n }) }
        if c.path.is_empty() {
            let p = url.path();
            c.path = match p.rfind('/') { Some(i) if i > 0 => p[..i].into(), _ => "/".into() };
        }
        let lower = c.name.to_ascii_lowercase();
        if c.secure && !trustworthy(url) || (c.http_only && !http) { return }
        if lower.starts_with("__secure-") && !c.secure { return }
        if lower.starts_with("__host-") && (!c.secure || c.path != "/" || c.domain.starts_with('.')) { return }
        if (partitioned || c.same_site.as_deref() == Some("None")) && !c.secure { return }
        self.store(c, http);
    }

    fn store(&self, c: Cookie, http: bool) {
        let expired = c.expires.is_some_and(|e| e <= date::now());
        let key = c.domain.trim_start_matches('.').to_ascii_lowercase();
        let mut map = self.map.write().unwrap();
        let v = map.entry(key).or_default();
        let old = v.iter().position(|s| s.c.name == c.name && s.c.path == c.path && s.c.domain == c.domain);
        match old {
            Some(i) if !http && v[i].c.http_only => return,
            Some(i) if expired => { v.remove(i); self.len.fetch_sub(1, Relaxed); }
            Some(i) => v[i].c = c,
            None if expired => {}
            None => {
                if v.len() >= MAX_PER_DOMAIN { v.remove(0); self.len.fetch_sub(1, Relaxed); }
                v.push(Stored { c, seq: self.seq.fetch_add(1, Relaxed) });
                self.len.fetch_add(1, Relaxed);
            }
        }
    }

    pub fn all(&self) -> Vec<Cookie> {
        let now = date::now();
        let map = self.map.read().unwrap();
        let mut v: Vec<_> = map.values().flatten().filter(|s| s.c.expires.is_none_or(|e| e > now)).map(|s| (s.seq, s.c.clone())).collect();
        v.sort_by_key(|x| x.0);
        v.into_iter().map(|x| x.1).collect()
    }
    /// A cookie that no request could carry is refused.
    pub fn set(&self, mut c: Cookie) -> anyhow::Result<()> {
        if let Some(what) = c.fault() { anyhow::bail!("the cookie {:?} cannot be set: {what}", c.name) }
        if c.path.is_empty() { c.path = "/".into() }
        c.domain.make_ascii_lowercase();
        if c.expires.is_some_and(|e| e < 0.0) { c.expires = None } // -1 = session cookie in CDP
        self.store(c, true); Ok(())
    }
    pub fn delete(&self, name: &str, domain: Option<&str>, path: Option<&str>) {
        let domain = domain.map(|d| d.trim_start_matches('.').to_ascii_lowercase());
        let mut n = 0;
        let mut map = self.map.write().unwrap();
        for (k, v) in map.iter_mut() {
            if domain.as_ref().is_some_and(|d| d != k) { continue }
            let before = v.len();
            v.retain(|s| !(s.c.name == name && path.is_none_or(|p| p == s.c.path)));
            n += before - v.len();
        }
        self.len.fetch_sub(n, Relaxed);
    }
    pub fn clear(&self) {
        let mut map = self.map.write().unwrap();
        map.clear();
        self.len.store(0, Relaxed);
    }
    /// Add the cookies of a file: JSON (an array, or an object with a "cookies" array) or Netscape format. A missing file is not an error.
    /// Gives what was in the file, for `save`.
    pub fn load(&self, path: &Path) -> anyhow::Result<Vec<Cookie>> {
        let l = read_file(path)?.unwrap_or_default();
        for c in l.clone() {
            // The rest of the file is still good, and it may be our own from an older version.
            if let Err(e) = self.set(c) { eprintln!("rlight: cookie file {}: {e}; it is left out", path.display()) }
        }
        Ok(l)
    }
    /// Write the cookies that changed since `last`, what this program read or wrote before. Another program may have
    /// written to the file since then: what it changed stays.
    pub fn save(&self, path: &Path, last: &mut Vec<Cookie>) -> anyhow::Result<()> {
        let mine = self.all();
        locked(path, || {
            let there = read_file(path)?;
            if there.is_some() && same(&mine, last) { return Ok(()) }
            Ok(write_private(path, &serde_json::to_vec_pretty(&merge(there.unwrap_or_default(), &mine, last))?)?)
        })?;
        *last = mine; Ok(())
    }
}
fn read_file(path: &Path) -> anyhow::Result<Option<Vec<Cookie>>> {
    let text = match std::fs::read(path) { Ok(t) => t, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None), Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())) };
    parse_file(&String::from_utf8_lossy(&text)).map(Some).map_err(|e| anyhow::anyhow!("cookie file {}: {e}", path.display()))
}
type Key<'a> = (&'a str, &'a str, &'a str);
fn key(c: &Cookie) -> Key<'_> { (&c.domain, &c.path, &c.name) }
/// The time is written as text, so its last digits can differ.
fn equal(a: &Cookie, b: &Cookie) -> bool {
    a.value == b.value && a.http_only == b.http_only && a.secure == b.secure && a.same_site == b.same_site
        && match (a.expires, b.expires) { (Some(x), Some(y)) => (x - y).abs() < 1.0, (None, None) => true, _ => false }
}
fn same(a: &[Cookie], b: &[Cookie]) -> bool { a.len() == b.len() && { let m: FxHashMap<_, _> = b.iter().map(|c| (key(c), c)).collect(); a.iter().all(|c| m.get(&key(c)).is_some_and(|o| equal(c, o))) } }
/// `there` with the changes from `last` to `mine`.
fn merge(there: Vec<Cookie>, mine: &[Cookie], last: &[Cookie]) -> Vec<Cookie> {
    let now = date::now();
    let new: FxHashMap<_, _> = mine.iter().map(|c| (key(c), c)).collect(); let old: FxHashMap<_, _> = last.iter().map(|c| (key(c), c)).collect();
    let changed = |c: &Cookie| !old.get(&key(c)).is_some_and(|o| equal(c, o));
    // Deleted here means: gone although its time was not over. When the other program set it anew, it stays.
    let deleted = |c: &Cookie| !new.contains_key(&key(c)) && old.get(&key(c)).is_some_and(|o| equal(c, o) && o.expires.is_none_or(|e| e < 0.0 || e > now));
    let mut out: Vec<Cookie> = there.into_iter().filter(|c| !deleted(c) && !new.get(&key(c)).is_some_and(|c| changed(c))).collect();
    out.extend(mine.iter().filter(|c| changed(c)).cloned()); out
}
/// One program at a time reads and writes the files in the folder of `path`.
pub fn locked<T>(path: &Path, f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // The folder itself is locked, so no other file is needed. Where that is not possible, the files are written without it.
    let d = std::fs::File::open(dir).ok(); let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while let Some(Err(std::fs::TryLockError::WouldBlock)) = d.as_ref().map(|d| d.try_lock()) {
        anyhow::ensure!(std::time::Instant::now() < end, "another program holds a lock on {}", dir.display());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    f() // closing the folder gives the lock back
}
/// Replace a file in one step with one that only its owner can read.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let r = o.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, data)).and_then(|_| std::fs::rename(&tmp, path));
    if r.is_err() { let _ = std::fs::remove_file(&tmp); }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(name: &str, value: &str) -> Cookie { Cookie { name: name.into(), value: value.into(), domain: "a.test".into(), path: "/".into(), ..Default::default() } }
    fn list(v: Vec<Cookie>) -> String { let mut l: Vec<_> = v.iter().map(|c| format!("{}={}", c.name, c.value)).collect(); l.sort(); l.join(" ") }
    #[test]
    fn two_programs_keep_what_the_other_changed() {
        let last = [c("old", "1"), c("gone", "1"), c("both", "1")];
        assert_eq!(list(merge(vec![c("old", "1"), c("gone", "1"), c("both", "2"), c("theirs", "1")], &[c("old", "2"), c("both", "1"), c("mine", "1")], &last)), "both=2 mine=1 old=2 theirs=1");
        // The other program signed in again after this one deleted or lost the cookie.
        assert_eq!(list(merge(vec![c("gone", "2")], &[], &last)), "gone=2");
        let over = Cookie { expires: Some(1.0), ..c("login", "1") };
        assert_eq!(list(merge(vec![Cookie { expires: Some(1.5), ..over.clone() }], &[], &[over])), "login=1");
    }
}
