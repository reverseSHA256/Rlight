use super::*;
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use std::fmt::Write;

/// What only the scripts of the page know: event listeners and the present state of form fields.
#[derive(Clone, Debug, Default)]
pub struct Live { /// Event types a user can cause, such as "click"
    pub listeners: FxHashMap<NodeId, Vec<String>>, pub fields: FxHashMap<NodeId, LiveField> }
/// `shown` is what a reader sees: the text of the chosen option. `checked` also stands for a selected option.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveField { pub value: String, pub shown: String, pub checked: Option<bool> }

/// Something a user can act on. `kind` says why: native, aria, contenteditable, listener or focusable.
#[derive(Clone, Debug, PartialEq)]
pub struct InteractiveElement { pub id: NodeId, pub role: String, pub name: String, pub tag: String, pub href: Option<String>, pub kind: &'static str, pub listeners: Vec<String> }

/// Which elements without a meaning of their own appear in the tree.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Containers { /// every block element, `<div>` too
    All, /// lists, tables, landmarks and the like
    #[default] Meaning, /// only those with a label
    Named }
#[derive(Clone, Copy, Debug, Default)]
pub struct TreeOptions<'a> {
    /// Top of the tree; 0 is the document
    pub root: NodeId,
    pub live: Option<&'a Live>,
    pub containers: Containers,
    /// Only the root, things to act on, and named content such as headings
    pub only_interactive: bool,
    /// Levels of the DOM below the root, also those which are not shown
    pub max_depth: Option<usize>,
}
struct N { id: NodeId, role: String, name: String, value: Option<String>, href: Option<String>, level: u8, states: Vec<&'static str>, interactive: bool, kids: Vec<N> }

/// "" = no role of its own.
fn role_of<'a>(doc: &'a Document, id: NodeId) -> &'a str {
    if let Some(r) = doc.attr(id, "role").and_then(|r| r.split_ascii_whitespace().next()) { return if matches!(r, "presentation" | "none" | "generic") { "" } else { r }; }
    let a = |k| doc.attr(id, k);
    match doc.tag(id) {
        "a" | "area" if a("href").is_some() => "link",
        "button" => "button", "summary" => "button", "textarea" => "textbox", "option" => "option", "optgroup" => "group",
        "select" => if a("multiple").is_some() || a("size").and_then(|s| s.parse::<u32>().ok()).is_some_and(|n| n > 1) { "listbox" } else { "combobox" },
        "input" => match a("type").unwrap_or("text").to_ascii_lowercase().as_str() {
            "checkbox" => "checkbox", "radio" => "radio", "range" => "slider", "number" => "spinbutton", "search" => "searchbox",
            "button" | "submit" | "reset" | "image" | "file" | "color" => "button", "hidden" => "", _ => if a("list").is_some() { "combobox" } else { "textbox" },
        },
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading", "p" => "paragraph", "ul" | "ol" | "menu" => "list", "li" => "listitem",
        "table" => "table", "tr" => "row", "td" => "cell", "th" => "columnheader", "caption" => "caption", "blockquote" => "blockquote", "pre" => "code",
        "nav" => "navigation", "main" => "main", "aside" => "complementary", "article" => "article", "form" => "form", "search" => "search", "dialog" => "dialog", "fieldset" => "group", "details" => "group",
        "section" if a("aria-label").is_some() || a("aria-labelledby").is_some() => "region",
        "header" if top_level(doc, id) => "banner", "footer" if top_level(doc, id) => "contentinfo",
        "img" => if a("alt") == Some("") { "" } else { "image" },
        "svg" if a("aria-label").is_some() => "image",
        "iframe" => "iframe", "frame" => "frame", "video" => "video", "audio" => "audio", "hr" => "separator", "progress" => "progressbar", "meter" => "meter", "output" => "status", "figure" => "figure", "dt" => "term", "dd" => "definition",
        _ => "",
    }
}
fn top_level(doc: &Document, id: NodeId) -> bool {
    let mut p = doc.node(id).parent;
    for _ in 0..8 { if p == NIL { return true; } if matches!(doc.tag(p), "article" | "main" | "section" | "nav" | "aside") { return false; } p = doc.node(p).parent; }
    true
}
fn widget_role(r: &str) -> bool { matches!(r, "button" | "link" | "checkbox" | "radio" | "switch" | "tab" | "menuitem" | "menuitemcheckbox" | "menuitemradio" | "textbox" | "searchbox" | "combobox" | "listbox" | "slider" | "spinbutton" | "treeitem") }
/// Events that a click, a touch or a key press causes.
fn act_event(t: &str) -> bool { matches!(t, "click" | "dblclick" | "mousedown" | "mouseup" | "pointerdown" | "pointerup" | "touchstart" | "touchend" | "keydown" | "keyup" | "keypress") }
/// Listeners in attributes and those added by scripts. The page body listens for everybody else, so it does not count.
fn listeners(doc: &Document, id: NodeId, live: Option<&Live>) -> Vec<String> {
    if matches!(doc.tag(id), "html" | "body") { return vec![]; }
    let mut l: Vec<String> = doc.attrs(id).iter().filter_map(|a| a.name.local.strip_prefix("on").filter(|t| act_event(t))).map(str::to_string).collect();
    for t in live.and_then(|v| v.listeners.get(&id)).into_iter().flatten() { if !l.contains(t) { l.push(t.clone()) } }
    l
}
fn listens(doc: &Document, id: NodeId, live: Option<&Live>) -> bool {
    !matches!(doc.tag(id), "html" | "body") && (doc.attrs(id).iter().any(|a| a.name.local.strip_prefix("on").is_some_and(act_event)) || live.is_some_and(|v| v.listeners.contains_key(&id)))
}
/// Why a user can act on this element, None when nothing says so.
fn kind(doc: &Document, id: NodeId, role: &str, live: Option<&Live>) -> Option<&'static str> {
    let a = |k| doc.attr(id, k);
    let tag = doc.tag(id);
    if tag == "input" && role.is_empty() && a("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")) { return None; }
    let native = match tag { "button" | "input" | "select" | "textarea" | "summary" => true, "a" | "area" => a("href").is_some(), "video" | "audio" => a("controls").is_some(), _ => false };
    if native { Some("native") } else if widget_role(role) { Some("aria") }
    else if a("contenteditable").is_some_and(|v| !v.eq_ignore_ascii_case("false")) { Some("contenteditable") }
    else if listens(doc, id, live) { Some("listener") }
    else if a("tabindex").is_some_and(|v| v.trim().parse::<i32>().is_ok_and(|n| n >= 0)) { Some("focusable") } else { None }
}
fn has_label(doc: &Document, id: NodeId) -> bool { doc.attrs(id).iter().any(|a| matches!(&*a.name.local, "aria-label" | "aria-labelledby" | "title") && !a.value.trim().is_empty()) }
fn from_content(role: &str) -> bool { matches!(role, "heading" | "option" | "columnheader" | "rowheader" | "caption" | "term" | "tooltip" | "code") || (widget_role(role) && !matches!(role, "textbox" | "searchbox" | "combobox" | "listbox" | "slider" | "spinbutton")) }

