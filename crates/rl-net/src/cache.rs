//! Shared in-memory HTTP cache with request coalescing.
use crate::date;
use bytes::Bytes;
use reqwest::header::HeaderMap;
use rustc_hash::FxHashMap;
use std::{collections::VecDeque, path::PathBuf, sync::{Arc, Mutex}};
use tokio::sync::watch;

pub struct Entry {
    pub status: u16, pub status_text: String, pub headers: Vec<(String, String)>, pub body: Bytes,
    pub expires: f64, pub meta: Meta, seq: u64,
}
/// Decided from the response headers, before the body arrives.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Meta { ttl: f64, age: f64, vary: Vec<(String, String)>, partition: u64, pub etag: Option<String>, pub last_modified: Option<String> }
impl Entry { pub fn fresh(&self) -> bool { self.expires > date::now() } }

type Key = (u64, String);
#[derive(Default)]
struct Store { map: FxHashMap<Key, Arc<Entry>>, order: VecDeque<(Key, u64)>, bytes: usize, seq: u64 }
pub struct Cache { store: Mutex<Store>, flights: Mutex<FxHashMap<Key, watch::Receiver<()>>>, cap: usize, disk: Option<Disk> }

/// Shared entries (never those tied to one cookie jar) as files: one line of JSON, then the body. At most `max` files (0 = no limit), oldest first out.
struct Disk { dir: PathBuf, max: usize, files: Mutex<VecDeque<String>> }
#[derive(serde::Serialize, serde::Deserialize)]
struct Head { url: String, status: u16, status_text: String, headers: Vec<(String, String)>, expires: f64, meta: Meta }
impl Disk {
    fn open(dir: PathBuf, max: usize) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).map_err(|e| anyhow::anyhow!("cache directory {}: {e}", dir.display()))?;
        let mut l: Vec<_> = std::fs::read_dir(&dir)?.flatten().filter_map(|f| { let n = f.file_name().into_string().ok()?; (n.len() == 64).then(|| Some((f.metadata().ok()?.modified().ok()?, n)))? }).collect();
        l.sort();
        let d = Self { dir, max, files: Mutex::new(l.into_iter().map(|x| x.1).collect()) };
        d.trim(&mut d.files.lock().unwrap());
        Ok(d)
    }
    fn trim(&self, f: &mut VecDeque<String>) {
        while self.max > 0 && f.len() > self.max { if let Some(x) = f.pop_front() { let _ = std::fs::remove_file(self.dir.join(x)); } }
    }
    fn name(url: &str) -> String { use sha2::Digest; sha2::Sha256::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect() }
    fn read(&self, url: &str) -> Option<(Head, Bytes)> {
        let b = Bytes::from(std::fs::read(self.dir.join(Self::name(url))).ok()?);
        let n = b.iter().position(|c| *c == b'\n')?;
        let h: Head = serde_json::from_slice(&b[..n]).ok()?;
        (h.url == url).then(|| (h, b.slice(n + 1..)))
    }
    /// A failed write only costs a later download.
    fn write(&self, url: &str, e: &Entry) {
        let h = Head { url: url.into(), status: e.status, status_text: e.status_text.clone(), headers: e.headers.clone(), expires: e.expires, meta: e.meta.clone() };
        let Ok(mut v) = serde_json::to_vec(&h) else { return };
        v.push(b'\n');
        v.extend_from_slice(&e.body);
        let name = Self::name(url);
        let tmp = self.dir.join(format!("{name}.{}.{}", std::process::id(), e.seq));
        if std::fs::write(&tmp, v).is_err() || std::fs::rename(&tmp, self.dir.join(&name)).is_err() { let _ = std::fs::remove_file(&tmp); return }
        let mut f = self.files.lock().unwrap();
        f.retain(|x| *x != name);
        f.push_back(name);
        self.trim(&mut f);
    }
}

pub enum Flight { Lead(FlightGuard), Wait(watch::Receiver<()>) }
pub struct FlightGuard { cache: Arc<Cache>, key: Key, _tx: watch::Sender<()> }
impl Drop for FlightGuard {
    fn drop(&mut self) { self.cache.flights.lock().unwrap().remove(&self.key); }
}

pub fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> { h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()) }
fn sent(h: &HeaderMap, name: &str) -> String {
    h.get_all(name).iter().map(|v| String::from_utf8_lossy(v.as_bytes())).collect::<Vec<_>>().join(",")
}
fn directive<'a>(cc: &'a str, name: &str) -> Option<&'a str> {
    cc.split(',').find_map(|d| { let (k, v) = d.split_once('=').unwrap_or((d, "")); k.trim().eq_ignore_ascii_case(name).then(|| v.trim().trim_matches('"')) })
}
fn cost(k: &Key, e: &Entry) -> usize { e.body.len() + k.1.len() + 512 + e.headers.iter().map(|(a, b)| a.len() + b.len() + 48).sum::<usize>() }

