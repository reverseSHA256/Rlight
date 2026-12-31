//! Content-Security-Policy: reading the policies of a document and asking them. What a frame does with the answers is in csp_frame.rs.
//! The rules are those of CSP level 3; where Chrome differs, Chrome wins.
use base64::Engine;
use sha2::Digest;
use url::Url;

/// What a policy is asked about. The name is the directive in the violation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use { ScriptElem, ScriptAttr, Eval, Wasm, StyleElem, Img, Media, Connect, Worker, Frame, Object, FormAction, BaseUri, FrameAncestors }
impl Use {
    pub fn name(self) -> &'static str { match self {
        Use::ScriptElem => "script-src-elem", Use::ScriptAttr => "script-src-attr", Use::Eval | Use::Wasm => "script-src", Use::StyleElem => "style-src-elem", Use::Img => "img-src", Use::Media => "media-src", Use::Connect => "connect-src",
        Use::Worker => "worker-src", Use::Frame => "frame-src", Use::Object => "object-src", Use::FormAction => "form-action", Use::BaseUri => "base-uri", Use::FrameAncestors => "frame-ancestors" } }
    /// The directives that can answer, the most exact first.
    fn chain(self) -> &'static [&'static str] { match self {
        Use::ScriptElem => &["script-src-elem", "script-src", "default-src"], Use::ScriptAttr => &["script-src-attr", "script-src", "default-src"], Use::Eval | Use::Wasm => &["script-src", "default-src"],
        Use::StyleElem => &["style-src-elem", "style-src", "default-src"], Use::Img => &["img-src", "default-src"], Use::Media => &["media-src", "default-src"], Use::Connect => &["connect-src", "default-src"],
        Use::Worker => &["worker-src", "child-src", "script-src", "default-src"], Use::Frame => &["frame-src", "child-src", "default-src"], Use::Object => &["object-src", "default-src"],
        Use::FormAction => &["form-action"], Use::BaseUri => &["base-uri"], Use::FrameAncestors => &["frame-ancestors"] } }
}
#[derive(Debug, PartialEq)]
enum Source { Any, Own, Scheme(String), Host { scheme: Option<String>, host: String, /** None = the usual one, Some(0) = any */ port: Option<u16>, path: String }, Nonce(String), Hash(u16, Vec<u8>), UnsafeInline, UnsafeEval, WasmEval, StrictDynamic, UnsafeHashes, Sample }
#[derive(Debug)]
struct Directive { name: String, /** as written */ text: String, sources: Vec<Source> }
#[derive(Debug)]
struct Policy { text: String, /** origin that 'self' means; None = opaque */ own: Option<Url>, report: bool, list: Vec<Directive> }
/// All policies of one document. They are asked one by one: each of them can forbid.
#[derive(Debug, Default)]
pub struct Csp(Vec<std::sync::Arc<Policy>>);
/// How a script or style came to be: its nonce, and whether the parser made it.
#[derive(Clone, Debug, Default)]
pub struct Trust { pub nonce: String, pub integrity: String, pub parser: bool }
/// A policy that says no.
#[derive(Clone, Debug)]
pub struct Hit { /** the directive that decided, as written, and its name */ pub text: String, pub name: String, pub policy: String, /** only to be told, not to be stopped */ pub report: bool, pub sample: bool, /** addresses that want a report */ pub to: Vec<String> }
/// Is something really forbidden, or is there only something to tell?
pub fn stops(l: &[Hit]) -> bool { l.iter().any(|h| !h.report) }