/// Visible text plus image alt, capped so nested widgets stay cheap.
struct Text { out: String, left: u32 }
const NAME_CAP: usize = 1000;
impl Visitor for Text {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        if self.left == 0 || self.out.len() > NAME_CAP { return false; }
        self.left -= 1;
        match &doc.node(id).data {
            NodeData::Text(t) => { self.out.push_str(t); return false; }
            NodeData::Element { name, .. } => {
                let tag = &*name.local;
                if (is_unrendered(tag) && tag != "title") || is_hidden(doc, id) || doc.attr(id, "aria-hidden") == Some("true") { return false; }
                if let Some(l) = doc.attr(id, "aria-label") { self.out.push(' '); self.out.push_str(l); self.out.push(' '); return false; }
                if tag == "img" { self.out.push(' '); self.out.push_str(doc.attr(id, "alt").unwrap_or("")); self.out.push(' '); return false; }
                if tag == "br" || is_block(tag) || matches!(tag, "td" | "th") { self.out.push(' ') }
                !matches!(tag, "select" | "textarea" | "input")
            }
            NodeData::Comment(_) | NodeData::Pi { .. } | NodeData::Doctype { .. } => false,
            _ => true,
        }
    }
    fn leave(&mut self, doc: &Document, id: NodeId) { if is_block(doc.tag(id)) { self.out.push(' ') } }
}
fn content_name(doc: &Document, flat: &std::cell::RefCell<Flat>, id: NodeId) -> String {
    // the root's own aria-label was looked at before; walk its children
    let mut t = Text { out: String::new(), left: 2000 };
    let flat = &mut *flat.borrow_mut();
    let mut c = flat.child(doc, id);
    while c != NIL && t.left > 0 && t.out.len() <= NAME_CAP { walk_in(doc, flat, c, &mut t); c = flat.next(doc, c); }
    let mut o = squash(&t.out);
    if o.len() > NAME_CAP { let mut e = NAME_CAP; while !o.is_char_boundary(e) { e -= 1 } o.truncate(e); }
    o
}
/// Name of an element without a role: its text, unless it is a whole part of the page.
fn short_content(doc: &Document, flat: &std::cell::RefCell<Flat>, id: NodeId) -> String { let s = content_name(doc, flat, id); if s.len() > 200 { String::new() } else { s } }

