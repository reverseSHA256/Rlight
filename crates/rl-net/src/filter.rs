//! Request blocking: user URL patterns, EasyList-style lists, built-in tracker domains.
use crate::{ResourceKind, cookies::{same_site, site_of}};
use rustc_hash::FxHashMap;
use url::Url;

/// Used in stealth mode.
const TRACKERS: &[&str] = &["google-analytics.com", "googletagmanager.com", "googletagservices.com", "googlesyndication.com", "googleadservices.com",
    "doubleclick.net", "adservice.google.com", "connect.facebook.net", "hotjar.com", "hotjar.io", "mixpanel.com", "segment.io", "segment.com",
    "amplitude.com", "heapanalytics.com", "fullstory.com", "mouseflow.com", "crazyegg.com", "clarity.ms", "bat.bing.com", "scorecardresearch.com",
    "quantserve.com", "quantcount.com", "chartbeat.com", "chartbeat.net", "newrelic.com", "nr-data.net", "criteo.com", "criteo.net", "taboola.com",
    "outbrain.com", "adnxs.com", "rubiconproject.com", "pubmatic.com", "openx.net", "casalemedia.com", "amazon-adsystem.com", "adsrvr.org",
    "moatads.com", "adsafeprotected.com", "doubleverify.com", "demdex.net", "omtrdc.net", "everesttech.net", "bluekai.com", "krxd.net", "exelator.com",
    "agkn.com", "rlcdn.com", "tapad.com", "mathtag.com", "bidswitch.net", "3lift.com", "sharethrough.com", "smartadserver.com", "yieldmo.com",
    "teads.tv", "media.net", "contextweb.com", "gumgum.com", "indexww.com", "lijit.com", "sovrn.com", "zemanta.com", "adform.net", "adroll.com",
    "mc.yandex.ru", "counter.yadro.ru", "statcounter.com", "histats.com", "matomo.cloud", "kissmetrics.com", "optimizely.com", "vwo.com",
    "visualwebsiteoptimizer.com", "analytics.tiktok.com", "ads-twitter.com", "analytics.twitter.com", "px.ads.linkedin.com", "snap.licdn.com",
    "sc-static.net", "tr.snapchat.com", "ct.pinterest.com", "branch.io", "appsflyer.com", "adjust.com", "bugsnag.com", "logrocket.com", "logrocket.io",
    "smartlook.com", "inspectlet.com", "luckyorange.com", "parsely.com", "parse.ly", "permutive.com", "sift.com", "fingerprint.com", "fpjs.io"];

const SCRIPT: u16 = 1; const IMAGE: u16 = 2; const STYLE: u16 = 4; const XHR: u16 = 8; const FRAME: u16 = 16; const DOCUMENT: u16 = 32; const OTHER: u16 = 64;
const ALL: u16 = SCRIPT | IMAGE | STYLE | XHR | FRAME | OTHER;
fn mask(k: ResourceKind) -> u16 {
    match k {
        ResourceKind::Document => DOCUMENT, ResourceKind::Subdocument => FRAME, ResourceKind::Script | ResourceKind::Worker => SCRIPT, ResourceKind::Stylesheet => STYLE,
        ResourceKind::Fetch | ResourceKind::Xhr => XHR, ResourceKind::Image => IMAGE, ResourceKind::Other | ResourceKind::Ping | ResourceKind::Media => OTHER,
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Anchor { None, Start, Domain }
struct Rule { pat: Box<[u8]>, anchor: Anchor, end: bool, types: u16, third: Option<bool>, inc: Box<[Box<str>]>, exc: Box<[Box<str>]> }

#[derive(Default)]
struct RuleSet { rules: Vec<Rule>, by_host: FxHashMap<Box<str>, Vec<u32>>, by_token: FxHashMap<Box<[u8]>, Vec<u32>>, generic: Vec<u32> }

fn is_sep(c: u8) -> bool { !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'%') || c >= 128) }
fn is_word(c: u8) -> bool { c.is_ascii_alphanumeric() || c == b'%' }

/// `*` = anything, `^` = separator or end of URL (when `sep`).
fn glob(pat: &[u8], s: &[u8], end: bool, sep: bool) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    loop {
        if p == pat.len() {
            if !end || i == s.len() { return true }
        } else if pat[p] == b'*' {
            star = Some((p + 1, i));
            p += 1;
            continue;
        } else if i < s.len() && (if sep && pat[p] == b'^' { is_sep(s[i]) } else { pat[p] == s[i] }) {
            p += 1; i += 1;
            continue;
        } else if i == s.len() {
            return pat[p..].iter().all(|c| *c == b'*' || (sep && *c == b'^'));
        }
        match star { Some((sp, si)) if si < s.len() => { star = Some((sp, si + 1)); p = sp; i = si + 1; } _ => return false }
    }
}

fn host_covers(host: &str, d: &str) -> bool { host.strip_suffix(d).is_some_and(|r| r.is_empty() || r.ends_with('.')) }

