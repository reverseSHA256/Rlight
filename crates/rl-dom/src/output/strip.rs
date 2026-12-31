use super::*;

/// Removes parts of the page. Modes: `clutter`, `css`, `js`, `invisible`, `shell`, `ui` (images, media, svg and css).
/// Unknown modes are ignored; callers check them.
pub fn strip(doc: &mut Document, modes: &[String]) { strip_in(doc, DOC, modes) }
pub const MODES: [&str; 6] = ["js", "css", "ui", "invisible", "shell", "clutter"];
/// The same for what is below `root`; the rest of the page stays as it is.
pub fn strip_in(doc: &mut Document, root: NodeId, modes: &[String]) {
    let has = |m: &str| modes.iter().any(|x| x.split(',').any(|x| x.trim().eq_ignore_ascii_case(m)));
    let (js, ui, invisible, shell, clutter) = (has("js"), has("ui"), has("invisible"), has("shell"), has("clutter"));
    let css = has("css") || ui;
    if invisible || clutter { visible::keep_visible(doc, root) }
    if js || css || ui || invisible || shell {
        let mut tops = vec![root]; // the shadow trees below it, too
        while let Some(root) = tops.pop() {
            strip_attrs(doc, root, css, js); let s = flat::shadow_of(doc, root); if s != NIL { tops.push(s) }
            let mut cur = doc.next_in(root, root);
            while cur != NIL {
                let remove = match &doc.node(cur).data {
                    NodeData::Comment(_) => invisible,
                    NodeData::Text(_) => invisible && doc.tag(doc.node(cur).parent) == "details" && closed(doc, cur),
                    NodeData::Element { name, .. } => {
                        let tag = &*name.local;
                        (js && is_js(doc, cur, tag)) || (css && is_css(doc, cur, tag)) || (ui && matches!(tag, "img" | "picture" | "video" | "audio" | "svg" | "canvas" | "map" | "object" | "embed" | "iframe"))
                            || (invisible && !matches!(tag, "html" | "body") && (matches!(tag, "template") || is_hidden(doc, cur) || closed(doc, cur) || (tag == "input" && doc.attr(cur, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")))))
                            || (shell && is_shell(doc, cur, tag))
                    }
                    _ => false,
                };
                if remove { let next = doc.next_skip(cur, root); doc.detach(cur); cur = next; continue; }
                strip_attrs(doc, cur, css, js);
                let s = flat::shadow_of(doc, cur); if s != NIL { tops.push(s) }
                cur = doc.next_in(cur, root);
            }
        }
    }
    if clutter { strip_clutter(doc, if root == DOC { body_or_doc(doc) } else { root }) }
}
/// Shown only after a click or a search: what stands in a closed `<details>`, and `hidden=until-found`
fn closed(doc: &Document, n: NodeId) -> bool {
    let shut = |d| doc.tag(d) == "details" && doc.attr(d, "open").is_none(); let summary = |d: NodeId| doc.children(d).find(|c| doc.tag(*c) == "summary");
    let up = doc.node(n).parent; doc.attr(n, "hidden").is_some() || (up != NIL && shut(up) && summary(up) != Some(n))
}
fn strip_attrs(doc: &mut Document, n: NodeId, css: bool, js: bool) {
    if css && doc.attr(n, "style").is_some() { doc.remove_attr(n, "style") }
    if js && doc.attrs(n).iter().any(|a| on_attr(&a.name.local)) {
        doc.version += 1;
        if let NodeData::Element { attrs, .. } = &mut doc.node_mut(n).data { attrs.retain(|a| !on_attr(&a.name.local)) }
    }
}
fn on_attr(n: &str) -> bool { n.len() > 3 && n.starts_with("on") && n.bytes().all(|b| b.is_ascii_lowercase()) }
fn rel(doc: &Document, id: NodeId, r: &str) -> bool { doc.attr(id, "rel").is_some_and(|v| v.split_ascii_whitespace().any(|w| w.eq_ignore_ascii_case(r))) }
fn is_js(doc: &Document, id: NodeId, tag: &str) -> bool {
    match tag { "script" => !doc.attr(id, "type").is_some_and(|t| t.trim().eq_ignore_ascii_case("application/ld+json")), "noscript" => true, "link" => rel(doc, id, "modulepreload") || (rel(doc, id, "preload") && doc.attr(id, "as") == Some("script")), _ => false }
}
fn is_css(doc: &Document, id: NodeId, tag: &str) -> bool {
    tag == "style" || (tag == "link" && (rel(doc, id, "stylesheet") || (rel(doc, id, "preload") && doc.attr(id, "as") == Some("style"))))
}
pub(super) fn is_shell(doc: &Document, id: NodeId, tag: &str) -> bool {
    match doc.attr(id, "role") { Some("navigation" | "banner" | "contentinfo" | "complementary" | "search" | "dialog" | "alertdialog") => return true, Some("main" | "article") => return false, _ => {} }
    match tag {
        "nav" | "aside" | "dialog" => true,
        "header" | "footer" => { // a header or footer of an article is content
            let mut p = doc.node(id).parent;
            while p != NIL { if matches!(doc.tag(p), "article" | "main") { return false; } p = doc.node(p).parent; }
            true
        }
        _ => false,
    }
}
const BAD: &[&str] = &["sidebar", "comment", "share", "social", "related", "promo", "advert", "sponsor", "cookie", "newsletter", "breadcrumb", "pagination", "popup", "modal", "subscribe", "footer", "navbar", "menu", "banner", "widget", "disqus"];
fn unlikely(doc: &Document, id: NodeId) -> bool {
    doc.attrs(id).iter().any(|a| matches!(&*a.name.local, "class" | "id") && a.value.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| { w.len() > 3 && w.len() < 24 && { let w = w.to_ascii_lowercase(); BAD.iter().any(|b| w.starts_with(b)) } }))
}
#[derive(Clone, Copy, Default)]
struct S { text: u32, link: u32, score: f32 }

fn strip_clutter(doc: &mut Document, body: NodeId) {
    let mut s = vec![S::default(); doc.nodes.len()];
    let mut order = Vec::with_capacity(doc.nodes.len());
    let mut cur = body;
    while cur != NIL { // document order without unrendered parts
        order.push(cur);
        cur = if doc.is_element(cur) && (is_unrendered(doc.tag(cur)) || is_hidden(doc, cur)) { doc.next_skip(cur, body) } else { doc.next_in(cur, body) };
    }
    for &n in order.iter().rev() { // children before parents
        let tag = doc.tag(n);
        let me = match &doc.node(n).data {
            NodeData::Text(t) => { let c = t.split_ascii_whitespace().map(|w| w.len() as u32 + 1).sum(); S { text: c, link: 0, score: 0.0 } }
            _ => { let mut m = s[n as usize]; if tag == "a" { m.link = m.text } m }
        };
        s[n as usize] = me;
        if n == body { break; }
        let p = doc.node(n).parent;
        s[p as usize].text += me.text; s[p as usize].link += me.link;
        if matches!(tag, "p" | "pre" | "blockquote" | "td" | "li" | "dd") && me.text >= 25 && me.link * 2 < me.text {
            let pts = if tag == "li" || tag == "td" { 0.5 } else { 1.0 } * (1.0 + (me.text as f32 / 100.0).min(4.0));
            s[p as usize].score += pts;
            let g = doc.node(p).parent;
            if p != body && g != NIL { s[g as usize].score += pts / 2.0 }
        }
    }
    let total = s[body as usize].text;
    if total == 0 { return; }
    // 1. an explicit main element, or the only article  2. scoring  3. only drop the page shell
    let pick = |f: &dyn Fn(NodeId) -> bool| { let mut it = order.iter().copied().filter(|&n| f(n) && s[n as usize].text > 0); match (it.next(), it.next()) { (Some(n), None) => Some(n), _ => None } };
    let big = |n: &NodeId| { let t = s[*n as usize].text; t >= 200 || t * 4 >= total };
    let mut best = pick(&|n| doc.tag(n) == "article").filter(|n| s[*n as usize].text * 2 >= total)
        .or_else(|| pick(&|n| doc.tag(n) == "main" || doc.attr(n, "role") == Some("main")).filter(big))
        .or_else(|| pick(&|n| doc.tag(n) == "article").filter(big));
    if best.is_none() {
        let mut top = 3.0;
        for &n in &order {
            let v = s[n as usize];
            if v.score <= 0.0 || v.text == 0 { continue; }
            let mut sc = v.score * (1.0 - v.link as f32 / v.text as f32);
            if unlikely(doc, n) || is_shell(doc, n, doc.tag(n)) { sc *= 0.3 }
            if sc > top { top = sc; best = Some(n) }
        }
        best = best.filter(|&n| n != body && big(&n));
    }
    if let Some(b) = best {
        // keep the path to the main content, its h1, and siblings that also look like content
        let limit = (s[b as usize].score * 0.2).max(2.0);
        let mut cur = b;
        while cur != body {
            let p = doc.node(cur).parent;
            let sibs: Vec<NodeId> = doc.children(p).filter(|&c| c != cur).collect();
            for c in sibs {
                let (v, tag) = (s[c as usize], doc.tag(c));
                let keep = tag == "h1" || (tag != "nav" && !is_shell(doc, c, tag) && !unlikely(doc, c) && ((v.score > limit && v.link * 3 < v.text) || (v.text < 1000 && v.text * 2 < total && has_h1(doc, c))));
                if !keep { doc.detach(c) }
            }
            cur = p;
        }
    }
    // inside what is left: navigation, forms' leftovers, link lists and boxes with telling class names
    let mut path = vec![false; doc.nodes.len()]; // the main content and everything above it
    let mut up = best.unwrap_or(NIL);
    while up != NIL { path[up as usize] = true; up = doc.node(up).parent; }
    let mut cur = doc.next_in(body, body);
    while cur != NIL {
        if doc.is_element(cur) && Some(cur) != best {
            let (tag, v) = (doc.tag(cur), s[cur as usize]);
            let small = v.text * 3 < total;
            let drop = !path[cur as usize] && (matches!(tag, "script" | "style" | "noscript" | "template" | "iframe" | "button" | "select" | "input" | "textarea" | "dialog") || is_hidden(doc, cur) || is_shell(doc, cur, tag)
                || (small && !matches!(tag, "a" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "span" | "code" | "pre" | "table" | "tr" | "td" | "li") && unlikely(doc, cur)));
            if drop { let next = doc.next_skip(cur, body); doc.detach(cur); cur = next; continue; }
        }
        cur = doc.next_in(cur, body);
    }
}
fn has_h1(doc: &Document, id: NodeId) -> bool { let mut c = id; for _ in 0..200 { if doc.tag(c) == "h1" { return true; } c = doc.next_in(c, id); if c == NIL { break; } } false }
