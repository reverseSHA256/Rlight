//! Readable page outline with element refs. A ref is "s<generation>e<node id>"; the generation changes with
//! every navigation, so old refs are recognized instead of hitting an unrelated node.
use anyhow::{Result, anyhow, bail};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId, output::{Flat, Shown}};
use rl_engine::{FieldState, LayoutProvider, PageView, Scrolls, layout_provider};
use serde_json::{Value, json};
use std::{collections::HashMap, fmt::Write};

pub fn make_ref(generation: u64, id: NodeId) -> String { format!("s{generation}e{id}") }
pub fn parse_ref(s: &str, generation: u64) -> Result<NodeId> {
    let (g, n) = s.trim().trim_start_matches('@').strip_prefix('s').and_then(|r| r.split_once('e'))
        .and_then(|(g, n)| Some((g.parse::<u64>().ok()?, n.parse::<NodeId>().ok()?)))
        .ok_or_else(|| anyhow!("\"{s}\" is not an element ref; refs look like s1e42 and come from browser_snapshot"))?;
    if g != generation { bail!("element ref {s} has expired: the page navigated since that snapshot. Call browser_snapshot again") }
    Ok(n)
}
/// Is the node still part of the page? Looks through shadow roots.
pub fn attached(doc: &Document, mut id: NodeId) -> bool {
    if id as usize >= doc.nodes.len() || !doc.is_element(id) { return false; }
    while id != NIL {
        if id == DOC { return true; }
        let n = doc.node(id);
        id = match n.data { NodeData::ShadowRoot { host, .. } => host, _ => n.parent };
    }
    false
}