fn token(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) }
fn default_port(scheme: &str) -> Option<u16> { match scheme { "http" | "ws" => Some(80), "https" | "wss" => Some(443), _ => None } }
/// May an address of scheme `b` stand where the policy says `a`? The safe form of a scheme is always as good.
fn scheme_fits(a: &str, b: &str) -> bool { a == b || matches!((a, b), ("http", "https" | "ws" | "wss") | ("https", "wss") | ("ws", "wss" | "http" | "https") | ("wss", "https")) }
fn b64(s: &str) -> Option<Vec<u8>> { base64::engine::general_purpose::STANDARD_NO_PAD.decode(s.trim_end_matches('=').replace('-', "+").replace('_', "/")).ok() }
fn sha(bits: u16, t: &[u8]) -> Vec<u8> { match bits { 256 => sha2::Sha256::digest(t).to_vec(), 384 => sha2::Sha384::digest(t).to_vec(), _ => sha2::Sha512::digest(t).to_vec() } }
fn hash_source(s: &str) -> Option<(u16, Vec<u8>)> { let (k, v) = s.split_once('-')?; let bits = match &*k.to_ascii_lowercase() { "sha256" => 256, "sha384" => 384, "sha512" => 512, _ => return None }; Some((bits, b64(v)?)) }

/// One source expression. None for what browsers ignore.
fn source(s: &str) -> Option<Source> {
    if s == "*" { return Some(Source::Any) }
    if let Some(k) = s.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')) {
        if k.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("nonce-")) { return Some(Source::Nonce(k[6..].into())) }
        if let Some((n, h)) = hash_source(k) { return Some(Source::Hash(n, h)) }
        return Some(match &*k.to_ascii_lowercase() { "self" => Source::Own, "unsafe-inline" => Source::UnsafeInline, "unsafe-eval" => Source::UnsafeEval, "wasm-unsafe-eval" => Source::WasmEval, "strict-dynamic" => Source::StrictDynamic, "unsafe-hashes" => Source::UnsafeHashes, "report-sample" => Source::Sample, _ => return None });
    }
    let scheme_ok = |x: &str| x.starts_with(|c: char| c.is_ascii_alphabetic()) && x.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    if let Some(x) = s.strip_suffix(':').filter(|x| scheme_ok(x)) { return Some(Source::Scheme(x.to_ascii_lowercase())) }
    let (scheme, rest) = match s.split_once("://") { Some((x, r)) if scheme_ok(x) => (Some(x.to_ascii_lowercase()), r), Some(_) => return None, None => (None, s) };
    let (place, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i)); let path = path.split(['?', '#']).next().unwrap_or("");
    let (host, port) = match place.rsplit_once(':') { Some((h, "*")) => (h, Some(0)), Some((h, p)) => (h, Some(p.parse().ok()?)), None => (place, None) };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.*[]:".contains(&b)) || host.trim_start_matches("*.").contains('*') && host != "*" { return None }
    Some(Source::Host { scheme, host: host.to_ascii_lowercase(), port, path: String::from_utf8_lossy(&crate::page::pct(path)).into_owned() })
}
impl Source {
    fn fits(&self, u: &Url, own: Option<&Url>, redirected: bool) -> bool {
        let port = |u: &Url| u.port_or_known_default().or(default_port(u.scheme()));
        match self {
            Source::Any => matches!(u.scheme(), "http" | "https" | "ws" | "wss" | "ftp") || own.is_some_and(|o| o.scheme() == u.scheme()),
            Source::Scheme(s) => scheme_fits(s, u.scheme()),
            Source::Own => own.is_some_and(|o| o.host_str().is_some() && o.host_str() == u.host_str() && scheme_fits(o.scheme(), u.scheme()) && (port(o) == port(u) || port(o) == default_port(o.scheme()) && port(u) == default_port(u.scheme()))),
            Source::Host { scheme, host, port: p, path } => {
                match scheme.as_deref().or(own.map(|o| o.scheme())) { Some(s) if !scheme_fits(s, u.scheme()) => return false, None if !matches!(u.scheme(), "http" | "https" | "ws" | "wss") => return false, _ => {} }
                let Some(h) = u.host_str() else { return false };
                if host != "*" && match host.strip_prefix('*') { Some(end) => !(h.len() > end.len() && h.ends_with(end)), None => h != host } { return false }
                match p { Some(0) => {} Some(p) => if port(u) != Some(*p) && !(*p == 80 && port(u) == Some(443)) { return false }, None => if port(u) != default_port(u.scheme()) { return false } }
                if path.is_empty() || path == "/" || redirected { return true }
                let have = String::from_utf8_lossy(&crate::page::pct(u.path())).into_owned(); if path.ends_with('/') { have.starts_with(path.as_str()) } else { have == *path }
            }
            _ => false,
        }
    }
}
impl Policy {
    fn parse(text: &str, own: Option<Url>, report: bool, meta: bool) -> Option<Policy> {
        let mut list: Vec<Directive> = vec![];
        for d in text.split(';').filter(|d| d.is_ascii()) {
            let mut w = d.split_ascii_whitespace(); let Some(n) = w.next().filter(|n| token(n)) else { continue }; let name = n.to_ascii_lowercase();
            // the first of a name counts; in a meta element these three mean nothing
            if list.iter().any(|x| x.name == name) || meta && matches!(&*name, "report-uri" | "frame-ancestors" | "sandbox") { continue }
            let sources = if name == "report-uri" { vec![] } else { w.filter_map(source).collect() }; list.push(Directive { name, text: d.split_ascii_whitespace().collect::<Vec<_>>().join(" "), sources });
        }
        (!list.is_empty()).then(|| Policy { text: text.trim().into(), own, report, list })
    }
    fn decides(&self, u: Use) -> Option<&Directive> { u.chain().iter().find_map(|n| self.list.iter().find(|d| d.name == *n)) }
    fn hit(&self, d: &Directive) -> Hit { Hit { text: d.text.clone(), name: d.name.clone(), policy: self.text.clone(), report: self.report, sample: d.sources.contains(&Source::Sample), to: self.reports() } }
    /// `report-to` names endpoints of the Reporting API, which is not supported; `report-uri` does not count next to it, as in Chrome.
    fn reports(&self) -> Vec<String> { if self.list.iter().any(|d| d.name == "report-to") { return vec![] } self.list.iter().find(|d| d.name == "report-uri").map_or(vec![], |d| d.text.split(' ').skip(1).map(String::from).collect()) }
}
impl Directive {
    fn has(&self, s: &Source) -> bool { self.sources.contains(s) }
    fn nonce(&self, n: &str) -> bool { !n.is_empty() && self.sources.iter().any(|s| matches!(s, Source::Nonce(x) if x == n)) }
    fn hashed(&self, t: &[u8]) -> bool { self.sources.iter().any(|s| matches!(s, Source::Hash(n, h) if sha(*n, t) == *h)) }
    fn url(&self, u: Use, url: &Url, own: Option<&Url>, t: &Trust, redirected: bool) -> bool {
        if matches!(u, Use::ScriptElem | Use::StyleElem) && self.nonce(&t.nonce) { return true }
        if u == Use::ScriptElem { let mut l = t.integrity.split_ascii_whitespace().filter_map(|i| hash_source(i.split('?').next()?)).peekable(); if l.peek().is_some() && l.all(|(n, h)| self.has(&Source::Hash(n, h))) { return true } }
        if (u == Use::ScriptElem || u == Use::Worker && self.name != "worker-src" && self.name != "child-src") && self.has(&Source::StrictDynamic) { return !t.parser }
        self.sources.iter().any(|s| s.fits(url, own, redirected))
    }
    fn inline(&self, u: Use, text: &str, t: &Trust, jump: bool) -> bool {
        let script = u != Use::StyleElem; let strict = script && self.has(&Source::StrictDynamic);
        if self.has(&Source::UnsafeInline) && !strict && !self.sources.iter().any(|s| matches!(s, Source::Nonce(_) | Source::Hash(..))) { return true }
        let element = matches!(u, Use::ScriptElem | Use::StyleElem) && !jump;
        element && (self.nonce(&t.nonce) || strict && !t.parser) || (element || self.has(&Source::UnsafeHashes)) && self.hashed(text.as_bytes())
    }
}
impl Csp {
    /// The policies in the headers of an answer from `url`. None when there are none, so that nothing has to be asked later.
    pub fn from_headers(h: &[(String, String)], url: &Url) -> Option<Csp> {
        let own = url.has_host().then(|| url.clone()); let mut l = vec![];
        for (k, v) in h {
            let report = if k.eq_ignore_ascii_case("content-security-policy") { false } else if k.eq_ignore_ascii_case("content-security-policy-report-only") { true } else { continue };
            l.extend(v.split(',').filter_map(|t| Policy::parse(t, own.clone(), report, false)).map(std::sync::Arc::new));
        }
        (!l.is_empty()).then_some(Csp(l))
    }
    /// These policies and that of a meta element.
    pub fn with_meta(old: Option<&Csp>, text: &str, url: &Url) -> Option<Csp> {
        let mut l = old.map(|o| o.0.clone()).unwrap_or_default(); let n = l.len();
        l.extend(text.split(',').filter_map(|t| Policy::parse(t, url.has_host().then(|| url.clone()), false, true)).map(std::sync::Arc::new)); (l.len() > n).then_some(Csp(l))
    }
    fn ask(&self, u: Use, ok: impl Fn(&Policy, &Directive) -> bool) -> Vec<Hit> { self.0.iter().filter_map(|p| { let d = p.decides(u)?; (!ok(p, d)).then(|| p.hit(d)) }).collect() }
    /// Does any policy say something about this?
    pub fn about(&self, u: Use) -> bool { self.0.iter().any(|p| p.decides(u).is_some()) }
    /// Does a policy that counts name this directive itself?
    pub fn rules(&self, u: Use) -> bool { self.0.iter().any(|p| !p.report && p.decides(u).is_some()) }
    pub fn url(&self, u: Use, url: &Url, t: &Trust, redirected: bool) -> Vec<Hit> { self.ask(u, |p, d| d.url(u, url, p.own.as_ref(), t, redirected)) }
    /// `jump`: a javascript: address, which counts as a script element without its rights.
    pub fn inline(&self, u: Use, text: &str, t: &Trust, jump: bool) -> Vec<Hit> { self.ask(u, |_, d| d.inline(u, text, t, jump)) }
    pub fn eval(&self) -> Vec<Hit> { self.ask(Use::Eval, |_, d| d.has(&Source::UnsafeEval)) }
    pub fn wasm(&self) -> Vec<Hit> { self.ask(Use::Wasm, |_, d| d.has(&Source::UnsafeEval) || d.has(&Source::WasmEval)) }
    /// `around`: the origins of all frames around the document, None for an opaque one.
    pub fn framed(&self, around: &[Option<Url>]) -> Vec<Hit> { self.ask(Use::FrameAncestors, |p, d| around.iter().all(|a| d.sources.iter().any(|s| match a { Some(a) => s.fits(a, p.own.as_ref(), true), None => *s == Source::Any }))) }
    /// A script that already runs may load others when its nonce or 'strict-dynamic' let it in. V8 does not say which script
    /// asks, so every running script gets that right.
    pub fn running(&self) -> Trust { Trust { nonce: self.0.iter().flat_map(|p| p.decides(Use::ScriptElem)).flat_map(|d| &d.sources).find_map(|s| match s { Source::Nonce(n) => Some(n.clone()), _ => None }).unwrap_or_default(), ..Default::default() } }
}
/// The text in the console, in Chrome's words. `what`: "Loading the script 'http://...'" and so on.
pub fn said(u: Use, what: &str, h: &Hit) -> String {
    let end = if h.report { "The policy is report-only, so the violation has been logged but no further action has been taken." } else if matches!(u, Use::Frame | Use::FrameAncestors | Use::FormAction) { "The request has been blocked." } else { "The action has been blocked." };
    if matches!(u, Use::Eval) { return format!("{what} violates the following Content Security Policy directive because 'unsafe-eval' is not an allowed source of script: \"{}\". {end}", h.text) }
    let note = if h.name != u.name() { format!("Note that '{}' was not explicitly set, so '{}' is used as a fallback. ", u.name(), h.name) } else { String::new() };
    format!("{what} violates the following Content Security Policy directive: \"{}\". {note}{end}", h.text)
}
pub fn said_inline(u: Use, what: &str, text: Option<&str>, h: &Hit) -> String {
    let end = if h.report { "The policy is report-only, so the violation has been logged but no further action has been taken." } else { "The action has been blocked." };
    let hash = text.map_or("...".into(), |t| base64::engine::general_purpose::STANDARD.encode(sha(256, t.as_bytes())));
    let hashes = if text.is_none() { "Note that hashes do not apply to event handlers, style attributes and javascript: navigations unless the 'unsafe-hashes' keyword is present. " } else { "" };
    let note = if h.name == "default-src" { format!("Note also that '{}' was not explicitly set, so 'default-src' is used as a fallback. ", if u == Use::StyleElem { "style-src" } else { "script-src" }) } else { String::new() };
    format!("{what} violates the following Content Security Policy directive '{}'. Either the 'unsafe-inline' keyword, a hash ('sha256-{hash}'), or a nonce ('nonce-...') is required to enable inline execution. {hashes}{note}{end}", h.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Url { Url::parse(s).unwrap() }
    fn csp(t: &str) -> Csp { Csp::from_headers(&[("Content-Security-Policy".into(), t.into())], &u("https://own.example/dir/page")).unwrap() }
    fn may(p: &str, k: Use, to: &str) -> bool { !stops(&csp(p).url(k, &u(to), &Trust { parser: true, ..Default::default() }, false)) }
    fn inline(p: &str, k: Use, text: &str, nonce: &str, parser: bool) -> bool { !stops(&csp(p).inline(k, text, &Trust { nonce: nonce.into(), parser, ..Default::default() }, false)) }

    #[test]
    fn no_policy_costs_nothing() {
        assert!(Csp::from_headers(&[("content-type".into(), "text/html".into())], &u("https://a.example/")).is_none());
        for t in ["", " ; ; ", ","] { assert!(Csp::from_headers(&[("content-security-policy".into(), t.into())], &u("https://a.example/")).is_none(), "{t:?}") }
    }
    #[test]
    fn sources() {
        for (list, to, want) in [
            ("'none'", "https://own.example/a.js", false), ("", "https://own.example/a.js", false), ("'none' 'self'", "https://own.example/a.js", true),
            ("'self'", "https://own.example/a.js", true), ("'SELF'", "https://own.example/a.js", true), ("'self'", "http://own.example/a.js", false), ("'self'", "https://own.example:8443/a.js", false), ("'self'", "https://sub.own.example/a.js", false), ("'self'", "wss://own.example/s", true),
            ("*", "https://any.example:99/x", true), ("*", "data:text/plain,x", false), ("*", "blob:https://own.example/1", false),
            ("https:", "https://any.example/x", true), ("https:", "http://any.example/x", false), ("http:", "https://any.example/x", true), ("data:", "data:text/plain,x", true), ("blob:", "blob:https://own.example/1", true),
            ("cdn.example", "https://cdn.example/x", true), ("CDN.example", "https://cdn.example/x", true), ("cdn.example", "http://cdn.example/x", false), ("cdn.example", "https://a.cdn.example/x", false), ("cdn.example", "https://cdn.example:444/x", false),
            ("*.cdn.example", "https://a.b.cdn.example/x", true), ("*.cdn.example", "https://cdn.example/x", false), ("*.cdn.example", "https://evilcdn.example/x", false),
            ("http://cdn.example", "https://cdn.example/x", true), ("https://cdn.example", "http://cdn.example/x", false), ("http://cdn.example:80", "https://cdn.example/x", true),
            ("cdn.example:*", "https://cdn.example:444/x", true), ("cdn.example:444", "https://cdn.example:444/x", true), ("cdn.example:444", "https://cdn.example/x", false),
            ("cdn.example/lib/", "https://cdn.example/lib/a/b.js", true), ("cdn.example/lib/", "https://cdn.example/other.js", false), ("cdn.example/lib", "https://cdn.example/lib/a.js", false), ("cdn.example/a.js", "https://cdn.example/a.js?v=1", true), ("cdn.example/a%20b.js", "https://cdn.example/a%20b.js", true),
            ("nonsense^ 'what' https://*x.example", "https://x.example/", false), ("https://[::1]:8000", "https://[::1]:8000/x", true),
        ] { assert_eq!(may(&format!("img-src {list}"), Use::Img, to), want, "{list} | {to}") }
    }
    #[test]
    fn a_redirect_is_not_judged_by_its_path() {
        let c = csp("img-src cdn.example/lib/"); assert!(c.url(Use::Img, &u("https://cdn.example/other"), &Trust::default(), true).is_empty()); assert!(!c.url(Use::Img, &u("https://b.example/lib/"), &Trust::default(), true).is_empty());
    }
    #[test]
    fn fallbacks() {
        assert!(!may("default-src 'none'", Use::Connect, "https://own.example/")); assert!(may("default-src 'none'; connect-src 'self'", Use::Connect, "https://own.example/"));
        assert!(may("script-src 'none'", Use::Connect, "https://own.example/")); assert!(!may("script-src 'none'", Use::Worker, "https://own.example/w.js")); assert!(may("script-src 'none'; child-src 'self'", Use::Worker, "https://own.example/w.js"));
        assert!(!may("child-src 'none'", Use::Frame, "https://own.example/")); assert!(may("default-src 'none'", Use::FormAction, "https://own.example/")); assert!(may("default-src 'none'", Use::BaseUri, "https://own.example/"));
        assert!(may("script-src 'none'; script-src-elem 'self'", Use::ScriptElem, "https://own.example/")); assert!(may("img-src 'self'; img-src 'none'", Use::Img, "https://own.example/"), "the first directive of a name counts");
    }
    #[test]
    fn inline_scripts() {
        let good = "'sha256-n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg='"; // of "test"
        for (p, text, nonce, parser, want) in [
            ("script-src 'self'", "x", "", true, false), ("script-src 'unsafe-inline'", "x", "", true, true), ("default-src 'unsafe-inline'", "x", "", true, true), ("img-src 'none'", "x", "", true, true),
            ("script-src 'nonce-aB1'", "x", "aB1", true, true), ("script-src 'nonce-aB1'", "x", "ab1", true, false), ("script-src 'nonce-'", "x", "", true, false), ("script-src 'nonce-a' 'unsafe-inline'", "x", "", true, false),
            ("script-src 'strict-dynamic' 'nonce-a'", "x", "", false, true), ("script-src 'strict-dynamic' 'nonce-a'", "x", "", true, false), ("script-src 'strict-dynamic' 'unsafe-inline'", "x", "", true, false),
        ] { assert_eq!(inline(p, Use::ScriptElem, text, nonce, parser), want, "{p}") }
        assert!(inline(&format!("script-src {good}"), Use::ScriptElem, "test", "", true)); assert!(!inline(&format!("script-src {good}"), Use::ScriptElem, "test ", "", true));
        assert!(!inline(&format!("script-src {good}"), Use::ScriptAttr, "test", "", true)); assert!(inline(&format!("script-src 'unsafe-hashes' {good}"), Use::ScriptAttr, "test", "", true)); assert!(!inline("script-src 'nonce-a'", Use::ScriptAttr, "x", "a", true));
        for (n, t) in [(384, "sha384"), (512, "sha512")] { let h = base64::engine::general_purpose::STANDARD.encode(sha(n, b"test")); assert!(inline(&format!("script-src '{t}-{h}'"), Use::ScriptElem, "test", "", true)); assert!(inline(&format!("script-src '{t}-{}'", h.replace('+', "-").replace('/', "_")), Use::ScriptElem, "test", "", true)) }
    }
    #[test]
    fn script_files() {
        let ask = |p: &str, nonce: &str, integrity: &str, parser| !stops(&csp(p).url(Use::ScriptElem, &u("https://cdn.example/a.js"), &Trust { nonce: nonce.into(), integrity: integrity.into(), parser }, false));
        assert!(ask("script-src 'nonce-a'", "a", "", true)); assert!(!ask("script-src 'nonce-a'", "", "", true)); assert!(ask("script-src 'nonce-a' 'strict-dynamic'", "", "", false));
        assert!(!ask("script-src 'nonce-a' 'strict-dynamic' https:", "", "", true), "strict-dynamic switches hosts and schemes off"); assert!(ask("script-src 'sha256-YWJj'", "", "sha256-YWJj", true)); assert!(!ask("script-src 'sha256-YWJj'", "", "sha256-YWJj sha384-YWJj", true));
    }
    #[test]
    fn eval_and_wasm() {
        assert!(csp("img-src 'none'").eval().is_empty()); assert!(stops(&csp("default-src 'self'").eval())); assert!(csp("script-src 'unsafe-eval'").eval().is_empty()); assert!(stops(&csp("script-src 'wasm-unsafe-eval'").eval()));
        assert!(csp("script-src 'wasm-unsafe-eval'").wasm().is_empty()); assert!(stops(&csp("script-src 'self'").wasm())); assert!(stops(&csp("script-src-elem 'unsafe-eval'; default-src 'self'").eval()));
    }
    #[test]
    fn several_policies() {
        let own = u("https://own.example/"); let h = |l: &[(&str, &str)]| Csp::from_headers(&l.iter().map(|x| (x.0.to_string(), x.1.to_string())).collect::<Vec<_>>(), &own).unwrap(); let to = u("https://a.example/"); let t = Trust::default();
        assert!(stops(&h(&[("content-security-policy", "img-src *, img-src 'self'")]).url(Use::Img, &to, &t, false))); assert!(stops(&h(&[("content-security-policy", "img-src *"), ("Content-Security-Policy", "img-src 'self'")]).url(Use::Img, &to, &t, false)));
        let r = h(&[("content-security-policy-report-only", "img-src 'self'")]); let l = r.url(Use::Img, &to, &t, false); assert!(l.len() == 1 && !stops(&l)); assert!(!r.rules(Use::Img));
        let m = Csp::with_meta(None, "img-src 'none'; frame-ancestors 'none'", &own).unwrap(); assert!(!m.about(Use::FrameAncestors) && m.about(Use::Img)); assert_eq!(Csp::with_meta(Some(&m), "img-src *", &own).unwrap().0.len(), 2);
    }
    #[test]
    fn frames_around() {
        let (own, b) = (Some(u("https://own.example")), Some(u("https://b.example"))); let ok = |p: &str, l: &[Option<Url>]| !stops(&csp(p).framed(l));
        assert!(ok("default-src 'none'", &[b.clone()])); assert!(!ok("frame-ancestors 'none'", &[own.clone()])); assert!(ok("frame-ancestors 'self'", &[own.clone()])); assert!(!ok("frame-ancestors 'self'", &[own.clone(), b.clone()])); assert!(ok("frame-ancestors 'self' https://b.example", &[own, b])); assert!(!ok("frame-ancestors https:", &[None]));
    }
}
