//! Stylesheet parsing: rules, conditional groups, layers, nesting, shorthand expansion, value parsers.
use crate::types::*;
use rl_dom::Selector;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Decl { pub name: Arc<str>, pub value: Arc<str>, pub important: bool }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key { Id(String), Class(String), Tag(String), Any }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pseudo { None, Before, After, Marker }
pub struct Rule { pub sel: Selector, pub spec: u32, pub key: Key, pub pseudo: Pseudo, pub host: bool, pub layer: u16, pub decls: Arc<[Decl]> }
#[derive(Default)]
pub struct Sheet { pub rules: Vec<Rule>, pub layers: Vec<String>, pub registered: Vec<(Arc<str>, Arc<str>)> }
pub const NO_LAYER: u16 = u16::MAX;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Media { pub w: f32, pub h: f32, pub dpr: f32, pub mobile: bool, pub prefs: rl_engine::MediaPrefs }

pub fn strip_comments(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains("/*") { return s.into(); }
    let b = s.as_bytes(); let mut out = String::with_capacity(s.len()); let (mut i, mut start) = (0, 0); let mut q = 0u8;
    while i < b.len() {
        let c = b[i];
        if q != 0 { if c == b'\\' { i += 1 } else if c == q || c == b'\n' { q = 0 } i += 1; continue; }
        if c == b'"' || c == b'\'' { q = c }
        else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            out.push_str(&s[start..i]);
            match s[i + 2..].find("*/") { Some(e) => { i += e + 4; start = i; out.push(' '); continue; } None => { return out.into(); } }
        } else if c == b'\\' { i += 1 }
        i += 1;
    }
    if start < s.len() { out.push_str(&s[start..]); }
    out.into()
}
/// Position of the first byte from `stop` outside strings, () and []; `{}` pairs are skipped unless '{' is in `stop`.
fn find_top(s: &str, from: usize, stop: &[u8]) -> Option<usize> {
    let b = s.as_bytes(); let (mut i, mut depth) = (from, 0i32);
    while i < b.len() {
        let c = b[i];
        if depth <= 0 && stop.contains(&c) { return Some(i); }
        match c {
            b'\\' => i += 1,
            b'"' | b'\'' => { i += 1; while i < b.len() && b[i] != c && b[i] != b'\n' { if b[i] == b'\\' { i += 1 } i += 1; } }
            b'(' if i >= 3 && s.is_char_boundary(i - 3) && b[i - 3..i].eq_ignore_ascii_case(b"url") && !matches!(b.get(i + 1), Some(b'"' | b'\'')) => { while i < b.len() && b[i] != b')' { if b[i] == b'\\' { i += 1 } i += 1; } }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}
pub fn split_top(s: &str, sep: u8) -> Vec<&str> {
    let mut v = vec![]; let mut p = 0;
    while let Some(e) = find_top(s, p, &[sep]) { v.push(s[p..e].trim()); p = e + 1; }
    v.push(s[p..].trim()); v
}
/// Splits on whitespace outside brackets and strings.
pub fn words(s: &str) -> Vec<&str> {
    let mut v = vec![]; let mut p = 0; let s = s.trim();
    loop {
        while p < s.len() && s.as_bytes()[p].is_ascii_whitespace() { p += 1 }
        if p >= s.len() { return v; }
        match find_top(s, p, b" \t\n\r\x0c") { Some(e) => { v.push(&s[p..e]); p = e; } None => { v.push(&s[p..]); return v; } }
    }
}

pub fn parse_sheet(src: &str, m: &Media) -> Sheet {
    let clean = strip_comments(src); let mut sh = Sheet::default();
    rules(&clean, m, &mut sh, &[], "", NO_LAYER, 0); sh
}
fn layer_id(sh: &mut Sheet, name: String) -> u16 { if let Some(i) = sh.layers.iter().position(|l| *l == name) { return i as u16; } sh.layers.push(name); (sh.layers.len() - 1) as u16 }

/// Parses a rule list, or the body of a style rule when `parents` is not empty.
fn rules(s: &str, m: &Media, sh: &mut Sheet, parents: &[String], layer_name: &str, layer: u16, depth: u8) {
    if depth > 24 { return; }
    let mut p = 0; let b = s.as_bytes(); let mut decls: Vec<Decl> = vec![];
    while p < s.len() {
        while p < s.len() && (b[p].is_ascii_whitespace() || b[p] == b';' || b[p] == b'}') { p += 1 }
        if p >= s.len() { break; }
        if s[p..].starts_with("<!--") { p += 4; continue; }
        if s[p..].starts_with("-->") { p += 3; continue; }
        let custom = !parents.is_empty() && s[p..].starts_with("--");
        let stop: &[u8] = if custom { b";" } else if parents.is_empty() && b[p] != b'@' { b"{" } else { b"{;" };
        let e = find_top(s, p, stop).unwrap_or(s.len());
        let head = s[p..e].trim();
        if e >= s.len() || b[e] == b';' {
            if let Some(at) = head.strip_prefix('@') {
                if let Some(names) = at.strip_prefix("layer") { for n in names.split(',') { let n = n.trim(); if !n.is_empty() { let full = join(layer_name, n); layer_id(sh, full); } } }
            } else if !parents.is_empty() { decl(head, &mut decls) }
            p = e + 1; continue;
        }
        let end = find_top(s, e + 1, b"}").unwrap_or(s.len());
        let body = &s[e + 1..end]; p = end + 1;
        if let Some(at) = head.strip_prefix('@') {
            // declarations before a nested group keep their place in the cascade
            flush(sh, parents, &mut decls, layer);
            let n = at.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(at.len());
            let (name, prelude) = (at[..n].to_ascii_lowercase(), at[n..].trim());
            match name.as_str() {
                "media" => if media(prelude, m) { rules(body, m, sh, parents, layer_name, layer, depth + 1) },
                "supports" => if condition(prelude, &supports_leaf) { rules(body, m, sh, parents, layer_name, layer, depth + 1) },
                "container" => { let q = prelude.find('(').map(|i| &prelude[i..]).unwrap_or(prelude); if !prelude.contains("style(") && condition(q, &|f| media_feature(f, m)) { rules(body, m, sh, parents, layer_name, layer, depth + 1) } }
                "layer" => {
                    let full = if prelude.is_empty() { format!("{layer_name}.<{}>", sh.layers.len()) } else { join(layer_name, prelude) };
                    let id = layer_id(sh, full.clone()); rules(body, m, sh, parents, &full, id, depth + 1)
                }
                "property" => { let mut d = vec![]; for x in split_top(body, b';') { if let Some((k, v)) = x.split_once(':') { if k.trim() == "initial-value" { d.push(v.trim().to_string()) } } } if let Some(v) = d.pop() { sh.registered.push((prelude.into(), v.into())) } }
                _ => {}
            }
            continue;
        }
        let sels: Vec<String> = if parents.is_empty() { split_top(head, b',').into_iter().map(String::from).collect() } else {
            flush(sh, parents, &mut decls, layer);
            let mut v = vec![];
            for n in split_top(head, b',') { for q in parents { if v.len() < 512 { v.push(if n.contains('&') { n.replace('&', q) } else { format!("{q} {n}") }) } } } v
        };
        if body.as_bytes().contains(&b'{') { rules(body, m, sh, &sels, layer_name, layer, depth + 1) }
        else { let mut d = decls_of(body); flush(sh, &sels, &mut d, layer) }
    }
    if !parents.is_empty() { flush(sh, parents, &mut decls, layer) }
}
fn join(a: &str, b: &str) -> String { if a.is_empty() { b.to_string() } else { format!("{a}.{b}") } }
fn flush(sh: &mut Sheet, sels: &[String], decls: &mut Vec<Decl>, layer: u16) {
    if decls.is_empty() { return; }
    let d: Arc<[Decl]> = std::mem::take(decls).into();
    for s in sels { if let Some(r) = rule(s, layer, &d) { sh.rules.push(r) } }
}
fn rule(text: &str, layer: u16, decls: &Arc<[Decl]>) -> Option<Rule> {
    let mut t = text.trim().to_string(); let mut pseudo = Pseudo::None; let mut host = false; let mut extra = 0;
    let low = t.to_ascii_lowercase();
    for (n, k) in [("::before", Pseudo::Before), (":before", Pseudo::Before), ("::after", Pseudo::After), (":after", Pseudo::After), ("::marker", Pseudo::Marker)] {
        if low.ends_with(n) { t.truncate(t.len() - n.len()); pseudo = k; extra = 1; break; }
    }
    if t.contains("::") { return None; }
    if pseudo != Pseudo::None && (t.is_empty() || t.ends_with([' ', '>', '+', '~'])) { t.push('*') }
    if let Some(r) = t.strip_prefix(":host") {
        let r = if let Some(x) = r.strip_prefix('(') { let e = x.find(')')?; extra += 1024; if x[e + 1..].trim().is_empty() { host = true; x[..e].to_string() } else { return None } }
            else if r.trim().is_empty() { host = true; extra += 1024; "*".into() } else if r.starts_with(' ') { r.trim().trim_start_matches('>').to_string() } else { return None };
        t = r;
    }
    let sel = Selector::parse(&t).ok()?;
    let (spec, key) = analyse(&t);
    Some(Rule { sel, spec: spec + extra, key, pseudo, host, layer, decls: decls.clone() })
}
/// Specificity packed as a<<20 | b<<10 | c, and the hash key of the last compound.
pub fn analyse(t: &str) -> (u32, Key) {
    let b = t.as_bytes(); let mut i = 0; let (mut a, mut bb, mut c) = (0u32, 0u32, 0u32); let mut key = Key::Any;
    let ident = |i: &mut usize| { let st = *i; while *i < b.len() { let c = b[*i]; if c == b'\\' { *i += 2; continue; } if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80 { *i += 1 } else { break } } unescape(&t[st..(*i).min(t.len())]) };
    while i < b.len() {
        match b[i] {
            b'#' => { i += 1; key = Key::Id(ident(&mut i)); a += 1 }
            b'.' => { i += 1; let n = ident(&mut i); if !matches!(key, Key::Id(_)) { key = Key::Class(n) } bb += 1 }
            b'[' => { i = find_top(t, i + 1, b"]").map_or(b.len(), |e| e + 1); bb += 1 }
            b':' => {
                i += 1; if b.get(i) == Some(&b':') { i += 1 }
                let n = ident(&mut i).to_ascii_lowercase();
                if b.get(i) == Some(&b'(') {
                    let e = find_top(t, i + 1, b")").unwrap_or(b.len()); let inner = &t[(i + 1).min(e)..e]; i = e + 1;
                    match n.as_str() {
                        "where" => {}
                        "is" | "not" | "has" | "matches" | "-webkit-any" => { let s = split_top(inner, b',').iter().map(|x| analyse(x).0).max().unwrap_or(0); a += s >> 20; bb += s >> 10 & 1023; c += s & 1023 }
                        _ => bb += 1,
                    }
                } else { bb += 1; if n == "root" && key == Key::Any { key = Key::Tag("html".into()) } }
            }
            b' ' | b'>' | b'+' | b'~' | b'\t' | b'\n' | b'\r' | 0x0c => { i += 1; if i < b.len() && !t[i..].trim().is_empty() { key = Key::Any } }
            b'*' | b'|' => i += 1,
            x if x.is_ascii_alphanumeric() || x == b'-' || x == b'_' || x == b'\\' || x >= 0x80 => { let n = ident(&mut i); c += 1; if key == Key::Any { key = Key::Tag(n.to_ascii_lowercase()) } }
            _ => i += 1,
        }
    }
    (a.min(1023) << 20 | bb.min(1023) << 10 | c.min(1023), key)
}
fn unescape(s: &str) -> String {
    if !s.contains('\\') { return s.to_string(); }
    let mut o = String::new(); let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' { o.push(c); continue; }
        let mut h = String::new();
        while h.len() < 6 && it.peek().is_some_and(|c| c.is_ascii_hexdigit()) { h.push(it.next().unwrap()) }
        if h.is_empty() { if let Some(c) = it.next() { o.push(c) } } else { if it.peek().is_some_and(|c| c.is_whitespace()) { it.next(); } o.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}')) }
    }
    o
}

/// Boolean condition grammar shared by @media and @supports; `leaf` gets the text inside the parentheses, or `name(args)`.
fn condition(s: &str, leaf: &dyn Fn(&str) -> bool) -> bool {
    let s = s.trim();
    let w = words(s);
    if w.len() > 1 {
        if w[0].eq_ignore_ascii_case("not") { return !condition(&s[3..], leaf); }
        for (op, all) in [("or", false), ("and", true)] {
            if w.iter().any(|x| x.eq_ignore_ascii_case(op)) {
                let mut parts: Vec<Vec<&str>> = vec![vec![]];
                for x in &w { if x.eq_ignore_ascii_case(op) { parts.push(vec![]) } else { parts.last_mut().unwrap().push(x) } }
                let mut it = parts.iter().map(|p| condition(&p.join(" "), leaf));
                return if all { it.all(|x| x) } else { it.any(|x| x) };
            }
        }
    }
    if s.starts_with('(') && s.ends_with(')') {
        let inner = s[1..s.len() - 1].trim();
        if inner.starts_with('(') || inner.to_ascii_lowercase().starts_with("not ") || inner.to_ascii_lowercase().starts_with("not(") || inner.starts_with("selector(") { return condition(inner, leaf); }
        return leaf(inner);
    }
    leaf(s)
}
fn supports_leaf(f: &str) -> bool {
    if let Some(s) = f.strip_prefix("selector(") { return Selector::parse(s.trim_end_matches(')')).is_ok(); }
    match f.split_once(':') { Some((k, v)) => { let (k, v) = (k.trim(), v.trim()); k.starts_with("--") || (!k.starts_with("-moz") && !k.starts_with("-ms") && known(k) && valid(k, v)) } None => false }
}
pub fn media(q: &str, m: &Media) -> bool {
    if q.trim().is_empty() { return true; }
    split_top(q, b',').iter().any(|q| {
        let mut w = words(q); let mut neg = false;
        if w.first().is_some_and(|x| x.eq_ignore_ascii_case("only")) { w.remove(0); }
        if w.len() > 1 && w[0].eq_ignore_ascii_case("not") && !w[1].starts_with('(') { neg = true; w.remove(0); }
        let mut ok = true;
        if w.first().is_some_and(|x| !x.starts_with('(') && !x.eq_ignore_ascii_case("not")) {
            ok = match w[0].to_ascii_lowercase().as_str() { "all" => true, "screen" => !m.prefs.print, "print" => m.prefs.print, _ => false }; w.remove(0);
            if w.first().is_some_and(|x| x.eq_ignore_ascii_case("and")) { w.remove(0); }
        }
        if ok && !w.is_empty() { ok = condition(&w.join(" "), &|f| media_feature(f, m)) }
        ok != neg
    })
}
fn media_feature(f: &str, m: &Media) -> bool {
    let f = f.to_ascii_lowercase(); let ctx = Ctx { vw: m.w, vh: m.h, ..Ctx::default() };
    let num = |v: &str| -> Option<f32> {
        let v = v.trim();
        for (u, k) in [("dppx", 1.0), ("dpi", 1.0 / 96.0), ("dpcm", 2.54 / 96.0), ("x", 1.0)] { if let Some(n) = v.strip_suffix(u) { if let Ok(n) = n.trim().parse::<f32>() { if u != "x" || !v.ends_with("px") { return Some(n * k); } } } }
        if let Some((a, b)) = v.split_once('/') { return Some(a.trim().parse::<f32>().ok()? / b.trim().parse::<f32>().ok()?); }
        if let Ok(n) = v.parse::<f32>() { return Some(n); }
        match parse_len(v, &ctx)? { Length::Px(p) => Some(p), _ => None }
    };
    let get = |n: &str| match n { "width" | "device-width" | "inline-size" => Some(m.w), "height" | "device-height" | "block-size" => Some(m.h), "aspect-ratio" | "device-aspect-ratio" => Some(m.w / m.h.max(1.0)),
        "resolution" | "-webkit-device-pixel-ratio" => Some(m.dpr), "color" => Some(8.0), "monochrome" | "color-index" | "grid" => Some(0.0), _ => None };
    if let Some((k, v)) = f.split_once(':') {
        let (k, v) = (k.trim(), v.trim());
        if let Some(n) = k.strip_prefix("min-").or_else(|| k.strip_prefix("-webkit-min-").map(|_| "resolution")) { return matches!((get(n), num(v)), (Some(a), Some(b)) if a >= b); }
        if let Some(n) = k.strip_prefix("max-").or_else(|| k.strip_prefix("-webkit-max-").map(|_| "resolution")) { return matches!((get(n), num(v)), (Some(a), Some(b)) if a <= b); }
        if let (Some(a), Some(b)) = (get(k), num(v)) { return (a - b).abs() < 0.001; }
        return match k {
            "orientation" => (v == "portrait") == (m.h >= m.w), "prefers-color-scheme" => v == if m.prefs.dark { "dark" } else { "light" }, "prefers-reduced-motion" => v == if m.prefs.reduced_motion { "reduce" } else { "no-preference" }, "prefers-contrast" | "prefers-reduced-transparency" | "prefers-reduced-data" => v == "no-preference",
            "hover" | "any-hover" => (v == "hover") != m.mobile, "pointer" | "any-pointer" => v == if m.mobile { "coarse" } else { "fine" },
            "display-mode" => v == "browser", "scripting" => v == "enabled", "update" => v == "fast", "color-gamut" => v == "srgb", "forced-colors" | "inverted-colors" => v == "none", "overflow-block" | "overflow-inline" => v == "scroll", "dynamic-range" => v == "standard", _ => false };
    }
    if f.contains(['<', '>', '=']) {
        let mut parts = vec![]; let mut ops = vec![]; let mut cur = String::new(); let mut it = f.chars().peekable();
        while let Some(c) = it.next() { if matches!(c, '<' | '>' | '=') { let eq = c == '=' || it.peek() == Some(&'='); if c != '=' && eq { it.next(); } ops.push((c, eq)); parts.push(std::mem::take(&mut cur)) } else { cur.push(c) } }
        parts.push(cur);
        let vals: Vec<Option<f32>> = parts.iter().map(|p| get(p.trim()).or_else(|| num(p))).collect();
        return ops.iter().enumerate().all(|(i, (c, eq))| match (vals[i], vals[i + 1]) { (Some(a), Some(b)) => match c { '<' => a < b || (*eq && a == b), '>' => a > b || (*eq && a == b), _ => a == b }, _ => false });
    }
    match f.trim() { "hover" | "any-hover" => !m.mobile, "pointer" | "any-pointer" | "scripting" | "update" => true, k => get(k).is_some_and(|v| v != 0.0) }
}

pub fn decls_of(body: &str) -> Vec<Decl> {
    let mut v = Vec::new(); let mut p = 0;
    while p < body.len() { let e = find_top(body, p, b";").unwrap_or(body.len()); decl(&body[p..e], &mut v); p = e + 1; }
    v
}
fn decl(s: &str, out: &mut Vec<Decl>) {
    let Some((n, v)) = s.split_once(':') else { return }; let n = n.trim(); let mut v = v.trim(); let mut important = false;
    if n.is_empty() || n.contains(|c: char| c.is_whitespace() || c == '{') { return; }
    if let Some(i) = v.rfind('!') { if v[i + 1..].trim().eq_ignore_ascii_case("important") { important = true; v = v[..i].trim_end(); } }
    if n.starts_with("--") { out.push(Decl { name: n.into(), value: v.into(), important }); return; }
    if v.is_empty() { return; }
    let n = n.to_ascii_lowercase();
    if has_var(v) { out.push(Decl { name: n.into(), value: v.into(), important }); return; }
    expand(&n, v, &mut |k, v| if valid(k, v) { out.push(Decl { name: k.into(), value: v.into(), important }) });
}
pub fn has_var(v: &str) -> bool { v.contains("var(") || v.contains("env(") }
/// Substitutes var(); None when a variable is missing without a fallback.
pub fn substitute(v: &str, get: &dyn Fn(&str) -> Option<Arc<str>>, depth: u8) -> Option<String> {
    if depth > 16 { return None; }
    let mut out = String::with_capacity(v.len() + 16); let mut rest = v;
    loop {
        let i = match (rest.find("var("), rest.find("env(")) { (Some(a), Some(b)) => a.min(b), (Some(a), None) | (None, Some(a)) => a, _ => { out.push_str(rest); break } };
        if out.len() > 1 << 20 { return None; }
        out.push_str(&rest[..i]);
        let env = rest[i..].starts_with("env("); let inner_start = i + 4;
        let end = find_top(rest, inner_start, b")").unwrap_or(rest.len()); let inner = &rest[inner_start..end];
        let (name, fb) = match find_top(inner, 0, b",") { Some(c) => (inner[..c].trim(), Some(inner[c + 1..].trim())), None => (inner.trim(), None) };
        let val = if env { None } else { get(name).and_then(|v| if has_var(&v) { substitute(&v, get, depth + 1) } else { Some(v.to_string()) }) };
        match (val, fb) { (Some(v), _) => out.push_str(&v), (None, Some(f)) => out.push_str(&if has_var(f) { substitute(f, get, depth + 1)? } else { f.to_string() }), (None, None) if env => out.push('0'), _ => return None }
        rest = rest.get(end + 1..).unwrap_or("");
    }
    Some(out)
}

const WIDE: [&str; 5] = ["inherit", "initial", "unset", "revert", "revert-layer"];
pub fn is_wide(v: &str) -> bool { WIDE.iter().any(|w| v.eq_ignore_ascii_case(w)) }
fn valid(k: &str, v: &str) -> bool {
    if is_wide(v) || has_var(v) { return true; }
    let c = Ctx::default();
    match k {
        "display" => parse_display(v).is_some(),
        "color" | "background-color" | "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" | "outline-color" => v == "auto" || parse_color(v, Color::BLACK).is_some(),
        "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" | "top" | "right" | "bottom" | "left" => v == "none" || v == "content" || parse_len(v, &c).is_some(),
        "position" => matches!(v.to_ascii_lowercase().as_str(), "static" | "relative" | "absolute" | "fixed" | "sticky" | "-webkit-sticky"),
        "font-size" => parse_font_size(v, &c, 16.0).is_some(),
        "background-image" => v == "none" || split_top(v, b',').iter().any(|l| parse_image(l, Color::BLACK, &c).is_some()) || v.contains("image-set(") || v.contains("conic-gradient("),
        _ => true,
    }
}
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
fn four<'a>(v: &'a str) -> Option<[&'a str; 4]> { let w = words(v); Some(match w.len() { 1 => [w[0]; 4], 2 => [w[0], w[1], w[0], w[1]], 3 => [w[0], w[1], w[2], w[1]], 4 => [w[0], w[1], w[2], w[3]], _ => return None }) }
fn is_border_style(w: &str) -> bool { parse_border_style(w).is_some() }
fn is_width(w: &str) -> bool { matches!(w, "thin" | "medium" | "thick") || matches!(parse_len(w, &Ctx::default()), Some(Length::Px(_))) }

/// Expands shorthands into longhands; unknown names pass through.
pub fn expand(n: &str, v: &str, out: &mut dyn FnMut(&str, &str)) {
    let lv = v.to_ascii_lowercase(); let wide = is_wide(v);
    macro_rules! all { ($($k:expr),*) => {{ $( out($k, v); )* return; }} }
    match n {
        "margin" | "padding" | "border-width" | "border-style" | "border-color" | "inset" => {
            let Some(f) = four(v) else { return };
            for i in 0..4 { let k = match n { "inset" => SIDES[i].to_string(), "margin" | "padding" => format!("{n}-{}", SIDES[i]), _ => format!("border-{}-{}", SIDES[i], &n[7..]) }; out(&k, f[i]) }
        }
        "margin-inline" | "padding-inline" | "margin-block" | "padding-block" | "inset-inline" | "inset-block" => {
            let w = words(v); if w.is_empty() { return; } let (a, b) = (w[0], *w.get(1).unwrap_or(&w[0]));
            let (base, ax) = n.rsplit_once('-').unwrap(); let (s, e) = if ax == "inline" { ("left", "right") } else { ("top", "bottom") };
            if base == "inset" { out(s, a); out(e, b) } else { out(&format!("{base}-{s}"), a); out(&format!("{base}-{e}"), b) }
        }
        "margin-inline-start" => all!("margin-left"), "margin-inline-end" => all!("margin-right"), "margin-block-start" => all!("margin-top"), "margin-block-end" => all!("margin-bottom"),
        "padding-inline-start" => all!("padding-left"), "padding-inline-end" => all!("padding-right"), "padding-block-start" => all!("padding-top"), "padding-block-end" => all!("padding-bottom"),
        "inset-inline-start" => all!("left"), "inset-inline-end" => all!("right"), "inset-block-start" => all!("top"), "inset-block-end" => all!("bottom"),
        "inline-size" => all!("width"), "block-size" => all!("height"), "min-inline-size" => all!("min-width"), "max-inline-size" => all!("max-width"), "min-block-size" => all!("min-height"), "max-block-size" => all!("max-height"),
        "border-inline-start" => expand("border-left", v, out), "border-inline-end" => expand("border-right", v, out), "border-block-start" => expand("border-top", v, out), "border-block-end" => expand("border-bottom", v, out),
        "border-inline" => { expand("border-left", v, out); expand("border-right", v, out) } "border-block" => { expand("border-top", v, out); expand("border-bottom", v, out) }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" | "outline" => {
            let (mut w, mut s, mut c) = ("medium", "none", "currentcolor");
            if wide { w = v; s = v; c = v } else { for x in words(v) { let l = x.to_ascii_lowercase(); if is_border_style(&l) { s = x } else if n == "outline" && l == "auto" { s = "solid" } else if is_width(&l) { w = x } else if parse_color(x, Color::BLACK).is_some() { c = x } else { return } } }
            let names: Vec<String> = if n == "border" { SIDES.iter().map(|s| format!("border-{s}")).collect() } else { vec![n.to_string()] };
            for k in names { out(&format!("{k}-width"), w); out(&format!("{k}-style"), s); out(&format!("{k}-color"), c) }
        }
        "border-radius" => {
            let first = split_top(v, b'/')[0]; let Some(f) = four(first).map(|f| { let n = words(first).len(); if n == 3 { [f[0], f[1], f[2], f[1]] } else { f } }) else { return };
            for (k, x) in ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"].iter().zip(f) { out(k, x) }
        }
        "-webkit-border-radius" => expand("border-radius", v, out),
        "overflow" => { let w = words(v); if w.is_empty() { return; } out("overflow-x", w[0]); out("overflow-y", w.get(1).unwrap_or(&w[0])) }
        "gap" | "grid-gap" => { let w = words(v); if w.is_empty() { return; } out("row-gap", w[0]); out("column-gap", w.get(1).unwrap_or(&w[0])) }
        "grid-row-gap" => all!("row-gap"), "grid-column-gap" => all!("column-gap"),
        "place-items" | "place-content" | "place-self" => { let w = words(v); if w.is_empty() { return; } let k = &n[6..]; out(&format!("align-{k}"), w[0]); out(&format!("justify-{k}"), w.get(1).unwrap_or(&w[0])) }
        "flex-flow" => { if wide { all!("flex-direction", "flex-wrap") } for w in words(&lv) { if w.contains("wrap") { out("flex-wrap", w) } else { out("flex-direction", w) } } }
        "flex" => {
            if wide { all!("flex-grow", "flex-shrink", "flex-basis") }
            let (mut g, mut s, mut b) = (None, None, None);
            match lv.as_str() { "none" => { g = Some("0"); s = Some("0"); b = Some("auto") } "auto" => { g = Some("1"); b = Some("auto") }
                _ => for w in words(v) { if w.parse::<f32>().is_ok() { if g.is_none() { g = Some(w) } else if s.is_none() { s = Some(w) } else { b = Some("0px") } } else { b = Some(w) } } }
            let basis = b.unwrap_or("0%"); out("flex-grow", g.unwrap_or("1")); out("flex-shrink", s.unwrap_or("1")); out("flex-basis", basis)
        }
        "grid-row" | "grid-column" => { let p = split_top(v, b'/'); let named = p[0].parse::<i32>().is_err() && !p[0].starts_with("span") && p[0] != "auto"; out(&format!("{n}-start"), p[0]); out(&format!("{n}-end"), p.get(1).copied().unwrap_or(if named { p[0] } else { "auto" })) }
        "grid-area" => {
            let p = split_top(v, b'/'); let named = |x: &str| x.parse::<i32>().is_err() && !x.starts_with("span") && x != "auto";
            let g = |i: usize, f: usize| p.get(i).copied().unwrap_or_else(|| { let b = p.get(f).copied().unwrap_or(p[0]); if named(b) { b } else { "auto" } });
            out("grid-row-start", p[0]); out("grid-column-start", g(1, 0)); out("grid-row-end", g(2, 0)); out("grid-column-end", g(3, 1))
        }
        "grid-template" | "grid" => {
            if wide || lv == "none" { all!("grid-template-rows", "grid-template-columns", "grid-template-areas") }
            let p = split_top(v, b'/');
            if p[0].contains('"') || p[0].contains('\'') {
                let (mut areas, mut rows, mut pending) = (String::new(), String::new(), false);
                for w in words(p[0]) { if w.starts_with(['"', '\'']) { if pending { rows.push_str(" auto") } areas.push_str(w); areas.push(' '); pending = true } else if !w.starts_with('[') { rows.push(' '); rows.push_str(w); pending = false } }
                if pending { rows.push_str(" auto") }
                out("grid-template-areas", areas.trim()); out("grid-template-rows", rows.trim());
            } else if p[0].starts_with("auto-flow") { out("grid-auto-flow", if p[0].contains("dense") { "row dense" } else { "row" }); let r = p[0].trim_start_matches("auto-flow").trim().trim_start_matches("dense").trim(); if !r.is_empty() { out("grid-auto-rows", r) } }
            else { out("grid-template-rows", p[0]) }
            if let Some(c) = p.get(1) { if let Some(r) = c.strip_prefix("auto-flow") { out("grid-auto-flow", "column"); if !r.trim().is_empty() { out("grid-auto-columns", r.trim()) } } else { out("grid-template-columns", c) } }
        }
        "list-style" => { if wide { all!("list-style-type", "list-style-position") } for w in words(&lv) { if w == "inside" || w == "outside" { out("list-style-position", w) } else if !w.starts_with("url(") { out("list-style-type", w) } } }
        "text-decoration" | "-webkit-text-decoration" => {
            if wide { all!("text-decoration-line") }
            let mut line = String::new(); let mut col = None;
            for w in words(v) { let l = w.to_ascii_lowercase(); if matches!(l.as_str(), "none" | "underline" | "overline" | "line-through") { line.push_str(&l); line.push(' ') } else if parse_color(w, Color::BLACK).is_some() { col = Some(w) } else if matches!(l.as_str(), "solid" | "dotted" | "dashed" | "wavy" | "double") { out("text-decoration-style", &l) } }
            out("text-decoration-line", if line.is_empty() { "none" } else { line.trim() }); out("text-decoration-color", col.unwrap_or("currentcolor"))
        }
        "columns" => for w in words(v) { if w.parse::<u32>().is_ok() { out("column-count", w) } else { out("column-width", w) } },
        "font" => {
            if wide { all!("font-style", "font-weight", "font-size", "line-height", "font-family") }
            let w = words(v); let c = Ctx::default(); let (mut st, mut wt) = ("normal", "normal");
            for (i, x) in w.iter().enumerate() {
                let l = x.to_ascii_lowercase(); let (size, lh) = match split_top(x, b'/')[..] { [a, b] => (a, Some(b)), _ => (*x, None) };
                if matches!(l.as_str(), "italic" | "oblique") { st = x } else if matches!(l.as_str(), "bold" | "bolder" | "lighter") || (l.len() == 3 && l.parse::<u16>().is_ok()) { wt = x }
                else if matches!(l.as_str(), "normal" | "small-caps") || l.contains("condensed") || l.contains("expanded") {}
                else if parse_font_size(size, &c, 16.0).is_some() {
                    let mut j = i + 1; let mut lh = lh;
                    if w.get(j).is_some_and(|x| *x == "/") { lh = w.get(j + 1).copied(); j += 2 } else if let Some(r) = w.get(j).and_then(|x| x.strip_prefix('/')) { lh = Some(r); j += 1 }
                    if j >= w.len() { return; }
                    out("font-style", st); out("font-weight", wt); out("font-size", size); out("line-height", lh.filter(|x| !x.is_empty()).unwrap_or("normal")); out("font-family", &w[j..].join(" ")); return;
                } else { return }
            }
        }
        "mask" | "-webkit-mask" => expand("background", v, &mut |k, x| if k != "background-color" { out(&k.replace("background", "mask"), x) }),
        "-webkit-mask-image" | "-webkit-mask-size" | "-webkit-mask-position" | "-webkit-mask-repeat" => out(&n[8..], v),
        "background" | "-webkit-background" => {
            if wide { all!("background-color", "background-image", "background-position", "background-size", "background-repeat") }
            let c = Ctx::default(); let (mut col, mut img, mut pos, mut size, mut rep) = ("transparent".to_string(), vec![], vec![], vec![], vec![]);
            for l in split_top(v, b',') {
                let (mut i, mut p, mut s, mut r, mut slash) = ("none", vec![], vec![], vec![], false);
                let mut ws: Vec<&str> = vec![]; for (i, x) in split_top(l, b'/').into_iter().enumerate() { if i > 0 { ws.push("/") } ws.extend(words(x)) }
                for w in ws {
                    let k = w.to_ascii_lowercase();
                    if w == "/" { slash = true } else if k == "none" { i = "none" } else if k.contains("gradient(") || k.starts_with("url(") || k.contains("image-set(") { i = w }
                    else if k.contains("repeat") || k == "round" || k == "space" { r.push(k) } else if matches!(k.as_str(), "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box" | "text") {}
                    else if slash && (matches!(k.as_str(), "cover" | "contain" | "auto") || parse_len(&k, &c).is_some()) { s.push(k) }
                    else if matches!(k.as_str(), "left" | "right" | "top" | "bottom" | "center") || parse_len(&k, &c).is_some() { p.push(k) }
                    else if parse_color(w, Color::BLACK).is_some() { col = w.to_string() } else { return }
                }
                img.push(i.to_string()); pos.push(if p.is_empty() { "0% 0%".into() } else { p.join(" ") }); size.push(if s.is_empty() { "auto".into() } else { s.join(" ") }); rep.push(if r.is_empty() { "repeat".into() } else { r.join(" ") });
            }
            out("background-color", &col); out("background-image", &img.join(", ")); out("background-position", &pos.join(", ")); out("background-size", &size.join(", ")); out("background-repeat", &rep.join(", "))
        }
        "background-position-x" | "background-position-y" => {}
        "word-wrap" => all!("overflow-wrap"),
        "-webkit-box-shadow" => all!("box-shadow"), "-webkit-transform" | "-ms-transform" => all!("transform"), "-webkit-box-sizing" | "-moz-box-sizing" => all!("box-sizing"), "-webkit-background-size" => all!("background-size"),
        "-webkit-flex" => expand("flex", v, out), "-webkit-align-items" => all!("align-items"), "-webkit-justify-content" => all!("justify-content"), "-webkit-flex-direction" => all!("flex-direction"), "-webkit-flex-wrap" => all!("flex-wrap"),
        _ => out(n, v),
    }
}