/// `base`: what the frame adds to its node numbers. `frames`: outlines of child frames by their iframe element.
/// `notes`: why the content of a child frame is missing or not complete.
#[derive(Default)]
pub struct Limits { pub max_bytes: usize, pub base: NodeId, pub frames: HashMap<NodeId, String>, pub notes: HashMap<NodeId, String> }
struct Walk<'a> {
    doc: &'a Document,
    /// shadow trees and slots, as they are drawn
    flat: Flat,
    generation: u64,
    base: NodeId,
    frames: HashMap<NodeId, String>,
    notes: HashMap<NodeId, String>,
    fields: HashMap<NodeId, FieldState>,
    /// by the top of its tree and the id it is for
    labels: HashMap<(NodeId, String), String>,
    look: Look<'a>,
    out: String,
    line: String,
    max: usize,
    truncated: bool,
}
pub fn render(view: &mut PageView, root: NodeId, generation: u64, fields: Vec<FieldState>, lim: Limits) -> String {
    let view: &PageView = view;
    render_doc(view.doc, root, generation, fields, lim, styles(view))
}
type Look<'a> = Box<dyn Fn(NodeId) -> Option<Shown> + 'a>;
fn styles<'a>(view: &'a PageView<'_>) -> Look<'a> { layout_provider().and_then(|l| l.shown(view)).unwrap_or_else(|| Box::new(|_| None)) }
/// What a user can see, asked for single elements. Cheaper than an outline when only a few matter.
pub struct Sight<'a> { w: Walk<'a>, view: &'a PageView<'a>, known: HashMap<NodeId, bool> }
impl<'a> Sight<'a> {
    pub fn new(view: &'a PageView<'a>) -> Self {
        Sight { w: Walk { doc: view.doc, flat: Flat::of(view.doc), generation: 0, base: 0, frames: HashMap::new(), fields: HashMap::new(), notes: HashMap::new(), labels: HashMap::new(), look: styles(view), out: String::new(), line: String::new(), max: 0, truncated: false }, view, known: HashMap::new() }
    }
    /// Is the element drawn: neither it nor anything around it is hidden, also outside of its shadow tree.
    pub fn shown(&mut self, n: NodeId) -> bool {
        let (d, mut path, mut c, mut ok) = (self.w.doc, vec![], n, true);
        while c != NIL {
            if let Some(&k) = self.known.get(&c) { ok = k; break }
            path.push(c);
            c = match d.node(c).data { NodeData::ShadowRoot { host, .. } => host, _ => d.node(c).parent };
        }
        for &p in path.iter().rev() { ok = ok && !(d.is_element(p) && self.w.skip(p)) && !self.w.flat.lost(d, p); self.known.insert(p, ok); }
        ok && layout_provider().and_then(|l| l.computed(self.view, n, "visibility")).is_none_or(|v| v == "visible")
    }
    pub fn text(&self, n: NodeId) -> String { self.w.text(n) }
    /// Stricter than `shown`: can a user find the control by looking and scrolling? Some text or picture of it must be drawn, with a size, at a place that can be reached.
    pub fn found(&mut self, n: NodeId) -> bool {
        if !self.shown(n) { return false }
        let Some(l) = layout_provider() else { return true };
        let (d, v) = (self.w.doc, self.view);
        let css = |n, k| l.computed(v, n, k).unwrap_or_default();
        let sign = |n| [false, true].iter().any(|&after| l.computed_pseudo(v, n, after, "content").is_some_and(|c| !matches!(c.as_str(), "none" | "normal" | "\"\"")));
        let drawn = |n: NodeId| matches!(d.tag(n), "img" | "svg" | "canvas" | "picture" | "video" | "object") || !matches!(css(n, "background-image").as_str(), "" | "none") || sign(n);
        let mut parts: Vec<(NodeId, bool)> = vec![(n, d.tag(n) == "input")];
        for c in self.w.flat.below(d, n) {
            match &d.node(c).data { NodeData::Text(t) if !t.trim().is_empty() => parts.push((self.w.flat.up(d, c), true)), NodeData::Element { .. } => parts.push((c, false)), _ => {} }
        }
        // A control without a text and a picture is judged by its box
        let bare = !parts.iter().any(|&(c, text)| text || drawn(c));
        parts.into_iter().any(|(c, text)| (bare || drawn(c) || text && css(c, "font-size").trim_end_matches("px").parse::<f32>().map_or(true, |s| s >= 1.0)) && self.shown(c) && !self.erased(l, c) && self.reachable(l, c, sign(c)))
    }
    /// Opacity or a clip leaves nothing of it. What an animation does to the opacity is not known, so that counts as drawn.
    fn erased(&self, l: &dyn LayoutProvider, n: NodeId) -> bool {
        let (d, v) = (self.w.doc, self.view);
        std::iter::successors(Some(n), |&p| Some(self.w.flat.up(d, p)).filter(|&p| p != NIL)).filter(|&p| d.is_element(p)).any(|p| {
            let x = l.computed_all(v, p, &["opacity", "animation", "animation-name", "position", "clip", "clip-path"]); let x = |i: usize| x.get(i).and_then(|s| s.as_deref()).unwrap_or("");
            let still = [1, 2].iter().all(|&i| matches!(x(i), "" | "none"));
            still && x(0).parse::<f32>().is_ok_and(|o| o < 0.01) || matches!(x(3), "absolute" | "fixed") && clips_all(x(4), [0.0; 2])
                || !matches!(x(5), "" | "none") && clips_all(x(5), l.sizes(v, &[p]).first().map_or([0.0; 2], |s| [s[0], s[1]]))
        })
    }
    /// `sign`: a ::before or ::after stands in it, which may be higher than the line of an element with font-size:0.
    /// Has it a size, and is it neither cut off by a box around it nor left of or above everything that can be scrolled to?
    fn reachable(&self, l: &dyn LayoutProvider, n: NodeId, sign: bool) -> bool {
        let (d, v, at) = (self.w.doc, self.view, Scrolls::default());
        let css = |n, k| l.computed(v, n, k).unwrap_or_default();
        let own = n;
        let look = |n, root| l.sights(v, &at, &[n], root).pop().flatten().map(|mut s| { if sign && n == own { s.rect[1] -= 1.0; s.rect[3] += 2.0 } s });
        let start = |n, r: [f32; 4], x: f32, y: f32| (r[0] + r[2] > x + 1.0 || css(n, "direction") == "rtl") && r[1] + r[3] > y + 1.0;
        let inside = |s: &rl_engine::Sight| { let r = s.rect; (r[0] + r[2]).min(s.cut[2]) - r[0].max(s.cut[0]) > 1.0 && (r[1] + r[3]).min(s.cut[3]) - r[1].max(s.cut[1]) > 1.0 };
        let mut n = n; while css(n, "display") == "contents" { n = self.w.flat.up(d, n); if n == NIL || !d.is_element(n) { return true } }
        // From one box that scrolls to the next: what is in it can be reached when the box itself can
        let mut p = self.w.flat.up(d, n);
        while p != NIL && d.is_element(p) {
            if [css(p, "overflow-x"), css(p, "overflow-y")].iter().any(|o| matches!(o.as_str(), "auto" | "scroll")) && let Some(s) = look(n, Some(p)) && s.inside {
                if !inside(&s) { return false }
                if matches!(d.tag(p), "body" | "html") { return start(n, s.rect, 0.0, 0.0) }
                let Some(b) = look(p, Some(p)) else { return false };
                if !start(p, s.rect, b.rect[0], b.rect[1]) { return false }
                n = p;
            }
            p = self.w.flat.up(d, p);
        }
        look(n, None).is_some_and(|s| inside(&s) && start(n, s.rect, 0.0, 0.0))
    }
}
/// Does a value of `clip` or `clip-path` leave nothing of a box of this size? Shapes that are not known leave something.
fn clips_all(v: &str, size: [f32; 2]) -> bool {
    let v = v.trim().to_ascii_lowercase(); let Some((shape, rest)) = v.split_once('(') else { return false };
    let args = rest.split(')').next().unwrap_or(""); let words = |s: &str| s.split([',', ' ']).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let px = |w: &str, whole: f32| match w.strip_suffix('%') { Some(p) => p.parse::<f32>().ok().map(|p| p * whole / 100.0), None => w.trim_end_matches("px").parse::<f32>().ok() };
    match shape {
        "rect" => { let w = words(args); let n = |i: usize| w.get(i).and_then(|w| px(w, 0.0)); matches!((n(0), n(2)), (Some(a), Some(b)) if b - a <= 1.0) || matches!((n(3), n(1)), (Some(a), Some(b)) if b - a <= 1.0) }
        "inset" => {
            let w = words(args.split("round").next().unwrap_or("")); if w.is_empty() { return false }
            let side = |i: usize| w.get(i).or_else(|| w.get(i.saturating_sub(2))).unwrap_or(&w[0]);
            // Without a known size only percentages tell something
            [(0, 2, size[1]), (1, 3, size[0])].iter().any(|&(a, b, whole)| { let (a, b) = (side(a), side(b)); let whole = if whole > 0.0 { whole } else if a.ends_with('%') && b.ends_with('%') { 100.0 } else { return false }; matches!((px(a, whole), px(b, whole)), (Some(a), Some(b)) if a + b >= whole) })
        }
        "circle" | "ellipse" => words(args.split("at ").next().unwrap_or("")).iter().any(|w| px(w, 1.0) == Some(0.0)),
        "polygon" => {
            let l: Vec<Vec<String>> = args.split(',').map(words).filter(|p| p.len() == 2).collect();
            !l.is_empty() && (0..2).any(|k| l.iter().all(|p| p[k] == l[0][k] || px(&p[k], 1.0) == Some(0.0) && px(&l[0][k], 1.0) == Some(0.0)))
        }
        _ => false,
    }
}
#[cfg(test)]
mod clip_tests {
    use super::clips_all;
    #[test]
    fn a_clip_that_leaves_nothing() {
        for v in ["rect(0, 0, 0, 0)", "rect(0 0 0 0)", "rect(1px, 1px, 1px, 1px)", "inset(50%)", "inset(100%)", "inset(0 0 100% 0)", "inset(0 50%)", "inset(10px)", "circle(0)", "circle(0px at 50% 50%)", "ellipse(0 50%)", "polygon(0 0, 0 0, 0 0)", "polygon(0 0, 0px 100%, 0% 50%)"] { assert!(clips_all(v, [80.0, 20.0]), "{v}"); }
        for v in ["auto", "none", "rect(auto, auto, auto, auto)", "rect(0, 80px, 20px, 0)", "inset(0)", "inset(5px round 4px)", "inset(0 0 50% 0)", "circle(50%)", "circle()", "ellipse(10px 5px at 0 0)", "polygon(0 0, 100% 0, 100% 100%)", "url(#a)", "path(\"M0 0\")"] { assert!(!clips_all(v, [80.0, 20.0]), "{v}"); }
    }
}
fn walk<'a>(doc: &'a Document, generation: u64, fields: Vec<FieldState>, lim: Limits, look: Look<'a>) -> Walk<'a> {
    let fields = fields.into_iter().map(|f| (f.node, f)).collect();
    let labels = doc.descendants_deep().filter(|&n| doc.tag(n) == "label")
        .filter_map(|n| Some(((top(doc, n), doc.attr(n, "for")?.to_string()), clip(&squash(&doc.text_content(n)), 120)))).collect();
    Walk { doc, flat: Flat::of(doc), generation, base: lim.base, frames: lim.frames, notes: lim.notes, fields, labels, look, out: String::new(), line: String::new(), max: lim.max_bytes, truncated: false }
}
fn render_doc(doc: &Document, root: NodeId, generation: u64, fields: Vec<FieldState>, lim: Limits, look: Look<'_>) -> String {
    let mut w = walk(doc, generation, fields, lim, look);
    w.visit(root, 0, 0);
    w.flush(0);
    if w.truncated { w.out.push_str("... cut: the page is longer. Use max_chars or selector to see more.\n"); }
    w.out
}