/// `None` when the response must not be stored. `jar` = cache partition of the cookie jar in use (0 = none).
pub fn storable(status: u16, headers: &[(String, String)], req: &HeaderMap, jar: u64, subresource: bool) -> Option<Meta> {
    if !matches!(status, 200 | 203 | 404 | 410) { return None }
    let cc = headers.iter().filter(|(k, _)| k == "cache-control").map(|(_, v)| v.as_str()).collect::<Vec<_>>().join(",");
    if directive(&cc, "no-store").is_some() { return None }
    let etag = header(headers, "etag").map(str::to_string);
    let last_modified = header(headers, "last-modified").map(str::to_string);
    let now = date::now();
    let served = header(headers, "date").and_then(date::parse).unwrap_or(now);
    let ttl = if directive(&cc, "no-cache").is_some() || header(headers, "pragma").is_some_and(|p| cc.is_empty() && p.contains("no-cache")) { 0.0 }
        else if let Some(n) = directive(&cc, "max-age").and_then(|v| v.parse::<f64>().ok()) { n }
        else if let Some(e) = header(headers, "expires") { date::parse(e).map_or(0.0, |e| e - served) }
        else if let (true, 200, Some(lm)) = (subresource, status, last_modified.as_deref().and_then(date::parse)) { ((served - lm) / 10.0).clamp(0.0, 86400.0) }
        else { 0.0 };
    if ttl <= 0.0 && ((etag.is_none() && last_modified.is_none()) || status != 200) { return None }
    let mut vary = vec![];
    for v in headers.iter().filter(|(k, _)| k == "vary").flat_map(|(_, v)| v.split(',')) {
        let v = v.trim().to_ascii_lowercase();
        if v == "*" { return None }
        if !v.is_empty() && v != "accept-encoding" { let s = sent(req, &v); vary.push((v, s)) }
    }
    let personal = directive(&cc, "private").is_some() || header(headers, "set-cookie").is_some()
        || (req.contains_key("cookie") && directive(&cc, "public").is_none() && directive(&cc, "immutable").is_none());
    if personal && jar == 0 { return None }
    let age = header(headers, "age").and_then(|a| a.trim().parse().ok()).unwrap_or(0.0);
    Some(Meta { ttl, age, vary, partition: if personal { jar } else { 0 }, etag, last_modified })
}

