use html5ever::{Attribute, LocalName, Namespace, QualName, ns};
pub type NodeId = u32;
pub const NIL: NodeId = u32::MAX;
/// Node 0 is always the document node.
pub const DOC: NodeId = 0;
#[derive(Clone, Debug)]
pub enum NodeData {
    Document,
    Doctype { name: String, public_id: String, system_id: String },
    /// `template` = fragment node holding template contents, or NIL
    Element { name: QualName, attrs: Vec<Attribute>, template: NodeId, shadow: NodeId },
    Text(String),
    Comment(String),
    Pi { target: String, data: String },
    Fragment,
    ShadowRoot { host: NodeId, open: bool },
}
#[derive(Clone, Debug)]
pub struct Node { pub parent: NodeId, pub first: NodeId, pub last: NodeId, pub prev: NodeId, pub next: NodeId, pub data: NodeData }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Quirks { #[default] No, Limited, Full }
#[derive(Clone)]
pub struct Document {
    pub nodes: Vec<Node>,
    pub quirks: Quirks,
    /// Bumped on every tree/attribute/text change; use as cache key.
    pub version: u64,
    /// Live element state that attributes do not show; scripts keep it up to date. See `state`.
    pub states: rustc_hash::FxHashMap<NodeId, u32>,
    pub focus: NodeId, pub hover: NodeId, pub active: NodeId,
    /// Open modal dialogs and popovers, the last one on top (states MODAL and POPOVER_OPEN).
    pub top: Vec<NodeId>,
    /// Elements that output leaves out because a style sheet hides them. Set only while a page is read.
    pub cut: rustc_hash::FxHashSet<NodeId>,
    /// Shortcuts upwards for `connected`: node -> a node somewhere above it. Used only in trees deeper than `NEAR`.
    /// Putting nodes in keeps them true; taking out a node with content drops them.
    above: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, NodeId>>,
}
/// Steps upwards before `connected` uses its shortcuts, and the distance between them.
const NEAR: usize = 64;
/// Bits of `Document::states`. A pair such as CHECKED / UNCHECKED with neither bit set means "ask the attributes".
pub mod state {
    pub const CHECKED: u32 = 1; pub const UNCHECKED: u32 = 2; pub const INDETERMINATE: u32 = 4; pub const DEFINED: u32 = 8;
    pub const VALID: u32 = 16; pub const INVALID: u32 = 32; pub const IN_RANGE: u32 = 64; pub const OUT_OF_RANGE: u32 = 128;
    pub const HAS_VALUE: u32 = 256; pub const NO_VALUE: u32 = 512; pub const MODAL: u32 = 1024; pub const POPOVER_OPEN: u32 = 2048;
    pub const TARGET: u32 = 4096; pub const FULLSCREEN: u32 = 8192;
}
impl Default for Document { fn default() -> Self { Self::new() } }
impl Document {
    pub fn new() -> Self { let mut d = Document { nodes: Vec::with_capacity(256), quirks: Quirks::No, version: 0, states: Default::default(), focus: NIL, hover: NIL, active: NIL, top: vec![], cut: Default::default(), above: Default::default() }; d.push(NodeData::Document); d }
    fn push(&mut self, data: NodeData) -> NodeId { let id = self.nodes.len() as NodeId; self.nodes.push(Node { parent: NIL, first: NIL, last: NIL, prev: NIL, next: NIL, data }); id }
    #[inline] pub fn node(&self, id: NodeId) -> &Node { &self.nodes[id as usize] }
    #[inline] pub fn node_mut(&mut self, id: NodeId) -> &mut Node { &mut self.nodes[id as usize] }
    pub fn create(&mut self, data: NodeData) -> NodeId { self.push(data) }
    pub fn create_element(&mut self, local: &str) -> NodeId { self.create_element_ns(QualName::new(None, ns!(html), LocalName::from(local)), vec![]) }
    pub fn create_element_ns(&mut self, name: QualName, attrs: Vec<Attribute>) -> NodeId {
        let template = if name.ns == ns!(html) && &*name.local == "template" { self.push(NodeData::Fragment) } else { NIL };
        self.push(NodeData::Element { name, attrs, template, shadow: NIL })
    }
    pub fn create_text(&mut self, s: impl Into<String>) -> NodeId { self.push(NodeData::Text(s.into())) }
    pub fn is_element(&self, id: NodeId) -> bool { matches!(self.node(id).data, NodeData::Element { .. }) }
    pub fn is_text(&self, id: NodeId) -> bool { matches!(self.node(id).data, NodeData::Text(_)) }
    pub fn qual_name(&self, id: NodeId) -> Option<&QualName> { match &self.node(id).data { NodeData::Element { name, .. } => Some(name), _ => None } }
    /// Lower-case local name, "" for non-elements
    pub fn tag(&self, id: NodeId) -> &str { self.qual_name(id).map(|n| &*n.local).unwrap_or("") }
    pub fn attrs(&self, id: NodeId) -> &[Attribute] { match &self.node(id).data { NodeData::Element { attrs, .. } => attrs, _ => &[] } }
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> { self.attrs(id).iter().find(|a| &*a.name.local == name).map(|a| &*a.value) }
    pub fn set_attr(&mut self, id: NodeId, name: &str, value: &str) {
        self.version += 1;
        if let NodeData::Element { attrs, .. } = &mut self.node_mut(id).data {
            if let Some(a) = attrs.iter_mut().find(|a| &*a.name.local == name) { a.value = value.into(); return; }
            attrs.push(Attribute { name: QualName::new(None, Namespace::default(), LocalName::from(name)), value: value.into() });
        }
    }
    pub fn remove_attr(&mut self, id: NodeId, name: &str) {
        self.version += 1;
        if let NodeData::Element { attrs, .. } = &mut self.node_mut(id).data { attrs.retain(|a| &*a.name.local != name); }
    }
    pub fn detach(&mut self, id: NodeId) {
        self.version += 1;
        let Node { parent, prev, next, .. } = *self.node(id);
        if parent == NIL { return; }
        if !self.above.get_mut().is_empty() { if self.is_bare(id) { self.above.get_mut().remove(&id); } else { self.above.get_mut().clear(); } }
        if prev != NIL { self.node_mut(prev).next = next } else { self.node_mut(parent).first = next }
        if next != NIL { self.node_mut(next).prev = prev } else { self.node_mut(parent).last = prev }
        let n = self.node_mut(id); n.parent = NIL; n.prev = NIL; n.next = NIL;
    }
    pub fn state(&self, id: NodeId) -> u32 { if self.states.is_empty() { 0 } else { self.states.get(&id).copied().unwrap_or(0) } }
    /// Replaces the bits of `mask` with `bits`.
    pub fn set_state(&mut self, id: NodeId, mask: u32, bits: u32) {
        let old = self.state(id); let new = old & !mask | bits & mask; if old == new { return; }
        self.version += 1; if new == 0 { self.states.remove(&id); } else { self.states.insert(id, new); }
        if (old ^ new) & (state::MODAL | state::POPOVER_OPEN) != 0 { self.top.retain(|n| *n != id); if new & (state::MODAL | state::POPOVER_OPEN) != 0 { self.top.push(id) } }
    }
    pub fn append(&mut self, parent: NodeId, child: NodeId) { self.insert_before(parent, child, NIL) }
    /// `before` = NIL appends. Fragments are NOT flattened here; use `insert`.
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, before: NodeId) {
        if child == before { return; }
        self.detach(child);
        let prev = if before == NIL { self.node(parent).last } else { self.node(before).prev };
        { let n = self.node_mut(child); n.parent = parent; n.prev = prev; n.next = before; }
        if prev != NIL { self.node_mut(prev).next = child } else { self.node_mut(parent).first = child }
        if before != NIL { self.node_mut(before).prev = child } else { self.node_mut(parent).last = child }
    }
    /// Insert, moving a fragment's children instead of the fragment itself.
    pub fn insert(&mut self, parent: NodeId, child: NodeId, before: NodeId) {
        if matches!(self.node(child).data, NodeData::Fragment) {
            while self.node(child).first != NIL { let c = self.node(child).first; self.insert_before(parent, c, before); }
        } else { self.insert_before(parent, child, before) }
    }
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut c = self.node(id).first;
        std::iter::from_fn(move || { if c == NIL { None } else { let r = c; c = self.node(c).next; Some(r) } })
    }
    /// Next node in document order inside `root`, NIL at the end.
    pub fn next_in(&self, id: NodeId, root: NodeId) -> NodeId {
        let f = self.node(id).first; if f != NIL { return f; }
        self.next_skip(id, root)
    }
    /// Same, but skips the children of `id`.
    pub fn next_skip(&self, mut id: NodeId, root: NodeId) -> NodeId {
        while id != root && id != NIL { let n = self.node(id); if n.next != NIL { return n.next; } id = n.parent; }
        NIL
    }
    /// All descendants in document order, without `root`.
    pub fn descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut c = self.next_in(root, root);
        std::iter::from_fn(move || { if c == NIL { None } else { let r = c; c = self.next_in(c, root); Some(r) } })
    }
    /// The next node of the document when shadow trees count too: first the shadow tree of an element, then its children.
    /// `inside`: false skips everything below `id`. Shadow roots themselves are not given out. NIL at the end.
    pub fn next_deep(&self, id: NodeId, inside: bool) -> NodeId { self.next_deep_in(id, DOC, inside) }
    fn next_deep_in(&self, mut id: NodeId, root: NodeId, inside: bool) -> NodeId {
        if inside {
            if let NodeData::Element { shadow, .. } = self.node(id).data { if shadow != NIL && self.node(shadow).first != NIL { return self.node(shadow).first; } }
            if self.node(id).first != NIL { return self.node(id).first; }
        }
        while id != root && id != NIL {
            let n = self.node(id);
            if n.next != NIL { return n.next; }
            id = n.parent;
            if id != NIL && let NodeData::ShadowRoot { host, .. } = self.node(id).data { id = host; if self.node(id).first != NIL { return self.node(id).first; } }
        }
        NIL
    }
    /// All nodes of the document in the order of `next_deep`, without the document itself.
    pub fn descendants_deep(&self) -> impl Iterator<Item = NodeId> + '_ { self.descendants_deep_in(DOC) }
    /// The same below `root`.
    pub fn descendants_deep_in(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut c = self.next_deep_in(root, root, true);
        std::iter::from_fn(move || { if c == NIL { None } else { let r = c; c = self.next_deep_in(c, root, true); Some(r) } })
    }
    /// Is the node in the document, also through shadow roots?
    pub fn connected(&self, mut n: NodeId) -> bool {
        for _ in 0..NEAR { if n == DOC { return true; } n = self.up(n); if n == NIL { return false; } }
        self.top(n) == DOC
    }
    /// The last node on the way up, for a node deep in the tree.
    fn top(&self, mut n: NodeId) -> NodeId {
        let mut above = self.above.borrow_mut();
        let (mut steps, mut marks) = (0, vec![n]);
        loop {
            let up = match above.get(&n) { Some(&a) => a, None => self.up(n) };
            if up == NIL { break; }
            n = up; steps += 1;
            if steps % NEAR == 0 { marks.push(n) }
        }
        for m in marks { if m != n { above.insert(m, n); } }
        n
    }
    /// Has nothing in it: no children, shadow root or template contents.
    pub fn is_bare(&self, n: NodeId) -> bool { let x = self.node(n); x.first == NIL && matches!(x.data, NodeData::Element { template: NIL, shadow: NIL, .. } | NodeData::Text(_) | NodeData::Comment(_)) }
    fn up(&self, n: NodeId) -> NodeId { match self.node(n).data { NodeData::ShadowRoot { host, .. } => host, _ => self.node(n).parent } }
    pub fn contains(&self, a: NodeId, mut b: NodeId) -> bool { while b != NIL { if a == b { return true; } b = self.node(b).parent; } false }
    pub fn text_content(&self, id: NodeId) -> String {
        match &self.node(id).data {
            NodeData::Text(t) | NodeData::Comment(t) => t.clone(),
            _ => { let mut s = String::new(); for d in self.descendants(id) { if let NodeData::Text(t) = &self.node(d).data { s.push_str(t) } } s }
        }
    }
    pub fn document_element(&self) -> NodeId { self.children(DOC).find(|&c| self.is_element(c)).unwrap_or(NIL) }
    pub fn find_tag(&self, tag: &str) -> NodeId { self.descendants(DOC).find(|&n| self.tag(n) == tag).unwrap_or(NIL) }
    /// The title of the page, not one of an SVG picture.
    pub fn title(&self) -> String { let t = self.descendants(DOC).find(|&n| matches!(&self.node(n).data, NodeData::Element { name, .. } if &*name.local == "title" && name.ns != ns!(svg))).unwrap_or(NIL); if t == NIL { String::new() } else { self.text_content(t).split_ascii_whitespace().collect::<Vec<_>>().join(" ") } }
}