/// The document or the shadow root that holds the node: ids count only inside it.
pub fn top(d: &Document, mut n: NodeId) -> NodeId { while d.node(n).parent != NIL { n = d.node(n).parent; } n }
pub fn squash(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") }
pub fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) { Some((i, _)) => format!("{}...", &s[..i]), None => s.to_string() }
}
fn is_block(tag: &str) -> bool {
    matches!(tag, "address"|"article"|"aside"|"blockquote"|"body"|"br"|"dd"|"details"|"dialog"|"div"|"dl"|"dt"|"fieldset"|"figcaption"|"figure"
        |"footer"|"form"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"header"|"hr"|"li"|"main"|"nav"|"ol"|"p"|"pre"|"section"|"table"|"tbody"|"thead"|"tfoot"
        |"tr"|"td"|"th"|"ul"|"option"|"legend"|"caption"|"summary")
}

impl Walk<'_> {
    fn flush(&mut self, depth: usize) {
        let t = squash(&std::mem::take(&mut self.line));
        if !t.is_empty() { self.emit(depth, &t); }
    }
    fn emit(&mut self, depth: usize, s: &str) {
        if self.out.len() + s.len() > self.max { self.truncated = true; return; }
        let _ = writeln!(self.out, "{:w$}- {s}", "", w = depth.min(20) * 2);
    }
    /// Nothing of it shows, whatever is inside
    fn skip(&self, n: NodeId) -> bool {
        let d = self.doc;
        matches!(d.tag(n), "script" | "style" | "noscript" | "template" | "head" | "meta" | "link") || d.attr(n, "aria-hidden") == Some("true")
            || (d.tag(n) == "input" && d.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")))
            || match (self.look)(n) {
                Some(s) => s.gone,
                None => d.attr(n, "hidden").is_some() || d.attr(n, "style").is_some_and(|s| { let s: String = s.to_ascii_lowercase().split_whitespace().collect(); s.contains("display:none") || s.contains("visibility:hidden") }),
            }
    }
    /// `visibility:hidden`: it shows nothing itself, children may be visible again
    fn unseen(&self, n: NodeId) -> bool { (self.look)(n).is_some_and(|s| s.hidden) }
    fn mute(&self, text: NodeId) -> bool {
        let p = self.doc.node(text).parent;
        p != NIL && self.unseen(match self.doc.node(p).data { NodeData::ShadowRoot { host, .. } => host, _ => p })
    }
    /// Text of a node without hidden parts; images count with their alt text.
    fn text(&self, n: NodeId) -> String {
        let (d, mut s) = (self.doc, String::new());
        let mut c = self.flat.after(d, n, n, true);
        while c != NIL && s.len() < 100_000 {
            let mut inside = true; let before = d.node(c).prev;
            if before != NIL && is_block(d.tag(before)) && !s.ends_with(' ') { s.push(' ') }
            match &d.node(c).data {
                NodeData::Text(t) => if !self.mute(c) { s.push_str(t) },
                NodeData::Element { .. } if self.skip(c) => inside = false,
                NodeData::Element { .. } => {
                    if let Some(a) = d.attr(c, "alt").filter(|_| d.tag(c) == "img" && !self.unseen(c)) { s.push(' '); s.push_str(a); }
                    if is_block(d.tag(c)) && !s.ends_with(' ') { s.push(' '); }
                }
                _ => {}
            }
            c = self.flat.after(d, c, n, inside);
        }
        squash(&s)
    }
    fn role(&self, n: NodeId) -> Option<&str> {
        let d = self.doc;
        if let Some(r) = d.attr(n, "role").and_then(|r| r.split_whitespace().next()) { if r != "presentation" && r != "none" { return Some(r); } }
        Some(match d.tag(n) {
            "a" if d.attr(n, "href").is_some() => "link",
            "button" | "summary" => "button",
            "select" => "combobox",
            "textarea" => "textbox",
            "input" => match d.attr(n, "type").unwrap_or("text").to_ascii_lowercase().as_str() {
                "button" | "submit" | "reset" | "image" => "button", "checkbox" => "checkbox", "radio" => "radio",
                "range" => "slider", "number" => "spinbutton", "search" => "searchbox", "file" => "file", _ => "textbox" },
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
            "img" => "image", "iframe" => "iframe", "frame" => "frame", "li" => "listitem", "ul" | "ol" => "list", "nav" => "navigation", "main" => "main",
            "form" => "form", "table" => "table", "tr" => "row", "dialog" => "dialog",
            _ if self.editor(n) => "textbox",
            _ if d.attr(n, "onclick").is_some() || d.attr(n, "tabindex").is_some_and(|t| !t.starts_with('-')) => "clickable",
            _ => return None,
        })
    }
    /// An element whose text the user writes, as in the editors of mail and content systems
    fn editor(&self, n: NodeId) -> bool { let d = self.doc; !matches!(d.tag(n), "input" | "textarea" | "select") && d.attr(n, "contenteditable").is_some_and(|v| !v.eq_ignore_ascii_case("false")) }
    fn name(&self, n: NodeId) -> String {
        let d = self.doc;
        let given = |k| d.attr(n, k).map(squash).filter(|s| !s.is_empty());
        if let Some(s) = given("aria-label") { return s; }
        if let Some(ids) = d.attr(n, "aria-labelledby") {
            let t = ids.split_whitespace().filter_map(|i| d.descendants(DOC).find(|&e| d.attr(e, "id") == Some(i))).map(|e| self.text(e)).collect::<Vec<_>>().join(" ");
            if !t.is_empty() { return t; }
        }
        match d.tag(n) {
            "input" | "textarea" | "select" => {
                if let Some(l) = d.attr(n, "id").filter(|_| !self.labels.is_empty()).and_then(|i| self.labels.get(&(top(d, n), i.to_string()))) { return l.clone(); }
                let mut p = d.node(n).parent;
                while p != NIL { if d.tag(p) == "label" { return self.text(p); } p = d.node(p).parent; }
                let button = matches!(d.attr(n, "type"), Some("submit" | "button" | "reset"));
                (if button { given("value") } else { None }).or_else(|| given("placeholder")).or_else(|| given("title")).or_else(|| given("name")).unwrap_or_default()
            }
            _ if self.editor(n) => given("title").or_else(|| given("aria-placeholder")).or_else(|| given("placeholder")).or_else(|| given("data-placeholder")).unwrap_or_default(),
            "frame" => given("title").or_else(|| given("name")).unwrap_or_default(),
            "img" => given("alt").or_else(|| given("title")).unwrap_or_default(),
            _ => { let t = self.text(n); if t.is_empty() { given("title").unwrap_or_default() } else { t } }
        }
    }
    fn acts(&self, n: NodeId) -> bool {
        matches!(self.role(n), Some("link" | "button" | "combobox" | "textbox" | "checkbox" | "radio" | "slider" | "spinbutton" | "searchbox" | "file"
            | "clickable" | "tab" | "menuitem" | "option" | "switch" | "menuitemcheckbox" | "menuitemradio" | "treeitem"))
    }
    fn kids(&mut self, n: NodeId, depth: usize, nest: usize) {
        let mut c = self.flat.child(self.doc, n);
        while c != NIL && !self.truncated { self.visit(c, depth, nest + 1); c = self.flat.next(self.doc, c); }
    }
    /// What a user is told about a part beside its name: " [selected] [collapsed]". Whether it can be used, and a box that is ticked, comes from the live field.
    fn states(&self, n: NodeId, role: &str) -> String {
        let (d, f) = (self.doc, self.fields.get(&n)); let mut s = String::new();
        let is = |k: &str, v: &str| d.attr(n, k).is_some_and(|x| x.trim().eq_ignore_ascii_case(v));
        let has = |k: &str| d.attr(n, k).is_some();
        let field = matches!(d.tag(n), "input" | "select" | "textarea");
        let mut say = |yes: bool, w: &str| if yes { s.push_str(" ["); s.push_str(w); s.push(']') };
        say(f.map_or(has("disabled"), |f| f.disabled) || is("aria-disabled", "true"), "disabled");
        if d.tag(n) == "input" && matches!(role, "checkbox" | "radio" | "switch") { say(f.map_or(has("checked"), |f| f.checked), "checked") } else { say(is("aria-checked", "true"), "checked"); say(is("aria-checked", "mixed"), "partly checked") }
        say(is("aria-pressed", "true"), "pressed"); say(is("aria-selected", "true"), "selected");
        // the button of a <details> opens and closes it
        let details = Some(d.node(n).parent).filter(|&p| d.tag(n) == "summary" && p != NIL && d.tag(p) == "details").map(|p| d.attr(p, "open").is_some());
        say(is("aria-expanded", "true") || details == Some(true), "expanded"); say(is("aria-expanded", "false") || details == Some(false), "collapsed");
        say(d.attr(n, "aria-current").is_some_and(|v| !v.is_empty() && v != "false"), "current");
        say(field && has("required") || is("aria-required", "true"), "required"); say(field && has("readonly") || is("aria-readonly", "true"), "readonly");
        say(d.attr(n, "aria-invalid").is_some_and(|v| !v.is_empty() && v != "false"), "invalid");
        s
    }
    /// role "name" [ref] and the state of a form field
    fn describe(&self, n: NodeId, role: &str, with_ref: bool) -> String {
        let d = self.doc;
        let tag = d.tag(n);
        let mut s = role.to_string();
        let name = clip(&self.name(n), 300);
        if !name.is_empty() { let _ = write!(s, " \"{name}\""); }
        if role == "heading" { let _ = write!(s, " [level={}]", d.attr(n, "aria-level").or_else(|| tag.strip_prefix('h')).unwrap_or("2")); }
        if with_ref { let _ = write!(s, " [ref={}]", make_ref(self.generation, self.base + n)); }
        let f = self.fields.get(&n);
        s.push_str(&self.states(n, role));
        match role {
            "combobox" if tag == "select" => {
                let opts: Vec<NodeId> = d.descendants(n).filter(|&c| d.tag(c) == "option").collect();
                let value = |o: NodeId| d.attr(o, "value").map(String::from).unwrap_or_else(|| squash(&d.text_content(o)));
                let on = |o: NodeId| f.map_or(d.attr(o, "selected").is_some(), |f| f.value == value(o));
                let l: Vec<String> = opts.iter().take(50).map(|&o| format!("{}{}", if on(o) { "*" } else { "" }, squash(&d.text_content(o)))).collect();
                let _ = write!(s, ": {}{}", l.join(" | "), if opts.len() > 50 { format!(" | ... {} more", opts.len() - 50) } else { String::new() });
            }
            "textbox" | "searchbox" | "spinbutton" | "slider" if matches!(tag, "input" | "textarea") => {
                let v = f.map(|f| f.value.clone()).or_else(|| d.attr(n, "value").map(String::from)).unwrap_or_default();
                if !v.is_empty() {
                    let secret = d.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("password"));
                    let _ = write!(s, ": {}", if secret { "(filled)".into() } else { clip(&squash(&v), 200) });
                }
            }
            _ if self.editor(n) => { let t = self.text(n); if !t.is_empty() { let _ = write!(s, ": {}", clip(&t, 2000)); } }
            "link" => { let _ = write!(s, " -> {}", clip(d.attr(n, "href").unwrap_or(""), 200)); }
            "iframe" | "frame" => { let _ = write!(s, " -> {}", clip(d.attr(n, "src").unwrap_or(""), 200)); }
            _ => {}
        }
        s
    }
    fn visit(&mut self, n: NodeId, depth: usize, nest: usize) {
        let d = self.doc;
        match &d.node(n).data {
            NodeData::Text(t) => { if !self.mute(n) { self.line.push_str(t) } return; }
            NodeData::Document => return self.kids(n, depth, nest),
            NodeData::Element { .. } => {}
            _ => return,
        }
        if self.skip(n) { return; }
        // Very deep trees would overflow the stack: take the rest as plain text.
        if nest > 400 { let t = self.text(n); self.line.push_str(&t); return; }
        let tag = d.tag(n);
        let Some(role) = self.role(n).filter(|_| !self.unseen(n)).map(String::from) else {
            let block = is_block(tag);
            if block { self.flush(depth); }
            self.kids(n, depth, nest);
            if block { self.flush(depth); }
            return;
        };
        self.flush(depth);
        let acts = self.acts(n);
        let holds_actions = !matches!(tag, "select" | "input" | "textarea") && !self.editor(n) && self.flat.below(d, n).any(|c| d.is_element(c) && self.acts(c) && !self.skip(c) && !self.unseen(c));
        let container = !matches!(role.as_str(), "heading" | "image" | "iframe" | "frame") && !acts;
        if container {
            let before = self.out.len();
            let head = match role.as_str() { "listitem" | "row" | "list" | "table" => role.clone(), _ => format!("{role}{}", d.attr(n, "aria-label").map(|l| format!(" \"{}\"", squash(l))).unwrap_or_default()) } + &self.states(n, &role);
            // Short items without actions fit on one line.
            if matches!(role.as_str(), "listitem" | "row") && !holds_actions && !self.flat.below(d, n).any(|c| matches!(d.tag(c), "ul" | "ol" | "table" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "img")) {
                let t = if role == "row" { d.children(n).filter(|&c| d.is_element(c) && !self.skip(c)).map(|c| self.text(c)).collect::<Vec<_>>().join(" | ") } else { self.text(n) };
                if !t.is_empty() { self.emit(depth, &format!("{head}: {t}")); }
                return;
            }
            self.emit(depth, &format!("{head}:"));
            let after = self.out.len();
            self.kids(n, depth + 1, nest);
            self.flush(depth + 1);
            if self.out.len() == after && !self.truncated { self.out.truncate(before); }
            return;
        }
        let mut s = self.describe(n, &role, acts || matches!(role.as_str(), "iframe" | "frame"));
        if let Some(w) = self.notes.get(&n) { let _ = write!(s, " [not complete: {w}]"); }
        self.emit(depth, &s);
        for l in self.frames.remove(&n).unwrap_or_default().lines() {
            if self.out.len() + l.len() > self.max { self.truncated = true; break; }
            let _ = writeln!(self.out, "{:w$}{l}", "", w = (depth + 1).min(20) * 2);
        }
        if holds_actions { self.kids(n, depth + 1, nest); self.flush(depth + 1); }
    }
}

