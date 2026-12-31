//! Read-only views of a page: text, markdown, links, assets, structured data, semantic tree; and `strip`.
//! Every pass is iterative (page depth can't overflow the stack) and linear in page size.
mod data;
mod drawn;
mod flat;
mod frames;
mod markdown;
mod strip;
mod text;
mod tree;
mod visible;
pub use data::{assets, links, links_in, links_with, structured_data, structured_data_in};
pub use drawn::{Drawn, drawn};
pub use flat::Flat;
pub use frames::{Frames, frames_in};
pub use markdown::{to_markdown, to_markdown_with};
pub use strip::{MODES as STRIP_MODES, strip, strip_in};
pub use text::{to_text, to_text_with};
pub use visible::{Look, Shown, Unveiled, Veil, overruled, unveil, unveiled, visible};
pub use tree::{Containers, InteractiveElement, Live, LiveField, TreeOptions, interactive_elements, interactive_elements_in, semantic_tree, semantic_tree_of, semantic_tree_text, semantic_tree_text_of};

use crate::{DOC, Document, NIL, NodeData, NodeId};
use url::Url;

pub(crate) trait Visitor {
    /// Returns true to visit the children; `leave` runs only then.
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool;
    fn leave(&mut self, doc: &Document, id: NodeId);
}
/// Depth-first walk over the tree as it is drawn, see `Flat`. `leave` is called for elements around a shadow tree, not for its root.
pub(crate) fn walk<V: Visitor>(doc: &Document, root: NodeId, v: &mut V) { walk_in(doc, &mut Flat::at(doc, root), root, v) }
pub(crate) fn walk_in<V: Visitor>(doc: &Document, flat: &mut Flat, root: NodeId, v: &mut V) {
    let mut cur = root;
    loop {
        if v.enter(doc, cur) {
            let s = flat::shadow_of(doc, cur); if s != NIL { flat.add(doc, cur, s) }
            let c = flat.child(doc, cur);
            if c != NIL { cur = c; continue; }
            v.leave(doc, cur);
        }
        loop {
            if cur == root { return; }
            let n = flat.next(doc, cur);
            if n != NIL { cur = n; break; }
            // the top of the walk can be a shadow root, which `up` steps over
            if doc.node(cur).parent == root && matches!(doc.node(root).data, NodeData::ShadowRoot { .. }) { return; }
            cur = flat.up(doc, cur);
            if cur == NIL { return; }
            v.leave(doc, cur);
        }
    }
}

/// Elements that never render as text.
pub(crate) fn is_unrendered(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "template" | "noscript" | "head" | "title" | "meta" | "link" | "base" | "datalist" | "noembed" | "noframes" | "param" | "source" | "track")
}
/// How a part of an SVG picture is read: only the words in `<text>` and in foreign content are drawn.
pub(crate) enum Drawing { /** nothing in it shows by itself */ Skip, /** a `<text>`, a line of its own */ Line, Other }
pub(crate) fn drawing(doc: &Document, id: NodeId) -> Drawing {
    match &doc.node(id).data {
        NodeData::Text(_) => { let p = doc.node(id).parent; if p != NIL && is_svg(doc, p) && !matches!(doc.tag(p), "text" | "tspan" | "textPath" | "a") { Drawing::Skip } else { Drawing::Other } }
        _ if !is_svg(doc, id) => Drawing::Other,
        _ => match doc.tag(id) { "text" => Drawing::Line, "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "desc" | "metadata" => Drawing::Skip, _ => Drawing::Other },
    }
}
fn is_svg(doc: &Document, id: NodeId) -> bool { matches!(&doc.node(id).data, NodeData::Element { name, .. } if name.ns == html5ever::ns!(svg)) }
pub(crate) fn is_block(tag: &str) -> bool {
    matches!(tag, "div" | "p" | "section" | "article" | "main" | "header" | "footer" | "nav" | "aside" | "ul" | "ol" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        | "table" | "tr" | "thead" | "tbody" | "tfoot" | "caption" | "dl" | "dt" | "dd" | "blockquote" | "pre" | "form" | "fieldset" | "legend" | "figure" | "figcaption"
        | "address" | "details" | "summary" | "hr" | "body" | "html" | "hgroup" | "dialog" | "menu" | "center" | "option" | "optgroup" | "search" | "dir")
}
pub(crate) fn style_hides(style: &str) -> bool { style.len() > 10 && style.split(';').any(style_hides_one) }
fn style_hides_one(d: &str) -> bool {
    d.split_once(':').is_some_and(|(k, v)| {
        let v = v.trim().split([' ', '!']).next().unwrap_or("");
        let k = k.trim();
        (k.eq_ignore_ascii_case("display") && v.eq_ignore_ascii_case("none")) || (k.eq_ignore_ascii_case("visibility") && (v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse"))) || (k.eq_ignore_ascii_case("content-visibility") && v.eq_ignore_ascii_case("hidden"))
    })
}
/// The nodes below `root` without the hidden parts, for output that takes the text of an element as it is.
pub(crate) fn shown_in(doc: &Document, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let mut at = root;
    std::iter::from_fn(move || { at = doc.next_in(at, root); while at != NIL && doc.is_element(at) && is_hidden(doc, at) { at = doc.next_skip(at, root); } (at != NIL).then_some(at) })
}
/// Hidden by the `hidden` attribute, an inline style, or a `<dialog>` or popover that is not open.
pub(crate) fn is_hidden(doc: &Document, id: NodeId) -> bool {
    if !doc.cut.is_empty() && doc.cut.contains(&id) { return true; }
    let attrs = doc.attrs(id);
    if doc.tag(id) == "dialog" && doc.attr(id, "open").is_none() { return true; }
    attrs.iter().any(|a| match &*a.name.local { "hidden" => !a.value.eq_ignore_ascii_case("until-found"), "style" => style_hides(&a.value), "popover" => closed_popover(doc, id), _ => false })
}
fn closed_popover(doc: &Document, id: NodeId) -> bool { doc.attr(id, "popover").is_some() && doc.state(id) & crate::node::state::POPOVER_OPEN == 0 }
#[inline] pub(crate) fn is_ws(b: u8) -> bool { matches!(b, b' ' | b'\n' | b'\t' | b'\r' | 0x0c) }
/// Collapses whitespace, trims the ends.
pub(crate) fn squash(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for w in s.split_ascii_whitespace() { if !o.is_empty() { o.push(' ') } o.push_str(w); }
    o
}
/// Document base: the first `<base href>`, resolved against the page address. Browsers take one in the body, too.
pub fn base_of(doc: &Document, base: Option<&Url>) -> Option<Url> {
    let href = doc.descendants(DOC).find_map(|n| if doc.tag(n) == "base" { doc.attr(n, "href") } else { None });
    href.and_then(|h| match base { Some(b) => b.join(h.trim()), None => Url::parse(h.trim()) }.ok()).or_else(|| base.cloned())
}
/// `href` as a full address, or as it is when that is not possible.
pub fn absolute(base: Option<&Url>, href: &str) -> String {
    let h = href.trim();
    match base { Some(b) => b.join(h).map(String::from), None => Url::parse(h).map(String::from) }.unwrap_or_else(|_| h.to_string())
}
/// First element in the document with this tag, NIL if none.
pub(crate) fn body_or_doc(doc: &Document) -> NodeId {
    let html = doc.document_element();
    if html == NIL { return DOC; }
    doc.children(html).find(|&c| doc.tag(c) == "body").unwrap_or(html)
}

#[cfg(test)]
mod tests;