// ---- values ----
#[derive(Clone, Copy, Debug)]
pub struct Ctx { pub fs: f32, pub rfs: f32, pub vw: f32, pub vh: f32, pub lh: f32 }
impl Default for Ctx { fn default() -> Self { Ctx { fs: 16.0, rfs: 16.0, vw: 1280.0, vh: 720.0, lh: 18.0 } } }
fn unit(n: f32, u: &str, c: &Ctx) -> Option<f32> {
    Some(n * match u.to_ascii_lowercase().as_str() {
        "px" => 1.0, "em" => c.fs, "rem" => c.rfs, "ex" | "ch" => c.fs * 0.5, "cap" => c.fs * 0.7, "ic" => c.fs, "lh" => c.lh, "rlh" => c.rfs * 1.15, "pt" => 96.0 / 72.0, "pc" => 16.0, "in" => 96.0, "cm" => 96.0 / 2.54, "mm" => 9.6 / 2.54, "q" => 2.4 / 2.54,
        "vw" | "svw" | "lvw" | "dvw" | "vi" | "cqw" | "cqi" | "svi" | "dvi" | "lvi" => c.vw / 100.0, "vh" | "svh" | "lvh" | "dvh" | "vb" | "cqh" | "cqb" | "svb" | "dvb" | "lvb" => c.vh / 100.0,
        "vmin" | "cqmin" | "dvmin" | "svmin" | "lvmin" => c.vw.min(c.vh) / 100.0, "vmax" | "cqmax" | "dvmax" | "svmax" | "lvmax" => c.vw.max(c.vh) / 100.0, _ => return None })
}
pub fn split_num(s: &str) -> Option<(f32, &str)> {
    let b = s.as_bytes(); let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') { i += 1 }
    let st = i; while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') { i += 1 }
    if i == st { return None; }
    if i < b.len() && (b[i] | 32) == b'e' { let mut j = i + 1; if j < b.len() && (b[j] == b'-' || b[j] == b'+') { j += 1 } if j < b.len() && b[j].is_ascii_digit() { while j < b.len() && b[j].is_ascii_digit() { j += 1 } i = j } }
    Some((s[..i].parse().ok()?, &s[i..]))
}
pub fn parse_len(s: &str, c: &Ctx) -> Option<Length> {
    let s = s.trim();
    if let Some((n, u)) = split_num(s) {
        return match u { "" => if n == 0.0 { Some(Length::ZERO) } else { None }, "%" => Some(Length::Percent(n / 100.0)), u => unit(n, u, c).map(Length::Px) };
    }
    match s.to_ascii_lowercase().as_str() {
        "auto" => Some(Length::Auto), "min-content" | "-webkit-min-content" => Some(Length::MinContent), "max-content" | "-webkit-max-content" | "intrinsic" => Some(Length::MaxContent), "fit-content" | "-webkit-fit-content" | "-moz-fit-content" => Some(Length::FitContent),
        "stretch" | "-webkit-fill-available" | "-moz-available" => Some(Length::Percent(1.0)),
        l if l.starts_with("fit-content(") => Some(Length::FitContent),
        l if l.ends_with(')') => { let mut p = Math { s: l, i: 0, c }; let v = p.atom()?; p.ws(); if p.i < l.len() || v.num { return None; } Some(if v.pct == 0.0 { Length::Px(v.px) } else if v.px == 0.0 { Length::Percent(v.pct) } else { Length::Calc { px: v.px, pct: v.pct } }) }
        _ => None,
    }
}
pub fn parse_number(s: &str) -> Option<f32> {
    let s = s.trim();
    if let Some((n, u)) = split_num(s) { return match u { "" => Some(n), "%" => Some(n / 100.0), _ => None }; }
    if !s.ends_with(')') { return None; }
    let l = s.to_ascii_lowercase(); let c = Ctx::default(); let v = Math { s: &l, i: 0, c: &c }.atom()?; if v.num { Some(v.px) } else if v.px == 0.0 { Some(v.pct) } else { None }
}
#[derive(Clone, Copy)] struct V { px: f32, pct: f32, num: bool }
struct Math<'a> { s: &'a str, i: usize, c: &'a Ctx }
impl Math<'_> {
    fn ws(&mut self) { while self.s.as_bytes().get(self.i).is_some_and(|c| c.is_ascii_whitespace()) { self.i += 1 } }
    fn eat(&mut self, c: u8) -> bool { self.ws(); if self.s.as_bytes().get(self.i) == Some(&c) { self.i += 1; true } else { false } }
    fn sum(&mut self) -> Option<V> {
        let mut a = self.product()?;
        loop { let k = if self.eat(b'+') { 1.0 } else if self.eat(b'-') { -1.0 } else { return Some(a) }; let b = self.product()?; if a.num != b.num { return None; } a.px += k * b.px; a.pct += k * b.pct }
    }
    fn product(&mut self) -> Option<V> {
        let mut a = self.atom()?;
        loop {
            if self.eat(b'*') { let b = self.atom()?; a = if b.num { V { px: a.px * b.px, pct: a.pct * b.px, num: a.num } } else if a.num { V { px: b.px * a.px, pct: b.pct * a.px, num: false } } else { return None } }
            else if self.eat(b'/') { let b = self.atom()?; if b.num { a.px /= b.px; a.pct /= b.px } else if b.px != 0.0 { a = V { px: a.px / b.px, pct: 0.0, num: true } } else { return None } }
            else { return Some(a) }
        }
    }
    fn atom(&mut self) -> Option<V> {
        self.ws(); if self.i >= self.s.len() { return None; }
        if self.eat(b'(') { let v = self.sum()?; return if self.eat(b')') { Some(v) } else { None }; }
        if let Some((n, rest)) = split_num(&self.s[self.i..]) {
            self.i = self.s.len() - rest.len(); let e = rest.find(|c: char| !(c.is_ascii_alphabetic() || c == '%')).unwrap_or(rest.len()); let u = &rest[..e]; self.i += e;
            return Some(match u { "" => V { px: n, pct: 0.0, num: true }, "%" => V { px: 0.0, pct: n / 100.0, num: false }, "deg" => V { px: n, pct: 0.0, num: true }, u => V { px: unit(n, u, self.c)?, pct: 0.0, num: false } });
        }
        let r = &self.s[self.i..]; let e = r.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(r.len()); let f = &r[..e]; self.i += e;
        match f { "pi" => return Some(V { px: std::f32::consts::PI, pct: 0.0, num: true }), "infinity" => return Some(V { px: 1e7, pct: 0.0, num: true }), "-infinity" => return Some(V { px: -1e7, pct: 0.0, num: true }), _ => {} }
        if !self.eat(b'(') { return None; }
        let mut args = vec![]; 
        if f == "round" { for k in ["nearest", "up", "down", "to-zero"] { self.ws(); if self.s[self.i..].starts_with(k) { self.i += k.len(); self.eat(b','); } } }
        loop { self.ws(); if f == "clamp" && self.s[self.i..].starts_with("none") { self.i += 4; args.push(V { px: if args.is_empty() { -1e7 } else { 1e7 }, pct: 0.0, num: false }) } else { args.push(self.sum()?) } if self.eat(b',') { continue; } if self.eat(b')') { break; } return None; }
        // percentages inside min()/max() are compared against the viewport width
        let w = self.c.vw; let val = |v: &V| v.px + v.pct * w;
        let by = |v: Vec<V>, max: bool| v.into_iter().reduce(|a, b| if (val(&a) > val(&b)) == max { a } else { b });
        match f { "calc" | "-webkit-calc" | "-moz-calc" => args.pop(), "min" => by(args, false), "max" => by(args, true),
            "clamp" if args.len() == 3 => by(vec![args[0], by(vec![args[1], args[2]], false)?], true),
            "round" => { let a = args[0]; let b = args.get(1).map_or(1.0, |b| b.px); Some(V { px: if b == 0.0 { a.px } else { (a.px / b).round() * b }, ..a }) }
            "abs" => Some(V { px: args[0].px.abs(), pct: args[0].pct.abs(), num: args[0].num }), "sign" => Some(V { px: val(&args[0]).signum(), pct: 0.0, num: true }),
            "sqrt" => Some(V { px: args[0].px.sqrt(), ..args[0] }), "pow" if args.len() == 2 => Some(V { px: args[0].px.powf(args[1].px), pct: 0.0, num: true }), "sin" => Some(V { px: args[0].px.sin(), pct: 0.0, num: true }), "cos" => Some(V { px: args[0].px.cos(), pct: 0.0, num: true }),
            "mod" | "rem" if args.len() == 2 && args[1].px != 0.0 => Some(V { px: args[0].px % args[1].px, ..args[0] }), _ => None }
    }
}
pub fn parse_font_size(s: &str, c: &Ctx, parent: f32) -> Option<f32> {
    Some(match s.trim().to_ascii_lowercase().as_str() { "xx-small" => 9.0, "x-small" => 10.0, "small" => 13.0, "medium" => 16.0, "large" => 18.0, "x-large" => 24.0, "xx-large" => 32.0, "xxx-large" => 48.0, "smaller" => parent / 1.2, "larger" => parent * 1.2,
        l => match parse_len(l, c)? { Length::Auto => return None, x => x.resolve(parent)?.max(0.0) } })
}
pub fn parse_border_style(s: &str) -> Option<BorderStyle> { use BorderStyle::*; Some(match s { "none" => None, "hidden" => Hidden, "solid" => Solid, "dashed" => Dashed, "dotted" => Dotted, "double" => Double, "groove" => Groove, "ridge" => Ridge, "inset" => Inset, "outset" => Outset, _ => return Option::None }) }
pub fn parse_display(s: &str) -> Option<Display> {
    use Display::*;
    Some(match s.to_ascii_lowercase().as_str() { "none" => None, "inline" | "ruby" | "inline flow" => Inline, "block" | "block flow" => Block, "inline-block" | "inline flow-root" => InlineBlock, "flex" | "block flex" | "-webkit-flex" => Flex, "inline-flex" | "inline flex" => InlineFlex, "grid" | "block grid" => Grid, "inline-grid" | "inline grid" => InlineGrid,
        "table" => Table, "inline-table" => InlineTable, "table-row" => TableRow, "table-row-group" | "table-header-group" | "table-footer-group" => TableRowGroup, "table-cell" => TableCell, "table-caption" => TableCaption, "table-column" | "table-column-group" => TableColumn,
        "list-item" => ListItem, "flow-root" | "block flow-root" => FlowRoot, "contents" => Contents, "-webkit-box" => Block, "-webkit-inline-box" => InlineBlock, _ => return Option::None })
}
pub fn parse_color(s: &str, cur: Color) -> Option<Color> {
    let s = s.trim(); if s.is_empty() { return None; }
    if let Some(h) = s.strip_prefix('#') { let (r, g, b, a) = cssparser::color::parse_hash_color(h.as_bytes()).ok()?; return Some(Color { r, g, b, a }); }
    let l = s.to_ascii_lowercase();
    match l.as_str() { "transparent" => return Some(Color::TRANSPARENT), "currentcolor" => return Some(cur), "canvas" | "field" | "highlighttext" => return Some(Color::WHITE), "canvastext" | "fieldtext" | "buttontext" | "text" => return Some(Color::BLACK),
        "buttonface" => return Some(Color { r: 239, g: 239, b: 239, a: 1.0 }), "linktext" => return Some(Color { r: 0, g: 0, b: 238, a: 1.0 }), "graytext" => return Some(Color { r: 128, g: 128, b: 128, a: 1.0 }), "highlight" | "accentcolor" => return Some(Color { r: 0, g: 117, b: 255, a: 1.0 }), "buttonborder" => return Some(Color { r: 118, g: 118, b: 118, a: 1.0 }), _ => {} }
    let Some(p) = l.find('(') else { return cssparser::color::parse_named_color(&l).ok().map(|(r, g, b)| Color { r, g, b, a: 1.0 }) };
    let f = &l[..p]; let inner = l[p + 1..].strip_suffix(')')?;
    if f == "light-dark" { return parse_color(split_top(inner, b',')[0], cur); }
    if f == "color-mix" {
        let a = split_top(inner, b','); if a.len() != 3 { return None; }
        let part = |x: &str| { let w = words(x); let mut pct = None; let mut c = None; for t in w { if let Some(n) = t.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()) { pct = Some(n / 100.0) } else { c = parse_color(t, cur) } } c.map(|c| (c, pct)) };
        let ((c1, p1), (c2, p2)) = (part(a[1])?, part(a[2])?);
        let (p1, p2) = match (p1, p2) { (Some(a), Some(b)) => (a, b), (Some(a), None) => (a, 1.0 - a), (None, Some(b)) => (1.0 - b, b), _ => (0.5, 0.5) };
        let t = p1 + p2; if t <= 0.0 { return None; } let (q1, q2) = (p1 / t, p2 / t); let al = c1.a * q1 + c2.a * q2; let mul = t.min(1.0);
        let m = |x: u8, y: u8| if al <= 0.0 { 0 } else { ((x as f32 * c1.a * q1 + y as f32 * c2.a * q2) / al).round() as u8 };
        return Some(Color { r: m(c1.r, c2.r), g: m(c1.g, c2.g), b: m(c1.b, c2.b), a: al * mul });
    }
    let spaced = inner.replace(',', " ").replace('/', " / "); let mut w = words(&spaced); let mut space = "";
    if w.first() == Some(&"from") { return None; }
    if f == "color" { space = w.first()?; let sp = space; w.remove(0); space = sp }
    let mut alpha = 1.0;
    if let Some(i) = w.iter().position(|x| *x == "/") { alpha = if w.get(i + 1)? == &"none" { 0.0 } else { parse_number(w[i + 1])? }; w.truncate(i) } else if w.len() == 4 { alpha = parse_number(w[3])?; w.truncate(3) }
    if w.len() != 3 { return None; }
    let alpha = alpha.clamp(0.0, 1.0);
    let n = |i: usize, full: f32| -> Option<f32> { let x = w[i]; if x == "none" { return Some(0.0); } if let Some(p) = x.strip_suffix('%') { return p.parse::<f32>().ok().map(|p| p / 100.0 * full); } parse_number(x) };
    let hue = |i: usize| -> Option<f32> { let x = w[i]; if x == "none" { return Some(0.0); } parse_angle(x).or_else(|| parse_number(x)) };
    let mk = |r: f32, g: f32, b: f32| Some(Color { r: (r * 255.0).round().clamp(0.0, 255.0) as u8, g: (g * 255.0).round().clamp(0.0, 255.0) as u8, b: (b * 255.0).round().clamp(0.0, 255.0) as u8, a: alpha });
    let hsl = |h: f32, s: f32, l: f32| { let f = |n: f32| { let k = (n + h / 30.0).rem_euclid(12.0); l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0) }; (f(0.0), f(8.0), f(4.0)) };
    let gam = |x: f32| if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    let oklab = |l: f32, a: f32, b: f32| { let l1 = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3); let m = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3); let s = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        mk(gam(4.076_741_7 * l1 - 3.307_711_6 * m + 0.230_969_94 * s), gam(-1.268_438 * l1 + 2.609_757_4 * m - 0.341_319_4 * s), gam(-0.004_196_086 * l1 - 0.703_418_6 * m + 1.707_614_7 * s)) };
    let lab = |l: f32, a: f32, b: f32| { let fy = (l + 16.0) / 116.0; let g = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { 3.0 * (6.0f32 / 29.0).powi(2) * (t - 4.0 / 29.0) }; let (x, y, z) = (0.96422 * g(fy + a / 500.0), g(fy), 0.82521 * g(fy - b / 200.0));
        mk(gam(3.1338561 * x - 1.6168667 * y - 0.4906146 * z), gam(-0.9787684 * x + 1.9161415 * y + 0.033454 * z), gam(0.0719453 * x - 0.2289914 * y + 1.4052427 * z)) };
    match f {
        "rgb" | "rgba" => mk(n(0, 255.0)? / 255.0, n(1, 255.0)? / 255.0, n(2, 255.0)? / 255.0),
        "hsl" | "hsla" => { let g = |i| n(i, 100.0).map(|x| (x / 100.0).clamp(0.0, 1.0)); let (r, gg, b) = hsl(hue(0)?, g(1)?, g(2)?); mk(r, gg, b) }
        "hwb" => { let (h, mut wh, mut bl) = (hue(0)?, n(1, 100.0)? / 100.0, n(2, 100.0)? / 100.0); let t = wh + bl; if t > 1.0 { wh /= t; bl /= t } let (r, g, b) = hsl(h, 1.0, 0.5); let k = |x: f32| x * (1.0 - wh - bl) + wh; mk(k(r), k(g), k(b)) }
        "oklab" => oklab(n(0, 1.0)?, n(1, 0.4)?, n(2, 0.4)?), "oklch" => { let (l, c, h) = (n(0, 1.0)?, n(1, 0.4)?, hue(2)?.to_radians()); oklab(l, c * h.cos(), c * h.sin()) }
        "lab" => lab(n(0, 100.0)?, n(1, 125.0)?, n(2, 125.0)?), "lch" => { let (l, c, h) = (n(0, 100.0)?, n(1, 150.0)?, hue(2)?.to_radians()); lab(l, c * h.cos(), c * h.sin()) }
        "color" => { let (r, g, b) = (n(0, 1.0)?, n(1, 1.0)?, n(2, 1.0)?); if space == "srgb-linear" { mk(gam(r), gam(g), gam(b)) } else { mk(r, g, b) } }
        _ => None,
    }
}
pub fn parse_angle(s: &str) -> Option<f32> { let (n, u) = split_num(s.trim())?; Some(match u { "deg" => n, "rad" => n.to_degrees(), "grad" => n * 0.9, "turn" => n * 360.0, "" if n == 0.0 => 0.0, _ => return None }) }
pub fn parse_image(s: &str, cur: Color, c: &Ctx) -> Option<BgImage> {
    let s = s.trim(); let l = s.to_ascii_lowercase();
    if l.starts_with("url(") { return Some(BgImage::Url(s[4..].strip_suffix(')')?.trim().trim_matches(['"', '\'']).to_string())); }
    let p = l.find("gradient(")?; let args = split_top(s[p + 9..].strip_suffix(')')?, b','); let kind = &l[..p]; let repeating = kind.contains("repeating"); let legacy = kind.starts_with("-webkit") || kind.starts_with("-moz");
    let mut first = 0; let mut angle = 180.0; let mut circle = false; let a0 = args[0].to_ascii_lowercase();
    if kind.contains("linear") {
        let dir = |t: &str| { let (tp, r, b, le) = (t.contains("top"), t.contains("right"), t.contains("bottom"), t.contains("left")); Some(match (tp, r, b, le) { (true, true, ..) => 45.0, (_, true, true, _) => 135.0, (_, _, true, true) => 225.0, (true, _, _, true) => 315.0, (true, ..) => 0.0, (_, true, ..) => 90.0, (_, _, true, _) => 180.0, (_, _, _, true) => 270.0, _ => return None }) };
        if let Some(a) = parse_angle(&a0) { angle = if legacy { 90.0 - a } else { a }; first = 1 } else if let Some(t) = a0.strip_prefix("to ") { angle = dir(t)?; first = 1 } else if legacy && parse_color(words(&a0)[0], cur).is_none() { angle = dir(&a0)? + 180.0; first = 1 } else if a0.starts_with("in ") { first = 1 }
    } else if kind.contains("radial") { if words(args[0]).first().and_then(|w| parse_color(w, cur)).is_none() { circle = a0.contains("circle"); first = 1 } } else { return None }
    let mut stops = vec![];
    for a in &args[first..] {
        let mut col = None; let mut pos = vec![];
        for w in words(a) { if let Some(x) = parse_color(w, cur) { col = Some(x) } else if let Some(x) = parse_len(w, c) { pos.push(x) } else { return None } }
        let Some(col) = col else { continue }; stops.push(ColorStop { color: col, pos: pos.first().copied() }); if pos.len() > 1 { stops.push(ColorStop { color: col, pos: Some(pos[1]) }) }
    }
    if stops.is_empty() { return None; }
    Some(if kind.contains("linear") { BgImage::Linear { angle, stops, repeating } } else { BgImage::Radial { circle, stops, repeating } })
}
pub fn parse_shadows(s: &str, cur: Color, c: &Ctx) -> Vec<Shadow> {
    if s.eq_ignore_ascii_case("none") { return vec![]; }
    split_top(s, b',').iter().filter_map(|x| {
        let mut n = vec![]; let mut color = cur; let mut inset = false;
        for w in words(x) { if w.eq_ignore_ascii_case("inset") { inset = true } else if let Some(Length::Px(v)) = parse_len(w, c) { n.push(v) } else { color = parse_color(w, cur)? } }
        if n.len() < 2 { return None; }
        Some(Shadow { x: n[0], y: n[1], blur: n.get(2).copied().unwrap_or(0.0).max(0.0), spread: n.get(3).copied().unwrap_or(0.0), color, inset })
    }).collect()
}
/// 2D part of a transform list; `w`,`h` = border box size.
pub fn parse_transform(s: &str, c: &Ctx, w: f32, h: f32) -> Option<[f32; 6]> {
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]; let l = s.trim().to_ascii_lowercase(); if l == "none" || l.is_empty() { return None; }
    let mut r = l.as_str();
    while let Some(p) = r.find('(') {
        let f = r[..p].trim(); let e = find_top(r, p + 1, b")")?; let a = split_top(&r[p + 1..e], b',');
        let len = |i: usize, b: f32| a.get(i).map_or(Some(0.0), |x| parse_len(x, c)?.resolve(b)); let num = |i: usize| a.get(i).and_then(|x| parse_number(x)); let ang = |i: usize| a.get(i).map_or(Some(0.0), |x| parse_angle(x)).map(|x: f32| x.to_radians());
        let n = match f {
            "translate" | "translate3d" => [1.0, 0.0, 0.0, 1.0, len(0, w)?, len(1, h)?], "translatex" => [1.0, 0.0, 0.0, 1.0, len(0, w)?, 0.0], "translatey" => [1.0, 0.0, 0.0, 1.0, 0.0, len(0, h)?],
            "scale" | "scale3d" => { let x = num(0)?; [x, 0.0, 0.0, num(1).unwrap_or(x), 0.0, 0.0] } "scalex" => [num(0)?, 0.0, 0.0, 1.0, 0.0, 0.0], "scaley" => [1.0, 0.0, 0.0, num(0)?, 0.0, 0.0],
            "rotate" | "rotatez" => { let (s, k) = ang(0)?.sin_cos(); [k, s, -s, k, 0.0, 0.0] } "skew" => [1.0, ang(1)?.tan(), ang(0)?.tan(), 1.0, 0.0, 0.0], "skewx" => [1.0, 0.0, ang(0)?.tan(), 1.0, 0.0, 0.0], "skewy" => [1.0, ang(0)?.tan(), 0.0, 1.0, 0.0, 0.0],
            "matrix" => [num(0)?, num(1)?, num(2)?, num(3)?, num(4)?, num(5)?], "matrix3d" => [num(0)?, num(1)?, num(4)?, num(5)?, num(12)?, num(13)?], _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        m = [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];
        r = &r[e + 1..];
    }
    Some(m)
}

/// Property names @supports answers yes to.
fn known(k: &str) -> bool {
    const FAMILIES: [&str; 30] = ["align-", "justify-", "background", "border", "margin", "padding", "grid", "flex", "font", "text-", "list-style", "overflow", "outline", "inset", "transition", "animation", "transform", "min-", "max-", "scroll-", "mask", "column", "place-", "word-", "white-space", "place", "object-", "overscroll-", "container", "-webkit-"];
    const NAMES: [&str; 50] = ["display", "position", "float", "clear", "visibility", "opacity", "z-index", "color", "width", "height", "top", "right", "bottom", "left", "gap", "row-gap", "content", "cursor", "direction", "aspect-ratio", "box-shadow", "box-sizing", "vertical-align", "line-height", "letter-spacing", "pointer-events", "user-select", "filter", "backdrop-filter", "clip-path", "will-change", "contain", "isolation", "mix-blend-mode", "resize", "appearance", "accent-color", "caret-color", "color-scheme", "order", "translate", "rotate", "scale", "perspective", "hyphens", "table-layout", "tab-size", "inline-size", "block-size", "touch-action"];
    NAMES.contains(&k) || FAMILIES.iter().any(|f| k.starts_with(f))
}