/// What `search` looks for. All given parts must fit; text compares without case.
#[derive(Default)]
pub struct Query { pub role: Option<String>, pub name: Option<String>, pub text: Option<String>, pub only_active: bool, pub limit: usize }
fn holds(hay: &str, needle: &str) -> bool { hay.to_lowercase().contains(&squash(needle).to_lowercase()) }
/// One line with a ref for every element that fits.
pub fn search(view: &mut PageView, generation: u64, base: NodeId, fields: Vec<FieldState>, q: &Query) -> Vec<String> {
    let view: &PageView = view;
    let w = walk(view.doc, generation, fields, Limits { max_bytes: usize::MAX, base, ..Default::default() }, styles(view));
    let d = w.doc;
    let mut out = vec![];
    let mut n = w.flat.after(d, DOC, DOC, true);
    while n != NIL && out.len() < q.limit {
        if !d.is_element(n) { n = w.flat.after(d, n, DOC, true); continue; }
        if w.skip(n) { n = w.flat.after(d, n, DOC, false); continue; }
        if let Some(t) = &q.text {
            // the innermost element whose text holds it
            let own = squash(&w.text(n));
            if !holds(&own, t) { n = w.flat.after(d, n, DOC, false); continue; }
            let some = |c: NodeId| (c != NIL).then_some(c);
            let deeper = std::iter::successors(some(w.flat.child(d, n)), |&c| some(w.flat.next(d, c))).any(|c| d.is_element(c) && !w.skip(c) && holds(&w.text(c), t));
            if !deeper { out.push(format!("{} [ref={}]: {}", w.role(n).unwrap_or(d.tag(n)), make_ref(generation, base + n), clip(&own, 300))); n = w.flat.after(d, n, DOC, false); continue; }
        } else if let Some(role) = w.role(n).filter(|_| !w.unseen(n)) {
            let same = |r: &str| role.eq_ignore_ascii_case(r) || (r.eq_ignore_ascii_case("img") && role == "image");
            if q.role.as_deref().is_none_or(same) && (!q.only_active || w.acts(n)) && q.name.as_deref().is_none_or(|x| holds(&w.name(n), x)) { out.push(w.describe(n, role, true)); }
        }
        n = w.flat.after(d, n, DOC, true);
    }
    out
}
/// Forms with their fields as JSON; fields outside of forms come last with "form": null.
/// `at`: the number at which the nodes of the frame start.
pub fn forms(view: &mut PageView, generation: u64, at: NodeId, fields: Vec<FieldState>) -> Vec<Value> {
    let view: &PageView = view;
    let w = walk(view.doc, generation, fields, Limits { max_bytes: usize::MAX, ..Default::default() }, styles(view));
    let d = w.doc;
    let base = url::Url::parse(&view.url).ok();
    let field = |n: NodeId| {
        let tag = d.tag(n);
        let kind = match tag { "input" => d.attr(n, "type").unwrap_or("text").to_ascii_lowercase(), "button" => d.attr(n, "type").unwrap_or("submit").to_ascii_lowercase(), t => t.to_string() };
        let mut v = json!({"ref": make_ref(generation, at + n), "type": kind, "name": d.attr(n, "name").unwrap_or(""), "label": w.name(n), "required": d.attr(n, "required").is_some()});
        if let Some(f) = w.fields.get(&n) {
            if f.disabled { v["disabled"] = true.into(); }
            if matches!(kind.as_str(), "checkbox" | "radio") { v["checked"] = f.checked.into(); }
            v["value"] = if kind == "password" && !f.value.is_empty() { "(filled)".into() } else { clip(&f.value, 500).into() };
        }
        if tag == "select" {
            v["options"] = d.descendants(n).filter(|&o| d.tag(o) == "option").take(200).map(|o| { let t = squash(&d.text_content(o)); json!({"value": d.attr(o, "value").unwrap_or(&t), "label": t}) }).collect();
        }
        v
    };
    let is_field = |n: NodeId| matches!(d.tag(n), "input" | "select" | "textarea" | "button");
    let (mut out, mut inside) = (vec![], std::collections::HashSet::new());
    for f in d.descendants_deep().filter(|&n| d.tag(n) == "form") {
        let l: Vec<NodeId> = d.descendants(f).filter(|&n| is_field(n)).collect();
        inside.extend(l.iter().copied());
        let action = d.attr(f, "action").unwrap_or("");
        out.push(json!({"form": make_ref(generation, at + f), "id": d.attr(f, "id"), "name": d.attr(f, "name"), "method": d.attr(f, "method").unwrap_or("get").to_ascii_lowercase(),
            "action": base.as_ref().and_then(|b| b.join(action).ok()).map_or(action.to_string(), |u| u.to_string()), "fields": l.into_iter().map(field).collect::<Vec<_>>()}));
    }
    let loose: Vec<Value> = d.descendants_deep().filter(|&n| is_field(n) && !inside.contains(&n)).map(field).collect();
    if !loose.is_empty() { out.push(json!({"form": null, "fields": loose})); }
    out
}
pub fn details(view: &mut PageView, generation: u64, base: NodeId, fields: Vec<FieldState>, n: NodeId) -> Value {
    let view: &PageView = view;
    let w = walk(view.doc, generation, fields, Limits { max_bytes: usize::MAX, ..Default::default() }, styles(view));
    let d = w.doc;
    let attributes: serde_json::Map<String, Value> = match &d.node(n).data { NodeData::Element { attrs, .. } => attrs.iter().map(|a| (a.name.local.to_string(), a.value.to_string().into())).collect(), _ => Default::default() };
    let rect = layout_provider().and_then(|l| l.rects(view).get(&n).copied());
    let shown = layout_provider().and_then(|l| l.computed(view, n, "display")).is_none_or(|v| v != "none");
    json!({"ref": make_ref(generation, base + n), "selector": rl_agent::css_path(d, n), "tag": d.tag(n), "role": w.role(n), "name": clip(&w.name(n), 300), "text": clip(&w.text(n), 1000),
        "attributes": attributes, "value": w.fields.get(&n).map(|f| if d.attr(n, "type") == Some("password") && !f.value.is_empty() { "(filled)".into() } else { f.value.clone() }),
        "box": rect.map(|r| json!({"x": r[0], "y": r[1], "width": r[2], "height": r[3]})), "visible": shown && rect.is_some_and(|r| r[2] > 0.0 && r[3] > 0.0),
        "children": d.children(n).filter(|&c| d.is_element(c)).count()})
}