#[derive(Default)]
struct Labels { flat: std::cell::RefCell<Flat>, by_id: FxHashMap<String, NodeId>, by_for: FxHashMap<String, NodeId> }
impl Labels {
    fn new(doc: &Document) -> Self {
        let mut l = Labels { flat: Flat::of(doc).into(), ..Default::default() };
        let mut wanted: Vec<&str> = vec![];
        for n in doc.descendants(DOC) {
            for a in doc.attrs(n) { match &*a.name.local {
                "aria-labelledby" => wanted.extend(a.value.split_ascii_whitespace()),
                "for" if doc.tag(n) == "label" => { l.by_for.entry(a.value.to_string()).or_insert(n); }
                _ => {}
            } }
        }
        if !wanted.is_empty() {
            let w: rustc_hash::FxHashSet<&str> = wanted.into_iter().collect();
            for n in doc.descendants(DOC) { if let Some(i) = doc.attr(n, "id") { if w.contains(i) { l.by_id.entry(i.to_string()).or_insert(n); } } }
        }
        l
    }
    fn name(&self, doc: &Document, id: NodeId, role: &str) -> String {
        let a = |k| doc.attr(id, k).map(squash).filter(|s| !s.is_empty());
        if let Some(ids) = doc.attr(id, "aria-labelledby") {
            let v: Vec<String> = ids.split_ascii_whitespace().take(16).filter_map(|i| self.by_id.get(i)).map(|&n| content_name(doc, &self.flat, n)).filter(|s| !s.is_empty()).collect();
            if !v.is_empty() { return v.join(" "); }
        }
        if let Some(l) = a("aria-label") { return l; }
        let tag = doc.tag(id);
        match tag {
            "input" | "select" | "textarea" | "meter" | "progress" | "output" => {
                let ty = doc.attr(id, "type").unwrap_or("").to_ascii_lowercase();
                if matches!(ty.as_str(), "submit" | "button" | "reset") { if let Some(v) = a("value") { return v; } }
                if ty == "image" { if let Some(v) = a("alt") { return v; } }
                if let Some(&l) = doc.attr(id, "id").and_then(|i| self.by_for.get(i)) { let s = content_name(doc, &self.flat, l); if !s.is_empty() { return s; } }
                let mut p = doc.node(id).parent;
                for _ in 0..6 { if p == NIL { break; } if doc.tag(p) == "label" { let s = content_name(doc, &self.flat, p); if !s.is_empty() { return s; } break; } p = doc.node(p).parent; }
                if ty == "submit" { return "Submit".into(); } if ty == "reset" { return "Reset".into(); }
                return a("title").or_else(|| a("placeholder")).or_else(|| a("aria-placeholder")).or_else(|| a("name")).unwrap_or_default();
            }
            "frame" => return a("title").or_else(|| a("name")).unwrap_or_default(),
            "img" | "area" => return a("alt").or_else(|| a("title")).unwrap_or_default(),
            _ => {}
        }
        if from_content(role) { let s = content_name(doc, &self.flat, id); if !s.is_empty() { return s; } }
        a("title").unwrap_or_default()
    }
}
fn value_of(doc: &Document, id: NodeId) -> Option<String> {
    match doc.tag(id) {
        "input" => { let t = doc.attr(id, "type").unwrap_or("").to_ascii_lowercase(); if matches!(t.as_str(), "password" | "checkbox" | "radio" | "submit" | "button" | "reset" | "image" | "file") { None } else { doc.attr(id, "value").map(str::to_string) } }
        "textarea" => Some(doc.text_content(id)),
        "select" => {
            let mut first = None;
            for o in doc.descendants(id) { if doc.tag(o) == "option" { if doc.attr(o, "selected").is_some() { return Some(squash(&doc.text_content(o))); } first.get_or_insert(o); } }
            first.map(|o| squash(&doc.text_content(o)))
        }
        "progress" | "meter" => doc.attr(id, "value").map(str::to_string),
        _ => doc.attr(id, "aria-valuetext").or_else(|| doc.attr(id, "aria-valuenow")).map(str::to_string),
    }.filter(|s| !s.is_empty())
}
fn states(doc: &Document, id: NodeId, live: Option<&LiveField>) -> Vec<&'static str> {
    let mut v = vec![];
    let on = live.and_then(|f| f.checked);
    let word = if doc.tag(id) == "option" { "selected" } else { "checked" };
    if on == Some(true) { v.push(word) }
    for a in doc.attrs(id) { match (&*a.name.local, &*a.value) {
        (k, _) if on.is_some() && k == word => {}
        ("disabled", _) | ("aria-disabled", "true") => v.push("disabled"), ("checked", _) | ("aria-checked", "true") => v.push("checked"), ("selected", _) | ("aria-selected", "true") => v.push("selected"),
        ("required", _) | ("aria-required", "true") => v.push("required"), ("readonly", _) => v.push("readonly"), ("aria-expanded", "true") => v.push("expanded"), ("aria-expanded", "false") => v.push("collapsed"),
        ("aria-pressed", "true") => v.push("pressed"), ("aria-current", c) if c != "false" => v.push("current"), _ => {}
    } }
    v.dedup(); v
}

