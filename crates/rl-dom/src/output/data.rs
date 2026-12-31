use super::*;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value, json};

fn rendered_fragment_only(h: &str) -> bool { h.trim_start().get(..11).is_some_and(|p| p.eq_ignore_ascii_case("javascript:")) }

/// Absolute addresses of all `a[href]` and `area[href]` in document order, also those in shadow trees. `javascript:` links are left out.
pub fn links(doc: &Document, base: Option<&Url>) -> Vec<String> {
    links_in(doc, DOC, base).into_iter().map(|l| l.0).collect()
}
/// Address and text of the links in `root`, itself included. Links around a picture get its alt text.
pub fn links_in(doc: &Document, root: NodeId, base: Option<&Url>) -> Vec<(String, String)> { links_with(doc, root, base, None) }
/// The same without the words that a style sheet hides in a link.
pub fn links_with(doc: &Document, root: NodeId, base: Option<&Url>, veil: Option<&Veil>) -> Vec<(String, String)> {
    let base = base_of(doc, base);
    let flat = std::cell::OnceCell::new();
    std::iter::once(root).chain(doc.descendants_deep_in(root)).filter(|&n| matches!(doc.tag(n), "a" | "area")).filter_map(|n| Some((n, doc.attr(n, "href")?)))
        .filter(|(_, h)| !rendered_fragment_only(h)).map(|(n, h)| {
            let words = |t: String| t.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut t = words(doc.text_content(n));
            // words that are hidden inside the link are not what it says; a link that is hidden as a whole keeps its text
            if let Some(seen) = shown_text(doc, n, veil).map(words).filter(|s| !s.is_empty()) { t = seen }
            // a link in a shadow tree often holds only a slot
            if t.is_empty() { t = words(flat.get_or_init(|| Flat::of(doc)).below(doc, n).filter_map(|k| match &doc.node(k).data { NodeData::Text(t) if !is_unrendered(doc.tag(doc.node(k).parent)) => Some(&**t), _ => None }).collect()) }
            if t.is_empty() { t = doc.attr(n, "aria-label").or(doc.attr(n, "alt")).or_else(|| doc.descendants(n).find_map(|i| doc.attr(i, "alt"))).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ") }
            (absolute(base.as_ref(), h), t)
        }).collect()
}

/// The text of an element without its hidden parts, None when it has none.
fn shown_text(doc: &Document, n: NodeId, veil: Option<&Veil>) -> Option<String> {
    let hides = |k| is_hidden(doc, k) || veil.is_some_and(|v| v.marks.contains(&k) && (v.look)(k).is_some_and(|s| s.gone || s.hidden));
    let (mut at, mut cut, mut s) = (doc.next_in(n, n), false, String::new());
    while at != NIL {
        if doc.is_element(at) && hides(at) { cut = true; at = doc.next_skip(at, n); continue }
        if let NodeData::Text(t) = &doc.node(at).data { s.push_str(t) } at = doc.next_in(at, n)
    }
    cut.then_some(s)
}

/// `url(...)` and `@import "..."` targets in CSS text.
fn css_urls<'a>(css: &'a str, mut f: impl FnMut(&'a str)) {
    let mut rest = css;
    while let Some(p) = rest.find("url(") {
        rest = &rest[p + 4..];
        let t = rest.trim_start();
        let (v, after) = match t.as_bytes().first() {
            Some(&q @ (b'"' | b'\'')) => match t[1..].find(q as char) { Some(e) => (&t[1..1 + e], &t[e + 2..]), None => return },
            _ => match t.find(')') { Some(e) => (t[..e].trim(), &t[e..]), None => return },
        };
        f(v); rest = after;
    }
    let mut rest = css;
    while let Some(p) = rest.find("@import") {
        rest = &rest[p + 7..];
        let t = rest.trim_start();
        if let Some(&q @ (b'"' | b'\'')) = t.as_bytes().first() { if let Some(e) = t[1..].find(q as char) { f(&t[1..1 + e]); } }
    }
}
/// Every sub-resource address the page refers to, once each: {url, type, tag, nodeId}.
pub fn assets(doc: &Document, base: Option<&Url>) -> Vec<Value> {
    let base = base_of(doc, base);
    let base = base.as_ref();
    let mut seen = FxHashSet::default();
    let mut out = vec![];
    for n in doc.descendants(DOC) {
        let tag = doc.tag(n);
        if tag.is_empty() { continue; }
        let mut add = |u: &str, kind: &str| {
            let u = u.trim();
            if u.is_empty() || u.starts_with('#') || u.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) || rendered_fragment_only(u) || u.starts_with("about:") { return; }
            let u = absolute(base, u);
            if seen.insert(u.clone()) { out.push(json!({"url": u, "type": kind, "tag": tag, "nodeId": n})); }
        };
        let mut attr = |a: &str, kind: &str| if let Some(v) = doc.attr(n, a) { add(v, kind) };
        match tag {
            "img" => attr("src", "image"),
            "script" => attr("src", "script"),
            "iframe" | "frame" => attr("src", "document"),
            "video" => { attr("src", "media"); attr("poster", "image") }
            "audio" => attr("src", "media"),
            "source" => attr("src", "media"),
            "track" => attr("src", "track"),
            "embed" => attr("src", "object"),
            "object" => attr("data", "object"),
            "input" if doc.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("image")) => attr("src", "image"),
            "image" | "use" | "feImage" => attr("href", "image"),
            "body" | "table" | "td" | "th" => attr("background", "image"),
            "link" => {
                let rel = doc.attr(n, "rel").unwrap_or("").to_ascii_lowercase();
                let kind = rel.split_ascii_whitespace().find_map(|r| match r {
                    "stylesheet" => Some("stylesheet"), "icon" | "apple-touch-icon" | "apple-touch-icon-precomposed" | "mask-icon" => Some("image"), "manifest" => Some("manifest"), "modulepreload" => Some("script"),
                    "preload" | "prefetch" => Some(match doc.attr(n, "as").unwrap_or("") { "style" => "stylesheet", "script" => "script", "image" => "image", "font" => "font", "video" | "audio" => "media", "document" => "document", "fetch" => "fetch", _ => "other" }),
                    _ => None,
                });
                if let Some(k) = kind { attr("href", k) }
            }
            "style" => for c in doc.children(n) { if let NodeData::Text(t) = &doc.node(c).data { css_urls(t, |u| { let k = css_kind(u); add(u, k) }) } },
            _ => {}
        }
        if matches!(tag, "img" | "source") { if let Some(s) = doc.attr(n, "srcset") {
            // candidates are split at ", " or a comma after a descriptor; addresses may hold commas
            let mut r = s.trim_start();
            while !r.is_empty() {
                let e = r.find(|c: char| c.is_ascii_whitespace()).unwrap_or(r.len());
                let (u, rest) = r.split_at(e);
                add(u.trim_end_matches(','), "image");
                r = if u.ends_with(',') { rest } else { rest.find(',').map(|p| &rest[p + 1..]).unwrap_or("") }.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
            }
        } }
        if let Some(s) = doc.attr(n, "style") { if s.contains("url(") { css_urls(s, |u| add(u, "image")) } }
    }
    out
}
fn css_kind(u: &str) -> &'static str {
    let p = u.split(['?', '#']).next().unwrap_or("");
    match p.rsplit('.').next().unwrap_or("") { "woff" | "woff2" | "ttf" | "otf" | "eot" => "font", "css" => "stylesheet", _ => "image" }
}

