//! Cross-origin rules for requests made by page scripts (Fetch standard, "CORS protocol").
use crate::{NetClient, NetError, Request, Response, ResourceKind};
use reqwest::Method;
use std::{sync::Mutex, time::{Duration, Instant}};
use rustc_hash::FxHashMap;
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorsMode { Cors, NoCors, SameOrigin }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Credentials { Include, SameOrigin, Omit }
/// Set for requests made by scripts. `unsafe_headers` = lower-case names of the script's own headers that need a preflight.
#[derive(Clone, Debug)]
pub struct Cors { pub mode: CorsMode, pub credentials: Credentials, pub unsafe_headers: Vec<String> }

struct Allowed { until: Instant, methods: Vec<String>, headers: Vec<String> }
#[derive(Default)]
pub(crate) struct Preflights(Mutex<FxHashMap<String, Allowed>>);

fn list(r: &Response, name: &str) -> Vec<String> {
    r.headers.iter().filter(|h| h.0 == name).flat_map(|h| h.1.split(',')).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}
fn no(s: impl Into<String>) -> NetError { NetError::Cors(s.into()) }

/// Names of the headers that are not on the safe list, sorted.
pub fn unsafe_headers(h: &[(String, String)]) -> Vec<String> {
    let mut v: Vec<String> = h.iter().filter(|(k, v)| !safe(&k.to_ascii_lowercase(), v)).map(|h| h.0.to_ascii_lowercase()).collect();
    v.sort(); v.dedup(); v
}
fn safe(k: &str, v: &str) -> bool {
    let bad = |b: u8| (b < 32 && b != 9) || matches!(b, b'"' | b'(' | b')' | b':' | b'<' | b'>' | b'?' | b'@' | b'[' | b'\\' | b']' | b'{' | b'}' | 127);
    v.len() <= 128 && match k {
        "accept" => !v.bytes().any(bad),
        "accept-language" | "content-language" => v.bytes().all(|b| b.is_ascii_alphanumeric() || b" *,-.;=".contains(&b)),
        "content-type" => !v.bytes().any(bad) && matches!(v.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(), "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"),
        "range" => v.strip_prefix("bytes=").and_then(|r| r.split_once('-')).is_some_and(|(a, b)| !a.is_empty() && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())),
        // Set by the browser, or by us on behalf of the browser.
        "origin" | "referer" | "user-agent" => true,
        _ => false,
    }
}
/// May a page of `origin` read this response?
pub(crate) fn readable(r: &Response, origin: &str, credentials: bool) -> Result<(), NetError> {
    let v: Vec<&str> = r.headers.iter().filter(|h| h.0 == "access-control-allow-origin").map(|h| h.1.trim()).collect();
    match v[..] {
        [] => return Err(no(format!("{} has no Access-Control-Allow-Origin header", r.url))),
        ["*"] if !credentials => return Ok(()),
        ["*"] => return Err(no("Access-Control-Allow-Origin must not be * for a request with credentials")),
        [o] if o == origin => {}
        _ => return Err(no(format!("Access-Control-Allow-Origin of {} does not match the origin {origin}", r.url))),
    }
    if credentials && !r.headers.iter().any(|h| h.0 == "access-control-allow-credentials" && h.1.trim() == "true") { return Err(no("Access-Control-Allow-Credentials must be true for a request with credentials")) }
    Ok(())
}
/// Response headers a script of another origin may see.
pub fn exposed<'a>(headers: &'a [(String, String)], credentials: bool) -> impl Iterator<Item = &'a (String, String)> {
    let l: Vec<String> = headers.iter().filter(|h| h.0.eq_ignore_ascii_case("access-control-expose-headers")).flat_map(|h| h.1.split(',')).map(|s| s.trim().to_ascii_lowercase()).collect();
    let all = !credentials && l.iter().any(|s| s == "*");
    headers.iter().filter(move |h| { let k = h.0.to_ascii_lowercase(); all || matches!(k.as_str(), "cache-control" | "content-language" | "content-length" | "content-type" | "expires" | "last-modified" | "pragma") || l.contains(&k) })
}

impl NetClient {
    pub(crate) async fn preflight(&self, req: &Request, c: &Cors, clients: &crate::Clients, agent: &crate::AgentHeaders, url: &Url, method: &Method, origin: &str) -> Result<(), NetError> {
        let simple = matches!(*method, Method::GET | Method::HEAD | Method::POST);
        if simple && c.unsafe_headers.is_empty() { return Ok(()) }
        let credentials = c.credentials == Credentials::Include;
        let key = format!("{origin} {credentials} {url}");
        let passes = |a: &Allowed| {
            let star = |l: &[String]| !credentials && l.iter().any(|x| x == "*");
            if !simple && !star(&a.methods) && !a.methods.iter().any(|m| m == method.as_str()) { return Err(no(format!("the preflight answer does not allow the method {method}"))) }
            for h in &c.unsafe_headers { if !(a.headers.iter().any(|x| x.eq_ignore_ascii_case(h)) || (star(&a.headers) && h != "authorization")) { return Err(no(format!("the preflight answer does not allow the header {h}"))) } }
            Ok(())
        };
        if self.preflights.0.lock().unwrap().get(&key).is_some_and(|a| a.until > Instant::now() && passes(a).is_ok()) { return Ok(()) }
        let mut p = Request::get(url.clone());
        p.kind = ResourceKind::Fetch; p.overrides = req.overrides.clone(); p.page_url = req.page_url.clone(); p.opaque = req.opaque; p.referrer = req.referrer.clone();
        let mut h = reqwest::header::HeaderMap::new();
        let value = |s: &str| reqwest::header::HeaderValue::from_str(s).map_err(|_| no("bad header value"));
        h.insert("access-control-request-method", value(method.as_str())?);
        if !c.unsafe_headers.is_empty() { h.insert("access-control-request-headers", value(&c.unsafe_headers.join(","))?); }
        h.insert("origin", value(origin)?);
        let r = self.hop(&p, clients, agent, url, &Method::OPTIONS, &h, None, false).await?;
        readable(&r, origin, credentials)?;
        if !(200..300).contains(&r.status) { return Err(no(format!("the preflight answer has status {}", r.status))) }
        let age = r.header("access-control-max-age").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(5).min(7200);
        let a = Allowed { until: Instant::now() + Duration::from_secs(age), methods: list(&r, "access-control-allow-methods"), headers: list(&r, "access-control-allow-headers") };
        passes(&a)?;
        let mut m = self.preflights.0.lock().unwrap();
        if m.len() > 2000 { m.clear() }
        m.insert(key, a);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn which_headers_need_a_preflight() {
        let h = |v: &[(&str, &str)]| unsafe_headers(&v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>());
        assert!(h(&[("Accept", "a/b"), ("content-type", "text/plain;charset=UTF-8"), ("range", "bytes=0-9")]).is_empty());
        assert_eq!(h(&[("X-B", "1"), ("Content-Type", "application/json"), ("authorization", "x")]), ["authorization", "content-type", "x-b"]);
    }
    #[test]
    fn visible_headers() {
        let h: Vec<(String, String)> = [("content-type", "a"), ("x-a", "1"), ("x-b", "2"), ("access-control-expose-headers", "X-A")].map(|(a, b)| (a.into(), b.into())).into();
        assert_eq!(exposed(&h, false).map(|h| h.0.as_str()).collect::<Vec<_>>(), ["content-type", "x-a"]);
    }
}
