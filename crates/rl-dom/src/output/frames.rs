//! Child frames in text and Markdown. Their text comes from outside, one entry per iframe or frame element.
use super::*;

/// Text of child frames by their element
pub type Frames = rustc_hash::FxHashMap<NodeId, String>;
struct Find(Vec<NodeId>);
impl Visitor for Find {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        let tag = match &doc.node(id).data { NodeData::Element { name, .. } => &*name.local, NodeData::Document | NodeData::Fragment | NodeData::ShadowRoot { .. } => return true, _ => return false };
        if is_unrendered(tag) || is_hidden(doc, id) { return false; }
        if matches!(tag, "iframe" | "frame") { if !tiny(doc, id) { self.0.push(id) } return false; }
        !matches!(tag, "svg" | "object" | "video" | "audio" | "canvas" | "textarea" | "select" | "math")
    }
    fn leave(&mut self, _: &Document, _: NodeId) {}
}
/// A frame of at most one pixel is there to count visitors, not to be read.
fn tiny(doc: &Document, id: NodeId) -> bool {
    let size = |k: &str| {
        let css = doc.attr(id, "style").and_then(|s| s.split(';').filter_map(|d| d.split_once(':')).filter(|d| d.0.trim().eq_ignore_ascii_case(k)).last().map(|d| d.1));
        let v = css.or(doc.attr(id, k))?.trim(); let n = v.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
        if matches!(v[n..].split('!').next().unwrap_or("").trim(), "" | "px") { v[..n].parse::<f32>().ok() } else { None }
    };
    let (w, h) = (size("width"), size("height"));
    w == Some(0.0) || h == Some(0.0) || (w.is_some_and(|w| w <= 1.0) && h.is_some_and(|h| h <= 1.0))
}
/// The iframe and frame elements whose content a reader sees, in document order.
pub fn frames_in(doc: &Document, root: NodeId) -> Vec<NodeId> {
    let seen = visible(doc, root, None, false); let doc = seen.as_ref().unwrap_or(doc);
    let mut f = Find(vec![]); walk(doc, root, &mut f); f.0
}