impl Cache {
    #[cfg(test)]
    pub fn new(cap: usize) -> Arc<Self> { Self::with_dir(cap, None, 0).unwrap() }
    pub fn with_dir(cap: usize, dir: Option<PathBuf>, entries: usize) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self { store: Default::default(), flights: Default::default(), cap, disk: dir.map(|d| Disk::open(d, entries)).transpose()? }))
    }
    pub fn enabled(&self) -> bool { self.cap > 0 }
    pub fn max_entry(&self) -> usize { self.cap / 8 }

    pub fn get(&self, url: &str, jar: u64, req: &HeaderMap) -> Option<Arc<Entry>> {
        let mut s = self.store.lock().unwrap();
        if let Some(d) = self.disk.as_ref().filter(|_| !s.map.contains_key(&(0, url.to_string()))) {
            drop(s);
            if let Some((h, body)) = d.read(url) { self.insert(url, Entry { status: h.status, status_text: h.status_text, headers: h.headers, body, expires: h.expires, meta: h.meta, seq: 0 }); }
            s = self.store.lock().unwrap();
        }
        if s.map.is_empty() { return None }
        let mut key = (jar, url.to_string());
        let mut e = s.map.get(&key);
        if e.is_none() && jar != 0 { key.0 = 0; e = s.map.get(&key) }
        let e = e?.clone();
        drop(s);
        e.meta.vary.iter().all(|(k, v)| sent(req, k) == *v).then_some(e)
    }
    pub fn put(&self, url: &str, status: u16, status_text: String, headers: Vec<(String, String)>, body: Bytes, meta: Meta) -> Arc<Entry> {
        let e = self.insert(url, Entry { status, status_text, headers, body, expires: date::now() + meta.ttl - meta.age, meta, seq: 0 });
        if let (Some(d), 0) = (&self.disk, e.meta.partition) { d.write(url, &e) }
        e
    }
    fn insert(&self, url: &str, mut e: Entry) -> Arc<Entry> {
        let key = (e.meta.partition, url.to_string());
        let mut s = self.store.lock().unwrap();
        s.seq += 1;
        e.seq = s.seq;
        let e = Arc::new(e);
        let c = cost(&key, &e);
        if c > self.cap { return e }
        s.bytes += c;
        let seq = s.seq;
        s.order.push_back((key.clone(), seq));
        if let Some(old) = s.map.insert(key.clone(), e.clone()) { s.bytes -= cost(&key, &old) }
        while s.bytes > self.cap || s.order.len() > 2 * s.map.len() + 64 {
            let Some((k, seq)) = s.order.pop_front() else { break };
            if s.map.get(&k).is_some_and(|e| e.seq == seq) {
                if s.bytes > self.cap { let old = s.map.remove(&k).unwrap(); s.bytes -= cost(&k, &old) } else { s.order.push_back((k, seq)) }
            }
        }
        e
    }
    /// After a 304: same body, new headers and lifetime.
    pub fn refresh(&self, url: &str, old: &Entry, fresh: &[(String, String)], req: &HeaderMap, jar: u64, subresource: bool) -> Arc<Entry> {
        let mut headers = old.headers.clone();
        headers.retain(|(k, _)| !fresh.iter().any(|(f, _)| f == k && k != "content-type"));
        headers.extend(fresh.iter().filter(|(k, _)| !matches!(k.as_str(), "content-length" | "content-encoding" | "content-type" | "transfer-encoding" | "connection")).cloned());
        match storable(old.status, &headers, req, jar, subresource) {
            Some(m) => self.put(url, old.status, old.status_text.clone(), headers, old.body.clone(), m),
            None => Arc::new(Entry { status: old.status, status_text: old.status_text.clone(), headers, body: old.body.clone(), expires: 0.0, meta: old.meta.clone(), seq: 0 }),
        }
    }
    pub fn flight(self: &Arc<Self>, url: &str, jar: u64) -> Flight {
        let mut f = self.flights.lock().unwrap();
        let key = (jar, url.to_string());
        if let Some(rx) = f.get(&key) { return Flight::Wait(rx.clone()) }
        let (tx, rx) = watch::channel(());
        f.insert(key.clone(), rx);
        Flight::Lead(FlightGuard { cache: self.clone(), key, _tx: tx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn h(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }
    #[test]
    fn store_rules() {
        let mut req = HeaderMap::new();
        let s = |hd: &[(&str, &str)], r: &HeaderMap, jar| storable(200, &h(hd), r, jar, true);
        assert!(s(&[("cache-control", "max-age=60")], &req, 0).is_some_and(|m| m.partition == 0));
        assert!(s(&[("cache-control", "no-store, max-age=60")], &req, 0).is_none() && s(&[], &req, 0).is_none());
        assert!(s(&[("cache-control", "private, max-age=60")], &req, 0).is_none());
        assert!(s(&[("cache-control", "max-age=60"), ("vary", "*")], &req, 0).is_none());
        req.insert("cookie", "a=1".parse().unwrap());
        assert_eq!(s(&[("cache-control", "max-age=60")], &req, 7).unwrap().partition, 7);
        assert_eq!(s(&[("cache-control", "public, max-age=60")], &req, 7).unwrap().partition, 0);
    }
    #[test]
    fn folder_limit() {
        let dir = std::env::temp_dir().join(format!("rl-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hd = h(&[("cache-control", "max-age=60")]);
        let open = |max| Cache::with_dir(1 << 20, Some(dir.clone()), max).unwrap();
        let put = |c: &Cache, u: &str| { c.put(u, 200, "OK".into(), hd.clone(), Bytes::from_static(b"x"), storable(200, &hd, &HeaderMap::new(), 0, true).unwrap()); };
        let age = |u: &str, secs| std::fs::File::options().write(true).open(dir.join(Disk::name(u))).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs)).unwrap();
        let have = |l: [&str; 4]| l.map(|u| dir.join(Disk::name(u)).exists());
        let c = open(2);
        for u in ["a", "b", "a", "c"] { put(&c, u) } // storing "a" again makes "b" the oldest
        assert_eq!(have(["a", "b", "c", "d"]), [true, false, true, false]);
        // The next process goes on with the order of the file times, also when its limit is smaller.
        put(&open(0), "d");
        for (u, s) in [("c", 30), ("d", 20), ("a", 10)] { age(u, s) }
        drop(open(0));
        assert_eq!(have(["a", "b", "c", "d"]), [true, false, true, true]);
        let c = open(2);
        assert_eq!(have(["a", "b", "c", "d"]), [true, false, false, true]);
        put(&c, "b");
        assert_eq!(have(["a", "b", "c", "d"]), [true, true, false, false]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn get_vary_evict() {
        let c = Cache::new(4000);
        let mut req = HeaderMap::new();
        req.insert("origin", "https://a".parse().unwrap());
        let hd = h(&[("cache-control", "public, max-age=60"), ("vary", "Origin")]);
        let put = |u: &str| { let m = storable(200, &hd, &req, 0, true).unwrap(); c.put(u, 200, "OK".into(), hd.clone(), Bytes::from(vec![0; 1000]), m) };
        put("u1");
        assert!(c.get("u1", 3, &req).unwrap().fresh() && c.get("u1", 0, &HeaderMap::new()).is_none());
        put("u1"); put("u2"); put("u3");
        assert!(c.get("u1", 0, &req).is_none() && c.get("u3", 0, &req).is_some());
        assert!(c.store.lock().unwrap().bytes <= 4000);
        let Flight::Lead(g) = c.flight("x", 0) else { panic!() };
        assert!(matches!(c.flight("x", 0), Flight::Wait(_)));
        drop(g);
        assert!(matches!(c.flight("x", 0), Flight::Lead(_)));
    }
}
