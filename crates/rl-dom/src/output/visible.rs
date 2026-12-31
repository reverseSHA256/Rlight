//! `visibility:hidden` hides an element but not its children that are visible again, and a style sheet can overrule
//! the style attribute. The output passes leave out whatever the style attribute hides, so for the few pages where
//! that is wrong they get a copy of the document in which only the hidden parts are gone.
use super::*;

/// What the style sheets make of an element
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown { /** `display:none` */ pub gone: bool, /** `visibility` is not `visible` */ pub hidden: bool }
pub type Look<'a> = &'a dyn Fn(NodeId) -> Option<Shown>;
/// Elements that a rule of a style sheet may hide, and what all rules together make of an element
pub struct Veil<'a> { pub marks: rustc_hash::FxHashSet<NodeId>, pub look: Box<dyn Fn(NodeId) -> Option<Shown> + 'a> }

enum Do { /** Drop what hides it */ Show, /** Only its children count */ Open, /** Empty table cell */ Cell, Drop, Blank }
struct Plan<'a> { look: Option<Look<'a>>, marks: Option<&'a rustc_hash::FxHashSet<NodeId>>, cells: bool, need: bool, /** more to do than to leave out what style sheets hide */ copy: bool, /** node, hidden, something visible inside, hidden by a style sheet alone */ stack: Vec<(NodeId, bool, bool, bool)>, acts: Vec<(NodeId, Do)> }