impl Rule {
    fn matches(&self, url: &[u8], host_at: usize, host_len: usize, kind: u16, third: bool, page_host: &str) -> bool {
        if self.types & kind == 0 || self.third.is_some_and(|t| t != third) { return false }
        if !self.inc.is_empty() && !self.inc.iter().any(|d| host_covers(page_host, d)) { return false }
        if self.exc.iter().any(|d| host_covers(page_host, d)) { return false }
        match self.anchor {
            Anchor::Start => glob(&self.pat, url, self.end, true),
            Anchor::None => (0..=url.len()).any(|i| (self.pat.first().is_none_or(|c| matches!(c, b'*' | b'^')) || url.get(i) == self.pat.first()) && glob(&self.pat, &url[i..], self.end, true)),
            Anchor::Domain => (host_at..host_at + host_len).any(|i| (i == host_at || url[i - 1] == b'.') && glob(&self.pat, &url[i..], self.end, true)),
        }
    }
}

impl RuleSet {
    fn add(&mut self, r: Rule) {
        let id = self.rules.len() as u32;
        let host_end = r.pat.iter().position(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))).unwrap_or(0);
        if r.anchor == Anchor::Domain && host_end > 0 && matches!(r.pat[host_end], b'^' | b'/') {
            let h = String::from_utf8_lossy(&r.pat[..host_end]).into_owned().into_boxed_str();
            self.by_host.entry(h).or_default().push(id);
        } else {
            // a whole word of the pattern that must also be a whole word of the URL
            let (p, mut best, mut i) = (&r.pat, 0..0, 0);
            while i < p.len() {
                if !is_word(p[i]) { i += 1; continue }
                let s = i;
                while i < p.len() && is_word(p[i]) { i += 1 }
                let left = if s == 0 { r.anchor != Anchor::None } else { p[s - 1] != b'*' };
                let right = if i == p.len() { r.end } else { p[i] != b'*' };
                if left && right && i - s >= 3 && i - s > best.len() && !matches!(&p[s..i], b"http" | b"https" | b"www" | b"com") { best = s..i }
            }
            if best.is_empty() { self.generic.push(id) } else { self.by_token.entry(p[best].into()).or_default().push(id) }
        }
        self.rules.push(r);
    }
    fn hit(&self, url: &[u8], host: &str, host_at: usize, kind: u16, third: bool, page_host: &str) -> bool {
        let test = |ids: &[u32]| ids.iter().any(|i| self.rules[*i as usize].matches(url, host_at, host.len(), kind, third, page_host));
        if !self.by_host.is_empty() {
            let mut d = host;
            loop {
                if self.by_host.get(d).is_some_and(|v| test(v)) { return true }
                match d.split_once('.') { Some((_, r)) => d = r, None => break }
            }
        }
        if !self.by_token.is_empty() {
            for w in url.split(|c| !is_word(*c)).filter(|w| w.len() >= 3) {
                if self.by_token.get(w).is_some_and(|v| test(v)) { return true }
            }
        }
        test(&self.generic)
    }
}

#[derive(Default)]
pub struct Filter { block: RuleSet, allow: RuleSet, user: Vec<Box<[u8]>>, any: bool }
impl Filter {
    pub fn new(block_urls: &[String], stealth: bool) -> Self {
        let mut f = Filter::default();
        for p in block_urls.iter().filter(|p| !p.is_empty()) {
            let p = p.to_ascii_lowercase();
            f.user.push(if p.contains('*') { p } else { format!("*{p}*") }.into_bytes().into());
        }
        if stealth { for d in TRACKERS { f.add_line(&format!("||{d}^")) } }
        f.any = !f.block.rules.is_empty();
        f
    }
    pub fn add_list(&mut self, text: &str) {
        for l in text.lines() { self.add_line(l.trim()) }
        self.any = !self.block.rules.is_empty();
    }
    /// Lines with options outside the supported subset are skipped, since a half-understood rule would block too much.
    fn add_line(&mut self, line: &str) {
        if line.is_empty() || line.starts_with(['!', '[', '#']) || line.contains("##") || line.contains("#@#") || line.contains("#?#") || line.contains("#$#") || !line.is_ascii() { return }
        if let Some(h) = line.strip_prefix("0.0.0.0 ").or_else(|| line.strip_prefix("127.0.0.1 ")) { // hosts file
            let h = h.split_whitespace().next().unwrap_or("");
            if h.contains('.') && h != "0.0.0.0" { self.add_line(&format!("||{h}^")) }
            return;
        }
        let (exception, line) = match line.strip_prefix("@@") { Some(r) => (true, r), None => (false, line) };
        let (mut body, opts) = match line.rfind('$') { Some(i) if i + 1 < line.len() && !line[i..].contains('/') => (&line[..i], &line[i + 1..]), _ => (line, "") };
        if body.len() > 1 && body.starts_with('/') && body.ends_with('/') { return } // regular expression
        let (mut on, mut off, mut third, mut inc, mut exc) = (0u16, 0u16, None, vec![], vec![]);
        for o in opts.split(',').filter(|o| !o.is_empty()) {
            let (neg, o) = match o.strip_prefix('~') { Some(r) => (true, r), None => (false, o) };
            let m = match o {
                "script" => SCRIPT, "image" => IMAGE, "stylesheet" | "css" => STYLE, "xmlhttprequest" | "xhr" => XHR, "subdocument" | "frame" => FRAME,
                "document" | "doc" => DOCUMENT, "other" | "font" | "media" | "ping" | "websocket" | "object" => OTHER, "all" => ALL | DOCUMENT,
                "third-party" | "3p" => { third = Some(!neg); continue }
                "first-party" | "1p" => { third = Some(neg); continue }
                "important" | "match-case" => continue,
                _ => match o.strip_prefix("domain=") {
                    Some(l) => {
                        for d in l.split('|') { match d.strip_prefix('~') { Some(d) => exc.push(d.to_ascii_lowercase().into()), None => inc.push(d.to_ascii_lowercase().into()) } }
                        continue;
                    }
                    None => return,
                },
            };
            if neg { off |= m } else { on |= m }
        }
        let types = if on != 0 { on } else { ALL & !off };
        let anchor = if let Some(r) = body.strip_prefix("||") { body = r; Anchor::Domain } else if let Some(r) = body.strip_prefix('|') { body = r; Anchor::Start } else { Anchor::None };
        let end = match body.strip_suffix('|') { Some(r) => { body = r; true } None => false };
        let body = if anchor == Anchor::None { body.trim_start_matches('*') } else { body };
        let body = if end { body } else { body.trim_end_matches('*') };
        if body.len() < 3 && inc.is_empty() { return }
        let r = Rule { pat: body.to_ascii_lowercase().into_bytes().into(), anchor, end, types, third, inc: inc.into(), exc: exc.into() };
        if exception { self.allow.add(r) } else { self.block.add(r) }
    }