const MAX_DEPTH: usize = 200;
struct B<'a> { live: Option<&'a Live>, all: bool, labelled: bool, labels: Labels, stack: Vec<N>, named: Vec<NodeId>, brk: bool, /** the picture around */ svg: NodeId }
impl Visitor for B<'_> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        if self.svg != NIL { match drawing(doc, id) { Drawing::Skip => return false, Drawing::Line => self.brk = true, Drawing::Other => {} } }
        let tag = match &doc.node(id).data {
            NodeData::Text(t) => {
                if !self.named.is_empty() || t.bytes().all(is_ws) { return false; }
                let kids = &mut self.stack.last_mut().unwrap().kids;
                match kids.last_mut() {
                    Some(k) if k.role == "text" && !self.brk => { k.name.push_str(t) }
                    _ => kids.push(N { id, role: "text".into(), name: t.clone(), value: None, href: None, level: 0, states: vec![], interactive: false, kids: vec![] }),
                }
                self.brk = false;
                return false;
            }
            NodeData::Element { name, .. } => &*name.local,
            NodeData::Document | NodeData::Fragment | NodeData::ShadowRoot { .. } => return true,
            _ => return false,
        };
        if is_unrendered(tag) || is_hidden(doc, id) || doc.attr(id, "aria-hidden") == Some("true") { return false; }
        if is_block(tag) || tag == "br" { self.brk = true }
        let role = role_of(doc, id);
        let act = kind(doc, id, role, self.live).is_some();
        if (role.is_empty() && !act && !(self.all && is_block(tag)) && !(self.labelled && has_label(doc, id))) || self.stack.len() >= MAX_DEPTH { if tag == "svg" && self.svg == NIL { self.svg = id } return tag != "input"; }
        let role = if role.is_empty() { "generic" } else { role };
        let mut name = self.labels.name(doc, id, role);
        let mut by_content = from_content(role) && !name.is_empty();
        if role == "generic" && act && name.is_empty() { name = short_content(doc, &self.labels.flat, id); by_content = !name.is_empty(); }
        let field = self.live.and_then(|l| l.fields.get(&id));
        self.stack.push(N { id, role: role.to_string(), name, value: match field { Some(f) if tag != "option" => Some(f.shown.clone()).filter(|s| !s.is_empty()), _ => value_of(doc, id) }, href: (tag == "a" || tag == "area").then(|| doc.attr(id, "href").map(str::to_string)).flatten(),
            level: if role == "heading" { doc.attr(id, "aria-level").and_then(|l| l.parse().ok()).unwrap_or_else(|| tag.as_bytes().get(1).map_or(2, |b| b.wrapping_sub(b'0')).clamp(1, 6)) } else { 0 }, states: states(doc, id, field), interactive: act, kids: vec![] });
        if by_content { self.named.push(id) }
        if matches!(tag, "textarea" | "svg" | "video" | "audio" | "iframe") { self.leave(doc, id); return false; }
        true
    }
    fn leave(&mut self, doc: &Document, id: NodeId) {
        if self.svg == id { self.svg = NIL }
        if is_block(doc.tag(id)) || self.svg != NIL && doc.tag(id) == "text" { self.brk = true }
        if self.named.last() == Some(&id) { self.named.pop(); }
        if self.stack.len() > 1 && self.stack.last().unwrap().id == id {
            let n = self.stack.pop().unwrap();
            let keep = n.interactive || !n.name.is_empty() || !n.kids.is_empty() || n.value.is_some() || matches!(n.role.as_str(), "iframe" | "frame");
            if keep && n.role != "separator" { self.stack.last_mut().unwrap().kids.push(n); }
            self.brk = true;
        }
    }
}
/// Stops a visitor below a DOM depth.
struct Deep<V> { v: V, at: usize, max: usize }
impl<V: Visitor> Visitor for Deep<V> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool { let go = self.at <= self.max && self.v.enter(doc, id); self.at += go as usize; go }
    fn leave(&mut self, doc: &Document, id: NodeId) { self.at -= 1; self.v.leave(doc, id) }
}
fn build(doc: &Document, o: &TreeOptions) -> N {
    let seen = visible(doc, o.root, None, false); let doc = seen.as_ref().unwrap_or(doc);
    let labels = Labels::new(doc);
    let whole = o.root == DOC;
    let role = if whole { "document" } else { Some(role_of(doc, o.root)).filter(|r| !r.is_empty()).unwrap_or("generic") };
    let root = N { id: o.root, role: role.into(), name: if whole { doc.title() } else { labels.name(doc, o.root, "") }, value: None, href: None, level: 0, states: vec![], interactive: false, kids: vec![] };
    let all = o.containers == Containers::All && !o.only_interactive;
    let start = if !whole { o.root } else if all && doc.document_element() != NIL { doc.document_element() } else { body_or_doc(doc) };
    let mut b = B { live: o.live, all, labelled: o.containers != Containers::Meaning, labels, stack: vec![root], named: vec![], brk: true, svg: NIL };
    if let Some(max) = o.max_depth {
        let (mut at, mut p) = (0, start);
        while p != o.root && p != NIL { at += 1; p = doc.node(p).parent }
        let mut d = Deep { v: b, at, max };
        walk(doc, start, &mut d);
        b = d.v;
    } else { walk(doc, start, &mut b) }
    let mut r = b.stack.swap_remove(0);
    if !whole && r.kids.len() == 1 && r.kids[0].id == o.root { r = r.kids.remove(0) } // the root itself is part of the tree
    if r.role == "text" { r.name = squash(&r.name) } else { tidy(&mut r) }
    if o.only_interactive { thin(&mut r, &|n| n.interactive || (!n.name.is_empty() && n.role != "text" && !container(&n.role))) }
    else if o.containers == Containers::Named { thin(&mut r, &|n| n.interactive || !n.name.is_empty() || n.value.is_some() || !container(&n.role)) }
    r
}
/// Roles that only group other things.
fn container(role: &str) -> bool {
    matches!(role, "generic" | "main" | "banner" | "contentinfo" | "navigation" | "complementary" | "region" | "article" | "group" | "list" | "listitem" | "table" | "rowgroup" | "row" | "cell" | "figure" | "definition" | "paragraph")
}
/// Leaves out nodes below the root; their children move up.
fn thin(n: &mut N, keep: &dyn Fn(&N) -> bool) {
    for mut k in std::mem::take(&mut n.kids) { thin(&mut k, keep); if keep(&k) { n.kids.push(k) } else { n.kids.append(&mut k.kids) } }
}
fn tidy(n: &mut N) { // depth is at most MAX_DEPTH
    for k in &mut n.kids { if k.role == "text" { k.name = squash(&k.name) } else { tidy(k) } }
}
fn to_value(n: N) -> Value {
    let mut m = Map::new();
    m.insert("role".into(), n.role.into()); m.insert("nodeId".into(), n.id.into());
    if !n.name.is_empty() { m.insert("name".into(), n.name.into()); }
    if let Some(v) = n.value { m.insert("value".into(), v.into()); }
    if let Some(v) = n.href { m.insert("href".into(), v.into()); }
    if n.level > 0 { m.insert("level".into(), n.level.into()); }
    if n.interactive { m.insert("interactive".into(), true.into()); }
    for s in n.states { m.insert(s.into(), true.into()); }
    if !n.kids.is_empty() { m.insert("children".into(), n.kids.into_iter().map(to_value).collect()); }
    Value::Object(m)
}
/// Accessibility-like tree: {role, nodeId, name?, value?, href?, level?, interactive?, children?}. Wrappers without meaning are left out.
pub fn semantic_tree(doc: &Document) -> Value { semantic_tree_of(doc, &TreeOptions::default()) }
/// The tree of one part of the page, or of more or fewer of its elements.
pub fn semantic_tree_of(doc: &Document, o: &TreeOptions) -> Value { to_value(build(doc, o)) }