/// Adds a value; a repeated key becomes an array.
fn put(m: &mut Map<String, Value>, k: &str, v: Value) {
    match m.get_mut(k) {
        None => { m.insert(k.to_string(), v); }
        Some(Value::Array(a)) => a.push(v),
        Some(old) => { let o = old.take(); *old = Value::Array(vec![o, v]); }
    }
}
struct Micro<'a> { base: Option<&'a Url>, open: Vec<(NodeId, Map<String, Value>, Map<String, Value>, Option<&'a str>)>, top: Vec<Value> }
impl<'a> Micro<'a> {
    fn value(&self, doc: &Document, n: NodeId) -> String {
        let a = |k| doc.attr(n, k);
        let url = |k| a(k).map(|v| absolute(self.base, v)).unwrap_or_default();
        match doc.tag(n) {
            "meta" => a("content").unwrap_or("").to_string(),
            "a" | "area" | "link" => url("href"),
            "img" | "audio" | "embed" | "iframe" | "source" | "track" | "video" => url("src"),
            "object" => url("data"),
            "data" | "meter" => a("value").unwrap_or("").to_string(),
            "time" => a("datetime").map(str::to_string).unwrap_or_else(|| squash(&doc.text_content(n))),
            _ => a("content").map(str::to_string).unwrap_or_else(|| squash(&doc.text_content(n))),
        }
    }
}
fn microdata<'a>(doc: &'a Document, root: NodeId, base: Option<&'a Url>) -> Vec<Value> {
    let mut m = Micro { base, open: vec![], top: vec![] };
    let close = |m: &mut Micro| {
        let (_, mut item, props, prop) = m.open.pop().unwrap();
        item.insert("properties".into(), Value::Object(props));
        match (prop, m.open.last_mut()) {
            (Some(p), Some(parent)) => for name in p.split_ascii_whitespace() { put(&mut parent.2, name, Value::Object(item.clone())) },
            _ => m.top.push(Value::Object(item)),
        }
    };
    let mut cur = root;
    loop {
        if doc.is_element(cur) {
            let prop = doc.attr(cur, "itemprop");
            if doc.attr(cur, "itemscope").is_some() && m.open.len() < 64 {
                let mut item = Map::new();
                if let Some(t) = doc.attr(cur, "itemtype") { item.insert("type".into(), squash(t).into()); }
                if let Some(t) = doc.attr(cur, "itemid") { item.insert("id".into(), absolute(base, t).into()); }
                m.open.push((cur, item, Map::new(), prop));
            } else if let Some(p) = prop {
                if !m.open.is_empty() { let v = m.value(doc, cur); let props = &mut m.open.last_mut().unwrap().2; for name in p.split_ascii_whitespace() { put(props, name, v.clone().into()) } }
            }
        }
        let f = doc.node(cur).first;
        if f != NIL { cur = f; continue; }
        loop {
            if m.open.last().is_some_and(|o| o.0 == cur) { close(&mut m) }
            if cur == root { return m.top; }
            let n = doc.node(cur);
            if n.next != NIL { cur = n.next; break; }
            cur = n.parent;
            if cur == NIL { return m.top; }
        }
    }
}
/// JSON-LD, microdata, OpenGraph, Twitter card, meta and link tags of the page as one JSON object.
pub fn structured_data(doc: &Document, base: Option<&Url>) -> Value { structured_data_in(doc, DOC, base) }
/// The same, only from the tags at and below `root`.
pub fn structured_data_in(doc: &Document, root: NodeId, base: Option<&Url>) -> Value {
    let base = base_of(doc, base);
    let base = base.as_ref();
    let (mut ld, mut errors) = (vec![], vec![]);
    let (mut og, mut tw, mut meta) = (Map::new(), Map::new(), Map::new());
    let mut link = vec![];
    let (mut has_micro, mut canonical, mut title) = (false, Value::Null, Value::Null);
    for n in std::iter::once(root).chain(doc.descendants(root)) {
        match doc.tag(n) {
            "script" if doc.attr(n, "type").is_some_and(|t| t.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/ld+json")) => {
                let t = doc.text_content(n);
                let t = t.trim().trim_start_matches("<!--").trim_end_matches("-->").trim().trim_start_matches("//<![CDATA[").trim_end_matches("//]]>").trim().trim_end_matches(';');
                if t.is_empty() { continue; }
                match serde_json::from_str::<Value>(t) {
                    Ok(Value::Array(a)) => ld.extend(a), Ok(v) => ld.push(v),
                    Err(_) => match serde_json::from_str::<Value>(&t.replace(['\n', '\r', '\t'], " ")) { Ok(Value::Array(a)) => ld.extend(a), Ok(v) => ld.push(v), Err(e) => errors.push(Value::from(format!("node {n}: invalid JSON-LD: {e}"))) },
                }
            }
            "meta" => {
                if let Some(c) = doc.attr(n, "charset") { meta.entry("charset").or_insert_with(|| c.into()); }
                let Some(c) = doc.attr(n, "content") else { continue };
                let Some(k) = doc.attr(n, "property").or_else(|| doc.attr(n, "name")).or_else(|| doc.attr(n, "http-equiv")) else { continue };
                let k = k.trim().to_ascii_lowercase();
                if k.is_empty() { continue; }
                if let Some(k) = k.strip_prefix("og:") { put(&mut og, k, c.into()) }
                else if let Some(k) = k.strip_prefix("twitter:") { put(&mut tw, k, c.into()) }
                else { put(&mut meta, &k, c.into()) }
            }
            "link" => if let (Some(rel), Some(href)) = (doc.attr(n, "rel"), doc.attr(n, "href")) {
                let u = absolute(base, href);
                if canonical.is_null() && rel.eq_ignore_ascii_case("canonical") { canonical = u.clone().into() }
                let mut o = Map::new();
                o.insert("rel".into(), rel.into()); o.insert("href".into(), u.into());
                for a in ["type", "hreflang", "title", "sizes", "media", "as"] { if let Some(v) = doc.attr(n, a) { o.insert(a.into(), v.into()); } }
                link.push(Value::Object(o));
            },
            "title" if title.is_null() && doc.tag(doc.node(n).parent) != "svg" => title = squash(&doc.text_content(n)).into(),
            "" => {}
            _ => {}
        }
        if !has_micro && doc.attr(n, "itemscope").is_some() { has_micro = true }
    }
    let micro = if has_micro { microdata(doc, root, base) } else { vec![] };
    let lang = doc.document_element();
    let lang = if lang == NIL { None } else { doc.attr(lang, "lang") };
    let mut v = json!({"title": title, "lang": lang, "canonical": canonical, "jsonLd": ld, "microdata": micro, "openGraph": og, "twitterCard": tw, "meta": meta, "links": link});
    if !errors.is_empty() { v["errors"] = Value::Array(errors) }
    v
}
