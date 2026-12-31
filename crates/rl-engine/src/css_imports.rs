//! `@import` in style sheets: finds the addresses, and puts the imported text where the rule stands.
use rustc_hash::{FxHashMap, FxHashSet};
use std::{fmt::Write, sync::Arc};
use url::Url;

/// Text of imported sheets by address. Empty: not there, or no style sheet.
pub type Imports = FxHashMap<String, Arc<str>>;
const DEEP: usize = 8;
const MOST: usize = 64;
const BIG: usize = 8 << 20;

struct Import<'a> { start: usize, end: usize, href: String, layer: Option<&'a str>, supports: Option<&'a str>, media: &'a str }
fn skip(s: &str, mut i: usize) -> usize {
    loop {
        i += s[i..].len() - s[i..].trim_start().len();
        if s[i..].starts_with("/*") { i = s[i + 2..].find("*/").map_or(s.len(), |e| i + e + 4) } else if s[i..].starts_with("<!--") { i += 4 } else { return i }
    }
}
fn word<'a>(s: &'a str, w: &str) -> Option<&'a str> { s.get(..w.len()).filter(|h| h.eq_ignore_ascii_case(w)).map(|_| &s[w.len()..]) }
/// The end of what starts with a quote or a bracket, behind its last character
fn closed(s: &str) -> usize {
    let b = s.as_bytes(); let (mut i, mut depth, mut q) = (0, 0, 0u8);
    while i < b.len() {
        match b[i] { b'\\' => i += 1, c if q != 0 => if c == q { q = 0; if depth == 0 { return i + 1 } }, c @ (b'"' | b'\'') => q = c, b'(' => depth += 1, b')' => { depth -= 1; if depth <= 0 { return i + 1 } } _ => {} }
        i += 1;
    }
    b.len()
}
fn unquoted(s: &str) -> &str { let s = s.trim(); match s.as_bytes() { [a @ (b'"' | b'\''), .., b] if a == b => &s[1..s.len() - 1], _ => s } }
/// The rules at the start of a sheet; behind any other rule than @charset and @layer they do not count.
fn found(s: &str) -> Vec<Import<'_>> {
    let mut l = vec![]; let mut i = 0;
    while l.len() < MOST {
        i = skip(s, i); let rest = &s[i..];
        if let Some(r) = word(rest, "@import") {
            let at = skip(r, 0); let r = &r[at..]; let from = s.len() - r.len(); let quoted = r.starts_with(['"', '\'']); if !quoted && word(r, "url(").is_none() { return l }
            let e = if quoted || r[4..].trim_start().starts_with(['"', '\'']) { closed(r) } else { r.find(')').map_or(r.len(), |e| e + 1) };
            let Some(href) = r.get(..e) else { return l }; let href = if quoted { unquoted(href) } else { unquoted(href[4..].trim_end_matches(')')) }.to_string();
            let mut tail = &r[e..]; let Some(semi) = tail.find(';').or((!tail.contains('{')).then_some(tail.len())) else { return l }; let end = (from + e + semi + 1).min(s.len()); tail = tail[..semi].trim();
            let (mut layer, mut supports) = (None, None);
            if let Some(t) = word(tail, "layer") { if t.starts_with('(') { let e = closed(t); layer = Some(t[..e].trim_matches(['(', ')']).trim()); tail = t[e..].trim() } else if t.is_empty() || t.starts_with(char::is_whitespace) { layer = Some(""); tail = t.trim() } }
            if let Some(t) = word(tail, "supports").filter(|t| t.starts_with('(')) { let e = closed(t); supports = Some(&t[..e]); tail = t[e..].trim() }
            if !href.is_empty() { l.push(Import { start: i, end, href, layer, supports, media: tail }) } i = end;
        } else if word(rest, "@charset").is_some() || word(rest, "@layer").is_some_and(|r| r.find([';', '{']).is_some_and(|k| r.as_bytes()[k] == b';')) { i += rest.find(';').map_or(rest.len(), |e| e + 1) } else { return l }
    }
    l
}
pub fn any(s: &str) -> bool { s.match_indices('@').any(|(i, _)| s.as_bytes().get(i + 1..i + 7).is_some_and(|w| w.eq_ignore_ascii_case(b"import"))) }
/// Addresses that these sheets need, also through imported ones, and that are not in `known`.
pub fn missing(sheets: &[(Arc<str>, Url)], known: &Imports) -> Vec<Url> {
    let mut todo: Vec<(Arc<str>, Url)> = sheets.to_vec(); let (mut seen, mut l) = (FxHashSet::default(), vec![]);
    while let Some((s, base)) = todo.pop() {
        if !any(&s) { continue }
        for i in found(&s) { let Ok(u) = base.join(&i.href) else { continue }; if seen.len() >= MOST || !seen.insert(u.to_string()) { continue } match known.get(u.as_str()) { Some(t) => todo.push((t.clone(), u)), None => l.push(u) } }
    }
    l
}
/// The sheet with the text of the imported ones in their places
pub fn expanded(s: &Arc<str>, base: &Url, known: &Imports) -> Arc<str> { if !any(s) { return s.clone() } let mut o = String::new(); put(s, base, known, &mut vec![], &mut o); o.into() }
/// `up`: the imports around this one, at most DEEP
fn put(s: &str, base: &Url, known: &Imports, up: &mut Vec<String>, o: &mut String) {
    let mut at = 0;
    for i in found(s) {
        o.push_str(&s[at..i.start]); at = i.end; let Ok(u) = base.join(&i.href) else { continue }; let key = u.to_string(); let Some(t) = known.get(&key).filter(|t| !t.is_empty()) else { continue };
        if up.len() >= DEEP || up.contains(&key) || o.len() > BIG { continue }
        let mut n = 0;
        if !i.media.is_empty() { let _ = write!(o, "@media {}{{", i.media); n += 1 } if let Some(c) = i.supports { let _ = write!(o, "@supports {c}{{"); n += 1 } if let Some(l) = i.layer { let _ = write!(o, "@layer {l}{{"); n += 1 }
        up.push(key); put(t, &u, known, up, o); up.pop(); o.push('\n'); for _ in 0..n { o.push('}') } o.push('\n');
    }
    o.push_str(&s[at..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn all(s: &str, files: &[(&str, &str)]) -> (Vec<String>, String) {
        let base = Url::parse("http://a.test/dir/page").unwrap(); let known: Imports = files.iter().map(|(u, t)| (format!("http://a.test/{u}"), Arc::from(*t))).collect(); let s: Arc<str> = s.into();
        (missing(&[(s.clone(), base.clone())], &known).iter().map(|u| u.path().to_string()).collect(), expanded(&s, &base, &known).split_whitespace().collect::<Vec<_>>().join(" "))
    }
    #[test] fn finds_the_addresses() {
        assert_eq!(all("/* x */ @charset \"a\"; @layer p, q; @IMPORT url( 'a;b.css' ) ; @import url(/c.css) print; @import \"d.css\"\n;p{} @import 'late.css';", &[]).0, ["/dir/a;b.css", "/c.css", "/dir/d.css"]);
        for s in ["", "@import", "@import ;", "@import url(", "@import '", "@import 'a", "@import \"é", "@import url(é", "@import x;", "@import 'a' {", "/*", "@layer", "@charset", "@import '\\"] { all(s, &[("dir/a", "p{}")]); }
    }
    #[test] fn puts_the_text_in_its_place() {
        assert_eq!(all("@import 'a.css'; q{}", &[("dir/a.css", "@import 'sub/b.css'; a{}"), ("dir/sub/b.css", "@import '../a.css'; b{}")]).1, "b{} a{} q{}");
        assert_eq!(all("@import 'a.css' layer(x) supports(color: red) screen and (min-width: 1px);q{}", &[("dir/a.css", "a{}")]).1, "@media screen and (min-width: 1px){@supports (color: red){@layer x{a{} }}} q{}");
        assert_eq!(all("@import 'a.css' layer;", &[("dir/a.css", "a{}")]).1, "@layer {a{} }");
    }
}