/// Keep the first `depth` levels of an outline indented by two spaces.
pub fn levels(s: &str, depth: usize) -> String {
    s.lines().filter(|l| (l.len() - l.trim_start().len()) / 2 < depth).fold(String::new(), |mut o, l| { o.push_str(l); o.push('\n'); o })
}
/// Lines that went ("- ") and came ("+ ") between two outlines.
pub fn delta(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let (minus, plus) = (|l: &&str| format!("- {l}"), |l: &&str| format!("+ {l}"));
    // Too different for the exact way: say it as one block.
    if a.len().saturating_mul(b.len()) > 4_000_000 { return a.iter().map(minus).chain(b.iter().map(plus)).collect(); }
    let w = b.len() + 1;
    let mut len = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() { for j in (0..b.len()).rev() {
        len[i * w + j] = if a[i] == b[j] { len[(i + 1) * w + j + 1] + 1 } else { len[(i + 1) * w + j].max(len[i * w + j + 1]) };
    } }
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] { i += 1; j += 1; }
        else if j == b.len() || (i < a.len() && len[(i + 1) * w + j] >= len[i * w + j + 1]) { out.push(minus(&a[i])); i += 1; }
        else { out.push(plus(&b[j])); j += 1; }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delta_names_changed_lines_only() {
        assert_eq!(delta("a\nb\nc\nd", "a\nx\nc\nd\ne"), ["- b", "+ x", "+ e"]);
        assert!(delta("a\nb", "a\nb").is_empty());
        assert_eq!(delta("", "a"), ["+ a"]);
        assert_eq!(levels("a\n  b\n    c\nd", 2), "a\n  b\nd\n");
    }
    struct B(Document);
    impl B {
        fn el(&mut self, p: NodeId, tag: &str, at: &[(&str, &str)], text: &str) -> NodeId {
            let e = self.0.create_element(tag);
            for (k, v) in at { self.0.set_attr(e, k, v); }
            if !text.is_empty() { let t = self.0.create_text(text); self.0.append(e, t); }
            self.0.append(p, e);
            e
        }
    }
    #[test]
    fn outline() {
        let mut b = B(Document::new());
        let html = b.el(DOC, "html", &[], "");
        let body = b.el(html, "body", &[], "");
        b.el(body, "h1", &[], " Hello\n world ");
        b.el(body, "script", &[], "var x");
        let p = b.el(body, "p", &[], "Some ");
        b.el(p, "b", &[], "bold");
        let a = b.el(body, "a", &[("href", "/x")], "Next");
        b.el(body, "div", &[("style", "display: none")], "secret");
        b.el(body, "label", &[("for", "q")], "Search");
        let i = b.el(body, "input", &[("id", "q")], "");
        let c = b.el(body, "input", &[("type", "checkbox"), ("name", "ok")], "");
        let s = render_doc(&b.0, DOC, 3, vec![FieldState { node: i, value: "typed".into(), ..Default::default() }, FieldState { node: c, checked: true, ..Default::default() }], Limits { max_bytes: 10_000, ..Default::default() }, Box::new(|_| None));
        assert_eq!(s, format!("- heading \"Hello world\" [level=1]\n- Some bold\n- link \"Next\" [ref=s3e{a}] -> /x\n- Search\n- textbox \"Search\" [ref=s3e{i}]: typed\n- checkbox \"ok\" [ref=s3e{c}] [checked]\n"));
        let f = b.el(body, "iframe", &[("src", "/f")], "");
        let s = render_doc(&b.0, DOC, 3, vec![], Limits { max_bytes: 10_000, base: 2 << 24, frames: [(f, "- button \"go\"\n  - x\n".to_string())].into(), notes: [(f, "HTTP 404".to_string())].into() }, Box::new(|_| None));
        assert!(s.ends_with(&format!("- iframe [ref=s3e{}] -> /f [not complete: HTTP 404]\n  - button \"go\"\n    - x\n", (2 << 24) + f)), "{s}");
        let s = render_doc(&b.0, DOC, 3, vec![], Limits { max_bytes: 50, ..Default::default() }, Box::new(|_| None));
        assert!(s.contains("cut:"));
    }
    #[test]
    fn states_of_parts() {
        let d = rl_dom::parse_document("<button aria-expanded=false>Menu<button aria-expanded=true aria-pressed=true aria-current=false>B</button><div role=tab aria-selected=true aria-disabled=true>T</div><div role=checkbox aria-checked=mixed>C</div><div role=switch aria-checked=true>S</div><input type=checkbox checked aria-label=X><input required readonly aria-invalid=true aria-label=I><a href=/ aria-current=page>L</a><ul><li aria-current=step>two</ul><details><summary>D</summary></details><details open><summary>E</summary></details>", true);
        let s = render_doc(&d, DOC, 1, vec![], Limits { max_bytes: 10_000, ..Default::default() }, Box::new(|_| None));
        let line = |w: &str| { let l = s.lines().find(|l| l.contains(w)).unwrap_or_else(|| panic!("{w} in {s}")); l.split("] ").skip(1).collect::<Vec<_>>().join("] ") };
        for (w, want) in [("\"Menu\"", "[collapsed]"), ("\"B\"", "[pressed] [expanded]"), ("\"T\"", "[disabled] [selected]"), ("\"C\"", "[partly checked]"), ("\"S\"", "[checked]"), ("\"X\"", "[checked]"), ("\"I\"", "[required] [readonly] [invalid]"), ("\"L\"", "[current] -> /"), ("\"D\"", "[collapsed]"), ("\"E\"", "[expanded]")] { assert_eq!(line(w), want, "{s}"); }
        assert!(s.contains("- listitem [current]: two"), "{s}");
    }
    #[test]
    fn refs_expire() {
        assert_eq!(parse_ref("s2e15", 2).unwrap(), 15);
        assert!(parse_ref("s2e15", 3).unwrap_err().to_string().contains("expired"));
        for bad in ["15", "e15", "s1", "se", "s1e-4"] { assert!(parse_ref(bad, 1).is_err()); }
        let mut b = B(Document::new());
        let html = b.el(DOC, "html", &[], "");
        assert!(attached(&b.0, html));
        b.0.detach(html);
        assert!(!attached(&b.0, html) && !attached(&b.0, 999));
    }
    #[test]
    fn deep_tree_does_not_overflow() {
        let mut b = B(Document::new());
        let mut p = b.el(DOC, "html", &[], "");
        for _ in 0..50_000 { p = b.el(p, "div", &[], ""); }
        b.el(p, "p", &[], "deep");
        assert!(render_doc(&b.0, DOC, 1, vec![], Limits { max_bytes: 1000, ..Default::default() }, Box::new(|_| None)).contains("deep"));
    }
}