    pub fn blocked(&self, url: &Url, kind: ResourceKind, page: Option<&Url>) -> bool {
        if self.user.is_empty() && !self.any { return false }
        let lower = url.as_str().to_ascii_lowercase();
        let s = lower.as_bytes();
        if self.user.iter().any(|p| glob(p, s, true, false)) { return true }
        if !self.any { return false }
        let host = url.host_str().unwrap_or("");
        let host_at = lower.find(host).unwrap_or(0);
        let page_host = page.and_then(|p| p.host_str()).unwrap_or(host);
        let third = page.is_some_and(|p| !same_site(p, url) && site_of(page_host) != site_of(host));
        let k = mask(kind);
        self.block.hit(s, host, host_at, k, third, page_host) && !self.allow.hit(s, host, host_at, k, third, page_host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> Url { Url::parse(s).unwrap() }
    #[test]
    fn rules() {
        let mut f = Filter::new(&["*://img.test/*.png".into(), "forbidden".into()], false);
        f.add_list("! c\n||ads.com^\n@@||ads.com/ok.js$script\n/banner/*/img^\n||cdn.net^$third-party,script\n&ad_box=\n|https://exact.org/x|\n-pop.js$domain=news.com|~sport.news.com\nexample##.ad\n||bad.com^$csp=x\n0.0.0.0 hosts.example");
        let p = u("https://page.org/");
        let b = |s: &str, k| f.blocked(&u(s), k, Some(&p));
        use ResourceKind::*;
        assert!(b("https://img.test/a/b.png", Image) && !b("https://img.test/a/b.gif", Image));
        assert!(b("https://a.b/FORBIDDEN/x", Fetch));
        assert!(b("https://x.ads.com/a", Script) && !b("https://nads.com/a", Script) && !b("https://ads.com/a", Document) && b("https://ads.com/a", Subdocument));
        assert!(!b("https://ads.com/ok.js", Script) && b("https://ads.com/ok.js", Image));
        assert!(b("https://z.org/banner/1/img", Image) && b("https://z.org/banner/1/img?x", Image) && !b("https://z.org/banner/1/imgs", Image));
        assert!(b("https://cdn.net/a.js", Script) && !b("https://cdn.net/a.css", Stylesheet));
        assert!(!f.blocked(&u("https://cdn.net/a.js"), Script, Some(&u("https://www.cdn.net/"))));
        assert!(b("https://q.org/?a=1&ad_box=2", Fetch));
        assert!(b("https://exact.org/x", Fetch) && !b("https://exact.org/xy", Fetch));
        assert!(f.blocked(&u("https://q.org/a-pop.js"), Script, Some(&u("https://www.news.com/"))) && !f.blocked(&u("https://q.org/a-pop.js"), Script, Some(&u("https://sport.news.com/"))) && !b("https://q.org/a-pop.js", Script));
        assert!(!b("https://bad.com/", Script) && b("http://hosts.example/x", Script));
    }
    #[test]
    fn stealth_list() {
        let f = Filter::new(&[], true);
        assert!(f.blocked(&u("https://www.google-analytics.com/a.js"), ResourceKind::Script, None));
        assert!(!f.blocked(&u("https://google.com/a.js"), ResourceKind::Script, None));
    }
}