fn quoted(o: &mut String, s: &str) { o.push('"'); for c in s.chars() { match c { '"' => o.push_str("\\\""), '\n' | '\r' => o.push(' '), c => o.push(c) } } o.push('"'); }
fn print(n: &N, depth: usize, o: &mut String) {
    for _ in 0..depth { o.push_str("  ") }
    if n.role == "text" { o.push_str(&n.name); o.push('\n'); return; }
    o.push_str(&n.role);
    // a paragraph with only text fits on one line
    let one = n.name.is_empty() && n.kids.len() == 1 && n.kids[0].role == "text";
    if !n.name.is_empty() { o.push(' '); quoted(o, &n.name) } else if one { o.push(' '); quoted(o, &n.kids[0].name) }
    if n.level > 0 { let _ = write!(o, " level={}", n.level); }
    if let Some(v) = &n.value { o.push_str(" value="); quoted(o, v) }
    for s in &n.states { o.push(' '); o.push_str(s) }
    if n.interactive { let _ = write!(o, " [{}]", n.id); }
    o.push('\n');
    if !one { for k in &n.kids { print(k, depth + 1, o) } }
}
/// Indented text form of the tree; `[12]` is the node id of something a user can act on.
pub fn semantic_tree_text(doc: &Document) -> String { semantic_tree_text_of(doc, DOC, None) }
pub fn semantic_tree_text_of(doc: &Document, root: NodeId, live: Option<&Live>) -> String { let mut o = String::new(); print(&build(doc, &TreeOptions { root, live, ..Default::default() }), 0, &mut o); o }

