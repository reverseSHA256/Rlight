//! The tree as it is drawn: a host shows its shadow tree, a slot shows the children of the host that belong to it.
//! Children of a host without a slot, and what stands in a slot that is filled, are not drawn.
use super::*;
use rustc_hash::FxHashMap;

/// The slots of the shadow trees that were added. Empty, and without cost, on pages without shadow trees.
#[derive(Default)]
pub struct Flat { /** filled slot -> its first node */ first: FxHashMap<NodeId, NodeId>, /** node in a slot -> the slot, and the next node in it */ held: FxHashMap<NodeId, (NodeId, NodeId)>, /** every shadow tree is in it */ whole: bool, /** children of a host that no slot shows come behind its shadow tree */ pub(super) rest: bool }
impl Flat {
    /// With every shadow tree of the document.
    pub fn of(doc: &Document) -> Self { let mut f = Flat::default(); for n in doc.descendants_deep() { let s = shadow_of(doc, n); if s != NIL { f.add(doc, n, s) } } f.whole = true; f }
    /// For a walk that starts at `root`: only the tree around it, `add` does the rest.
    pub(super) fn at(doc: &Document, root: NodeId) -> Self {
        let mut f = Flat::default(); let mut n = root;
        while n != DOC && n != NIL { if let NodeData::ShadowRoot { host, .. } = doc.node(n).data { f.add(doc, host, n); break } n = doc.node(n).parent }
        f
    }
    pub(super) fn add(&mut self, doc: &Document, host: NodeId, shadow: NodeId) {
        if self.whole || doc.node(host).first == NIL { return }
        let mut slots: FxHashMap<&str, NodeId> = FxHashMap::default(); // the first one of a name gets the nodes
        for s in doc.descendants(shadow) { if doc.tag(s) == "slot" { slots.entry(doc.attr(s, "name").unwrap_or("")).or_insert(s); } }
        if slots.is_empty() { return }
        let mut last: FxHashMap<NodeId, NodeId> = FxHashMap::default();
        for c in doc.children(host) {
            let name = match &doc.node(c).data { NodeData::Element { .. } => doc.attr(c, "slot").unwrap_or(""), NodeData::Text(_) => "", _ => continue };
            let Some(&s) = slots.get(name) else { continue };
            match last.insert(s, c) { Some(p) => { self.held.insert(p, (s, c)); } None => { self.first.insert(s, c); } }
            self.held.insert(c, (s, NIL));
        }
    }
    pub fn child(&self, doc: &Document, n: NodeId) -> NodeId {
        let s = shadow_of(doc, n);
        if s != NIL { let c = doc.node(s).first; return if c == NIL && self.rest { self.unheld(doc, doc.node(n).first) } else { c } }
        if let Some(&c) = self.first.get(&n) { return c }
        doc.node(n).first
    }
    pub fn next(&self, doc: &Document, n: NodeId) -> NodeId {
        if let Some(h) = self.held.get(&n) { return h.1 }
        let x = doc.node(n); if !self.rest || x.parent == NIL { return x.next }
        if let NodeData::ShadowRoot { host, .. } = doc.node(x.parent).data && x.next == NIL { return self.unheld(doc, doc.node(host).first) }
        if shadow_of(doc, x.parent) != NIL { self.unheld(doc, x.next) } else { x.next }
    }
    fn unheld(&self, doc: &Document, mut n: NodeId) -> NodeId { while n != NIL && self.held.contains_key(&n) { n = doc.node(n).next } n }
    /// The element around it; NIL also above the root of a shadow tree without a host.
    pub fn up(&self, doc: &Document, n: NodeId) -> NodeId {
        if let Some(h) = self.held.get(&n) { return h.0 }
        let p = doc.node(n).parent; if p == NIL { return NIL }
        if let NodeData::ShadowRoot { host, .. } = doc.node(p).data { host } else { p }
    }
    /// A child of a host without a slot, or what stands in a slot that is filled: not drawn.
    pub fn lost(&self, doc: &Document, n: NodeId) -> bool { let p = doc.node(n).parent; p != NIL && !self.held.contains_key(&n) && (shadow_of(doc, p) != NIL || self.first.contains_key(&p)) }
    /// The next node of the tree below `root` in document order; `inside`: false skips what is below `n`. NIL at the end.
    pub fn after(&self, doc: &Document, mut n: NodeId, root: NodeId, inside: bool) -> NodeId {
        if inside { let c = self.child(doc, n); if c != NIL { return c } }
        while n != root && n != NIL { let x = self.next(doc, n); if x != NIL { return x } n = self.up(doc, n) }
        NIL
    }
    pub fn below<'a>(&'a self, doc: &'a Document, root: NodeId) -> impl Iterator<Item = NodeId> + 'a {
        let mut c = self.after(doc, root, root, true);
        std::iter::from_fn(move || { if c == NIL { None } else { let r = c; c = self.after(doc, c, root, true); Some(r) } })
    }
}
pub(super) fn shadow_of(doc: &Document, n: NodeId) -> NodeId { if let NodeData::Element { shadow, .. } = doc.node(n).data { shadow } else { NIL } }
