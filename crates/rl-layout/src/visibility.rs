//! What an observer sees of elements: their boxes in the window, and what the boxes around them leave visible.
use crate::{geometry::{Geo, geo, window_box}, layout::Built, provider::{built, window}, types::*};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use rl_engine::{PageView, Scrolls, Sight};

const NONE: usize = usize::MAX;
/// Stands for "no limit on this side"
const FAR: f32 = 1e9;

/// One answer for each node, None for elements that are not shown. With a `root`, only boxes inside it cut something off, and
/// `inside` tells whether it holds the element.
pub fn sights(view: &PageView, at: &Scrolls, nodes: &[NodeId], root: Option<NodeId>) -> Vec<Option<Sight>> {
    let b = built(view); let doc: &Document = view.doc; let g = geo(doc, &b, at, window(view));
    let up = b.parents.get_or_init(|| { let mut up = vec![NONE; b.tree.boxes.len()]; for (i, x) in b.tree.boxes.iter().enumerate() { for c in &x.children { up[*c] = i } } up });
    let look = Look { b: &b, g: &g, up, window: window_box(doc, &b), root: root.map(|r| b.tree.by_node.get(&r).copied().unwrap_or(NONE)) };
    nodes.iter().map(|n| match b.tree.by_node.get(n) { Some(&i) => Some(look.at(i)), None => look.without_box(doc, at, *n) }).collect()
}
struct Look<'a> { b: &'a Built, g: &'a Geo, up: &'a [usize], window: Option<usize>, root: Option<usize> }
impl Look<'_> {
    fn at(&self, i: usize) -> Sight {
        let x = &self.b.tree.boxes[i]; let rect = self.g.in_window(i, &x.rect);
        Sight { rect, inner: self.g.in_window(i, &if x.replaced { x.content } else { x.clip.unwrap_or(x.rect) }), ..self.around(x.style.position, self.up[i]) }
    }
    /// Goes outwards over the boxes that hold a box with this position, from `p` on.
    fn around(&self, mut position: Position, mut p: usize) -> Sight {
        let mut s = Sight { cut: [-FAR, -FAR, FAR, FAR], inside: self.root.is_none(), ..Default::default() };
        while p != NONE {
            let x = &self.b.tree.boxes[p]; let i = p; p = self.up[p]; if x.anonymous { continue }
            let turned = x.style.transform.is_some();
            if !match position { Position::Fixed => turned, Position::Absolute => turned || x.style.position != Position::Static, _ => true } { continue }
            if self.root == Some(i) { s.inside = true; break }
            if let Some(mut r) = x.clip.filter(|_| self.window != Some(i)) {
                for (k, o) in [x.style.overflow_x, x.style.overflow_y].into_iter().enumerate() { if o == Overflow::Visible { (r[k], r[k + 2]) = (-FAR, 2.0 * FAR) } }
                let r = self.g.in_window(i, &r); s.cut = [s.cut[0].max(r[0]), s.cut[1].max(r[1]), s.cut[2].min(r[0] + r[2]), s.cut[3].min(r[1] + r[3])]
            }
            position = x.style.position
        }
        s
    }
    /// An empty inline element is a point after what stands before it, and a part of a drawing stands where the drawing is.
    fn without_box(&self, doc: &Document, at: &Scrolls, node: NodeId) -> Option<Sight> {
        let (by, boxes) = (&self.b.tree.by_node, &self.b.tree.boxes); let above = |n: NodeId| match doc.node(n).data { NodeData::ShadowRoot { host, .. } => host, _ => doc.node(n).parent };
        let mut n = node; let st = loop { if n == NIL || n == DOC { return None } if let Some(s) = self.b.styles.get(&n) { break s } n = above(n) };
        if n != node { return if doc.tag(n) == "svg" { by.get(&n).map(|i| self.at(*i)) } else { None } }
        if st.cs.display == Display::None || st.cs.display == Display::Contents { return None }
        let mut p = above(n); let p = loop { if p == NIL || p == DOC { return None } if let Some(i) = by.get(&p) { break *i } p = above(p) }; let c = boxes[p].content;
        let mut q = doc.node(n).prev; let before = loop { if q == NIL { break None } match by.get(&q) { Some(i) if !matches!(boxes[*i].style.position, Position::Absolute | Position::Fixed) => break Some(*i), _ => q = doc.node(q).prev } };
        let rect = match before {
            Some(i) => { let r = boxes[i].rect; let line = matches!(boxes[i].style.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable); self.g.in_window(i, &if line { [r[0] + r[2], r[1], 0.0, 0.0] } else { [c[0], r[1] + r[3], 0.0, 0.0] }) }
            None => { let o = at.boxes.get(&boxes[p].node).copied().unwrap_or_default(); self.g.in_window(p, &[c[0] - o[0], c[1] - o[1], 0.0, 0.0]) }
        };
        Some(Sight { rect, inner: rect, ..self.around(Position::Static, p) })
    }
}