struct I<'a> { live: Option<&'a Live>, labels: Labels, out: Vec<InteractiveElement> }
impl Visitor for I<'_> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        if !doc.is_element(id) { return matches!(doc.node(id).data, NodeData::Document | NodeData::Fragment); }
        let tag = doc.tag(id);
        if is_unrendered(tag) || is_hidden(doc, id) { return false; }
        let role = role_of(doc, id);
        if role == "option" { return true; }
        if let Some(kind) = kind(doc, id, role, self.live) {
            let mut name = self.labels.name(doc, id, role);
            if name.is_empty() && role.is_empty() { name = short_content(doc, &self.labels.flat, id) }
            self.out.push(InteractiveElement { id, role: if role.is_empty() { "generic" } else { role }.into(), name, tag: tag.into(), href: doc.attr(id, "href").map(str::to_string), kind, listeners: listeners(doc, id, self.live) });
        }
        true
    }
    fn leave(&mut self, _: &Document, _: NodeId) {}
}
/// Visible links, controls and other elements with a click or focus target, in document order.
/// Without `Live` data, listeners added by scripts are not seen.
pub fn interactive_elements(doc: &Document) -> Vec<InteractiveElement> { interactive_elements_in(doc, DOC, None) }
pub fn interactive_elements_in(doc: &Document, root: NodeId, live: Option<&Live>) -> Vec<InteractiveElement> {
    let seen = visible(doc, root, None, false); let doc = seen.as_ref().unwrap_or(doc);
    let mut v = I { live, labels: Labels::new(doc), out: vec![] };
    walk(doc, if root == DOC { body_or_doc(doc) } else { root }, &mut v);
    v.out
}