/// Does the style attribute say `display:none`, and is `visibility` hidden in it? None: it says nothing about it. The last one counts.
fn inline(doc: &Document, id: NodeId) -> (Option<bool>, Option<bool>) {
    let mut r = (None, None);
    for d in doc.attr(id, "style").unwrap_or("").split(';') { if let Some((k, v)) = d.split_once(':') {
        let v = v.trim().split([' ', '!']).next().unwrap_or("");
        if k.trim().eq_ignore_ascii_case("display") { r.0 = Some(v.eq_ignore_ascii_case("none")) }
        else if k.trim().eq_ignore_ascii_case("visibility") { if v.eq_ignore_ascii_case("visible") || v.eq_ignore_ascii_case("initial") { r.1 = Some(false) } else if v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse") { r.1 = Some(true) } }
    } }
    r
}
impl Visitor for Plan<'_> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        let inside = self.stack.last().map(|s| s.1);
        match &doc.node(id).data {
            NodeData::Text(t) => { if inside == Some(true) && !t.bytes().all(is_ws) { self.acts.push((id, Do::Blank)) } return false; }
            NodeData::Element { name, .. } if is_unrendered(&name.local) => return false,
            NodeData::Element { .. } => {}
            NodeData::Comment(_) | NodeData::Pi { .. } | NodeData::Doctype { .. } => return false,
            _ => return true,
        }
        if !doc.cut.is_empty() && doc.cut.contains(&id) { if inside.is_some() { self.acts.push((id, Do::Drop)) } return false; }
        let marked = is_hidden(doc, id); let veiled = !marked && self.marks.is_some_and(|m| m.contains(&id));
        if inside.is_none() && !marked && !veiled { return true; }
        let s = self.look.and_then(|l| l(id)).unwrap_or_else(|| {
            let (none, vis) = inline(doc, id);
            // `display` in the style attribute wins over the `hidden` attribute
            let closed = || doc.attr(id, "hidden").is_some_and(|v| !v.eq_ignore_ascii_case("until-found")) || (doc.tag(id) == "dialog" && doc.attr(id, "open").is_none()) || closed_popover(doc, id) || doc.attr(id, "style").is_some_and(|s| s.split(';').any(|d| d.contains("content-") && style_hides_one(d)));
            Shown { gone: none.unwrap_or_else(closed), hidden: vis.unwrap_or(inside == Some(true)) }
        });
        if s.gone { if inside.is_some() || veiled { self.acts.push((id, Do::Drop)); self.need |= inside.is_none(); } return false; }
        if !s.hidden && marked { self.acts.push((id, Do::Show)); self.need |= inside.is_none(); self.copy = true; }
        if inside.is_some() || s.hidden { self.stack.push((id, s.hidden, false, veiled)) }
        true
    }
    fn leave(&mut self, doc: &Document, id: NodeId) {
        if self.stack.last().is_none_or(|s| s.0 != id) { return; }
        let (_, hidden, open, veiled) = self.stack.pop().unwrap();
        let cell = hidden && !open && self.cells && matches!(doc.tag(id), "td" | "th");
        if hidden { self.acts.push((id, if open { Do::Open } else if cell { Do::Cell } else { Do::Drop })) }
        self.copy |= hidden && open || cell;
        match self.stack.last_mut() { Some(up) => up.2 |= open || !hidden, None => self.need |= open || cell || veiled }
    }
}
fn plan(doc: &Document, root: NodeId, look: Option<Look>, marks: Option<&rustc_hash::FxHashSet<NodeId>>, cells: bool) -> Option<(Vec<(NodeId, Do)>, bool)> {
    if marks.is_none_or(|m| m.is_empty()) && !hides(doc) { return None; }
    let mut p = Plan { look, marks, cells, need: false, copy: false, stack: vec![], acts: vec![] };
    walk(doc, root, &mut p);
    p.need.then_some((p.acts, p.copy))
}
fn apply(doc: &mut Document, root: NodeId, acts: Vec<(NodeId, Do)>, rename: bool) {
    for (n, a) in acts {
        match a {
            Do::Drop => { if n != root { doc.detach(n) } continue; }
            Do::Blank => { if let NodeData::Text(t) = &mut doc.node_mut(n).data { *t = " ".into() } continue; }
            Do::Cell => while doc.node(n).first != NIL { let c = doc.node(n).first; doc.detach(c) },
            Do::Show => if doc.tag(n) == "dialog" { doc.set_attr(n, "open", "") },
            Do::Open if rename => {
                let tag = doc.tag(n);
                if !matches!(tag, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "ul" | "ol" | "html" | "body") {
                    let to = if is_block(tag) { "div" } else { "span" };
                    if let NodeData::Element { name, attrs, .. } = &mut doc.node_mut(n).data { name.local = to.into(); attrs.clear() }
                }
            }
            Do::Open => {}
        }
        for a in ["hidden", "popover"] { if doc.attr(n, a).is_some() { doc.remove_attr(n, a) } }
        if let Some(s) = doc.attr(n, "style").filter(|s| style_hides(s)) { let s = s.split(';').filter(|d| !style_hides_one(d)).collect::<Vec<_>>().join(";"); doc.set_attr(n, "style", &s) }
    }
}
/// Does any element have an attribute that hides it?
fn hides(doc: &Document) -> bool {
    doc.nodes.iter().any(|n| matches!(&n.data, NodeData::Element { attrs, .. } if attrs.iter().any(|a| match &*a.name.local { "style" => style_hides(&a.value), "hidden" | "popover" => true, _ => false })))
}
/// Could these style sheets show something that a style attribute hides?
pub fn overruled<'a>(doc: &Document, sheets: impl Iterator<Item = &'a str>) -> bool {
    let (mut none, mut vis) = (false, false);
    for n in &doc.nodes { if let NodeData::Element { attrs, .. } = &n.data { for a in attrs { if &*a.name.local == "style" && style_hides(&a.value) { if a.value.to_ascii_lowercase().contains("visibility") { vis = true } else { none = true } } } } }
    let forced = |s: &str| s.split("display").skip(1).any(|r| r[..r.find([';', '}']).unwrap_or(r.len())].split_once('!').is_some_and(|(v, _)| v.trim_start().starts_with(':') && !v.contains("none")));
    (none || vis) && sheets.into_iter().any(|s| (vis && s.contains("visibility")) || (none && forced(s)))
}
/// A copy without the hidden parts, or None when the passes get it right by themselves. `look`: what the style sheets
/// say; without it only the style attributes count. `cells`: a hidden cell stays, empty, so that columns do not move.
pub fn visible(doc: &Document, root: NodeId, look: Option<Look>, cells: bool) -> Option<Document> {
    let acts = plan(doc, root, look, None, cells)?.0;
    let mut d = doc.clone();
    apply(&mut d, root, acts, true);
    Some(d)
}
/// What to read instead of the document: itself without some elements (`Document::cut`), or a copy
pub enum Unveiled { Cut(rustc_hash::FxHashSet<NodeId>), Copy(Box<Document>) }
/// `visible` for pages whose style sheets hide something.
pub fn unveiled(doc: &Document, root: NodeId, v: &Veil, cells: bool) -> Option<Unveiled> {
    let (acts, copy) = plan(doc, root, Some(&*v.look), Some(&v.marks), cells)?;
    if !copy { return Some(Unveiled::Cut(acts.into_iter().filter(|a| matches!(a.1, Do::Drop) && a.0 != root).map(|a| a.0).collect())) }
    let mut d = doc.clone();
    apply(&mut d, root, acts, true);
    Some(Unveiled::Copy(Box::new(d)))
}
/// The same for HTML output: the elements keep their names.
pub fn unveil(doc: &Document, root: NodeId, v: &Veil) -> Option<Document> {
    let acts = plan(doc, root, Some(&*v.look), Some(&v.marks), false)?.0;
    let mut d = doc.clone();
    apply(&mut d, root, acts, false);
    Some(d)
}
/// The same on the document itself; the elements keep their names.
pub(super) fn keep_visible(doc: &mut Document, root: NodeId) { if let Some((a, _)) = plan(doc, root, None, None, false) { apply(doc, root, a, false) } }