#[cfg(test)]
mod tests {
    use crate::*;
    fn chain(d: &mut Document, top: NodeId, n: usize) -> Vec<NodeId> {
        let mut l = vec![top];
        for _ in 0..n { let e = d.create_element("div"); let p = *l.last().unwrap(); d.append(p, e); assert_eq!(d.connected(e), d.connected(top)); l.push(e); }
        l
    }
    #[test] fn deep_order_goes_through_shadow_trees() {
        let mut d = parse_document("<body><i id=a></i><b id=host><i id=e></i></b><i id=f></i></body>", true);
        let host = d.query(DOC, "#host").unwrap().unwrap();
        let attach = |d: &mut Document, h: NodeId| { let r = d.create(NodeData::ShadowRoot { host: h, open: false }); if let NodeData::Element { shadow, .. } = &mut d.node_mut(h).data { *shadow = r } r };
        let add = |d: &mut Document, p: NodeId, id: &str| { let e = d.create_element("i"); d.set_attr(e, "id", id); d.append(p, e); e };
        let outer = attach(&mut d, host); let b = add(&mut d, outer, "b"); add(&mut d, outer, "d");
        let inner = attach(&mut d, b); add(&mut d, inner, "c"); let f = d.query(DOC, "#f").unwrap().unwrap(); attach(&mut d, f); // an empty one at the end
        let ids = |l: Vec<NodeId>| l.into_iter().filter_map(|n| d.attr(n, "id")).collect::<String>();
        assert_eq!(ids(d.query_deep("i").unwrap()), "abcdef");
        assert_eq!(ids(d.descendants_deep().collect()), "ahostbcdef");
        assert_eq!(d.next_deep(host, false), f); assert_eq!(d.attr(d.next_deep(b, false), "id"), Some("d")); assert_eq!(d.next_deep(f, true), NIL);
        assert!(d.query_deep("[").is_err());
        let mut p = d.find_tag("body"); for _ in 0..50_000 { p = add(&mut d, p, "x"); } attach(&mut d, p);
        assert_eq!(d.query_deep("#x").unwrap().len(), 50_000);
    }
    #[test] fn connected_follows_every_change() {
        let mut d = parse_document("<body></body>", true);
        let body = d.find_tag("body");
        let l = chain(&mut d, body, 1000);
        // in the middle: everything below goes, everything above stays
        d.detach(l[500]);
        assert!(d.connected(l[499]) && !d.connected(l[500]) && !d.connected(l[1000]));
        d.append(l[3], l[500]);
        assert!(d.connected(l[1000]) && d.connected(l[501]));
        // a leaf keeps no old answer
        d.detach(l[1000]);
        assert!(!d.connected(l[1000]) && d.connected(l[999]));
        // a detached tree that is put in later
        let top = d.create_element("div"); let m = chain(&mut d, top, 1000);
        assert!(!d.connected(m[1000]));
        d.append(l[999], top);
        assert!(d.connected(m[1000]) && d.connected(m[1]));
        d.detach(l[999]);
        assert!(!d.connected(m[1000]));
        // through a shadow root
        let root = d.create(NodeData::ShadowRoot { host: l[900], open: true }); let s = chain(&mut d, root, 300);
        assert!(d.connected(s[300])); d.detach(l[2]); assert!(!d.connected(s[300]));
    }
    #[test] fn building_a_very_deep_tree_is_fast() {
        let t = std::time::Instant::now();
        let mut d = parse_document("<body></body>", true); let body = d.find_tag("body"); chain(&mut d, body, 100_000);
        let top = d.create_element("div"); chain(&mut d, top, 100_000);
        assert!(t.elapsed().as_millis() < 1500, "{:?}", t.elapsed());
    }
}
