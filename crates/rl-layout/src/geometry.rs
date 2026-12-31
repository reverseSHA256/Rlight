//! Where boxes are in the window and which one is on top at a point: scroll positions, position fixed and sticky,
//! transforms, clipping, stacking order, open modal dialogs. All walks use a list, never the call stack.
use crate::{layout::Built, types::*};
use rl_dom::{Document, NIL, NodeData, NodeId, node::state};
use rl_engine::Scrolls;
use std::{cmp::Ordering, sync::Arc};

type M = [f32; 6];
const ONE: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
const NO: u32 = u32::MAX;
fn mul(a: &M, b: &M) -> M { [a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1], a[0] * b[2] + a[2] * b[3], a[1] * b[2] + a[3] * b[3], a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5]] }
fn shift(m: &M, x: f32, y: f32) -> M { mul(m, &[1.0, 0.0, 0.0, 1.0, x, y]) }
/// A transform around its origin, for page coordinates
fn turned(b: &LayoutBox, n: &M) -> M {
    let (ox, oy) = (b.rect[0] + b.style.transform_origin.0.resolve(b.rect[2]).unwrap_or(0.0), b.rect[1] + b.style.transform_origin.1.resolve(b.rect[3]).unwrap_or(0.0));
    [n[0], n[1], n[2], n[3], ox + n[4] - n[0] * ox - n[2] * oy, oy + n[5] - n[1] * ox - n[3] * oy]
}
fn back(m: &M, p: [f32; 2]) -> Option<[f32; 2]> { let det = m[0] * m[3] - m[1] * m[2]; if det.abs() < 1e-9 { return None } let (x, y) = (p[0] - m[4], p[1] - m[5]); Some([(m[3] * x - m[2] * y) / det, (m[0] * y - m[1] * x) / det]) }
/// Bounding box of a rect after a transform
fn seen(m: &M, r: &[f32; 4]) -> [f32; 4] {
    if m[..4] == ONE[..4] { return [r[0] + m[4], r[1] + m[5], r[2], r[3]] }
    let q = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0], r[1] + r[3]), (r[0] + r[2], r[1] + r[3])].map(|(x, y)| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]);
    let f = |g: fn(f32, f32) -> f32, k: usize| q.iter().map(|p| p[k]).reduce(g).unwrap(); let (x, y) = (f(f32::min, 0), f(f32::min, 1)); [x, y, f(f32::max, 0) - x, f(f32::max, 1) - y]
}
fn inside(r: &[f32; 4], p: [f32; 2]) -> bool { p[0] >= r[0] && p[1] >= r[1] && p[0] < r[0] + r[2] && p[1] < r[1] + r[3] }

/// A group of boxes that move together: how page coordinates become window coordinates, and what cuts them off.
struct Space { m: M, clip: u32 }
struct Clip { rect: [f32; 4], space: u32, next: u32 }
/// Boxes painted as one. `parent` is the group this one is painted in, at the place `at`.
struct Layer { parent: u32, depth: u32, at: Key }
/// Place inside a layer: z-index; block, float, inline, positioned; order in the document
type Key = (i32, u8, u32);
/// What a box hands down to its children
#[derive(Clone, Copy)]
struct Ctx { flow: u32, abs: u32, fixed: u32, layer: u32, real: u32, port: u32, live: bool, items: bool }
struct Place { space: u32, layer: u32, at: Key, live: bool }
pub(crate) struct Geo { spaces: Vec<Space>, clips: Vec<Clip>, layers: Vec<Layer>, places: Vec<Place>, modal: Option<NodeId> }

/// The element whose overflow belongs to the window: <html>, or <body> when <html> has none of its own.
pub(crate) fn window_box(doc: &Document, b: &Built) -> Option<usize> {
    let root = b.tree.boxes.first()?; let cut = |s: &ComputedStyle| s.overflow_x != Overflow::Visible || s.overflow_y != Overflow::Visible;
    if cut(&root.style) { return Some(0) }
    let body = doc.children(root.node).find(|c| doc.tag(*c) == "body")?; let i = *b.tree.by_node.get(&body)?;
    cut(&b.tree.boxes[i].style).then_some(i)
}
fn scrolls(o: Overflow) -> bool { matches!(o, Overflow::Hidden | Overflow::Scroll | Overflow::Auto) }
fn port_of(b: &LayoutBox) -> bool { b.clip.is_some() && (scrolls(b.style.overflow_x) || scrolls(b.style.overflow_y)) }
/// Is the box the containing block of fixed descendants? Transforms do that. (filter and will-change do not here: layout does not know them.)
fn holds_fixed(b: &LayoutBox) -> bool { b.style.transform.is_some() }

impl Geo {
    fn new(doc: &Document, b: &Built, at: &Scrolls, view: [f32; 2]) -> Geo {
        let t = &b.tree.boxes; let window = window_box(doc, b);
        let mut g = Geo { spaces: vec![Space { m: ONE, clip: NO }, Space { m: shift(&ONE, -at.window[0], -at.window[1]), clip: NO }], clips: vec![], layers: vec![Layer { parent: NO, depth: 0, at: (0, 0, 0) }], places: Vec::with_capacity(t.len()), modal: None };
        g.places.resize_with(t.len(), || Place { space: 1, layer: 0, at: (0, 0, 0), live: false });
        g.modal = doc.top.iter().rev().copied().find(|n| doc.state(*n) & state::MODAL != 0 && b.tree.by_node.contains_key(n));
        if t.is_empty() { return g }
        let mut order = 0u32; let mut up: Vec<(u32, u32, Ctx)> = vec![(0, NO, Ctx { flow: 1, abs: 1, fixed: 0, layer: 0, real: 0, port: NO, live: g.modal.is_none(), items: false })];
        while let Some((i, parent, mut c)) = up.pop() {
            let bx = &t[i as usize]; let s = &*bx.style; order += 1;
            if bx.anonymous { c.items = false; g.places[i as usize] = Place { space: c.flow, layer: c.layer, at: (0, 2, order), live: c.live }; up.extend(bx.children.iter().rev().map(|k| (*k as u32, i, c))); continue }
            let top = if doc.top.is_empty() { None } else { doc.top.iter().position(|n| *n == bx.node) };
            if g.modal == Some(bx.node) { c.live = true } else if c.live && doc.attrs(bx.node).iter().any(|a| &*a.name.local == "inert") { c.live = false }
            let mut space = match s.position { Position::Absolute => c.abs, Position::Fixed => c.fixed, _ => c.flow };
            if top.is_some() && g.spaces[space as usize].clip != NO { let m = g.spaces[space as usize].m; space = g.space(m, NO) }
            if s.position == Position::Sticky && parent != NO { if let Some([x, y]) = g.stuck(t, i as usize, parent, c.port, space, at, view) { let m = shift(&g.spaces[space as usize].m, x, y); let clip = g.spaces[space as usize].clip; space = g.space(m, clip) } }
            if let Some(n) = &s.transform { let q = &g.spaces[space as usize]; let (m, clip) = (mul(&q.m, &turned(bx, n)), q.clip); space = g.space(m, clip) }
            // stacking
            let item = c.items && !matches!(s.position, Position::Absolute | Position::Fixed);
            let placed = s.position != Position::Static; let z = if placed || item { s.z_index } else { None };
            let real = i == 0 || top.is_some() || z.is_some() || matches!(s.position, Position::Fixed | Position::Sticky) || s.opacity < 1.0 || s.transform.is_some() || isolated(s);
            let atomic = item || bx.replaced || matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable);
            let (within, key, own) = if let Some(k) = top { (0, (i32::MAX, 4, k as u32), true) } else if real { (c.real, (z.unwrap_or(0), 3, order), true) } else if placed { (c.real, (0, 3, order), true) } else if s.float != Float::None { (c.layer, (0, 1, order), true) } else if atomic { (c.layer, (0, 2, order), true) } else { (c.layer, (0, if s.display == Display::Inline { 2 } else { 0 }, order), false) };
            let (layer, key) = if own { g.layers.push(Layer { parent: within, depth: g.layers[within as usize].depth + 1, at: key }); (g.layers.len() as u32 - 1, (i32::MIN, 0, order)) } else { (within, key) };
            g.places[i as usize] = Place { space, layer, at: key, live: c.live };
            if bx.children.is_empty() && bx.text.is_empty() { continue }
            let mut k = Ctx { flow: space, layer, live: c.live, items: matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid), ..c }; if real { k.real = layer }
            if let Some(clip) = bx.clip.filter(|_| window != Some(i as usize)) {
                let big = 1e9; let mut r = clip; if s.overflow_x == Overflow::Visible { (r[0], r[2]) = (-big, 2.0 * big) } if s.overflow_y == Overflow::Visible { (r[1], r[3]) = (-big, 2.0 * big) }
                g.clips.push(Clip { rect: r, space, next: g.spaces[space as usize].clip }); let o = at.boxes.get(&bx.node).copied().unwrap_or([0.0; 2]);
                let m = shift(&g.spaces[space as usize].m, -o[0], -o[1]); k.flow = g.space(m, g.clips.len() as u32 - 1);
                if port_of(bx) { k.port = i }
            }
            if placed || s.transform.is_some() { k.abs = k.flow } if holds_fixed(bx) { k.fixed = k.flow }
            up.extend(bx.children.iter().rev().map(|n| (*n as u32, i, k)));
        }
        g
    }
    /// A rect of the page as it is laid out, given for box `i`, in the window
    pub(crate) fn in_window(&self, i: usize, r: &[f32; 4]) -> [f32; 4] { seen(&self.spaces[self.places[i].space as usize].m, r) }
    fn space(&mut self, m: M, clip: u32) -> u32 { self.spaces.push(Space { m, clip }); self.spaces.len() as u32 - 1 }
    /// How far position: sticky moves a box from its place in the flow
    fn stuck(&self, t: &[LayoutBox], i: usize, parent: u32, port: u32, space: u32, at: &Scrolls, view: [f32; 2]) -> Option<[f32; 2]> {
        let b = &t[i]; let mut holder = t[parent as usize].content; if parent == port { holder[2] = 1e9; holder[3] = 1e9 } // all of what scrolls
        // the visible part of the scroll box, in the coordinates of the box
        let (m, v) = if port == NO { (&self.spaces[space as usize].m, [0.0, 0.0, view[0], view[1]]) } else {
            let p = &t[port as usize]; let c = p.clip?; let o = at.boxes.get(&p.node).copied().unwrap_or([0.0; 2]); let inner = &self.spaces[self.places[port as usize].space as usize].m;
            let pad = [p.content[1] - c[1], c[0] + c[2] - p.content[0] - p.content[2], c[1] + c[3] - p.content[1] - p.content[3], p.content[0] - c[0]].map(|x| x.max(0.0));
            let own = &self.spaces[space as usize].m; let (dx, dy) = (inner[4] - o[0] - own[4], inner[5] - o[1] - own[5]); // moves between the two, such as another sticky box
            return Some(stick(b, &holder, [c[0] + o[0] + pad[3] + dx, c[1] + o[1] + pad[0] + dy, c[2] - pad[1] - pad[3], c[3] - pad[0] - pad[2]]))
        };
        Some(stick(b, &holder, [v[0] - m[4], v[1] - m[5], v[2], v[3]]))
    }
    fn on_top(&self, a: (u32, Key), b: (u32, Key)) -> Ordering {
        let up = |x: (u32, Key)| { let l = &self.layers[x.0 as usize]; (l.parent, l.at) }; let depth = |x: (u32, Key)| self.layers[x.0 as usize].depth;
        let (mut a, mut b) = (a, b); while depth(a) > depth(b) { a = up(a) } while depth(b) > depth(a) { b = up(b) }
        while a.0 != b.0 { (a, b) = (up(a), up(b)) } a.1.cmp(&b.1)
    }
    /// Elements and text at a point of the window, the topmost first
    fn hits(&self, t: &LayoutTree, p: [f32; 2], all: bool) -> Vec<NodeId> {
        let at: Vec<Option<[f32; 2]>> = self.spaces.iter().map(|s| back(&s.m, p)).collect();
        let mut open: Vec<bool> = Vec::with_capacity(self.clips.len()); for c in &self.clips { let ok = (c.next == NO || open[c.next as usize]) && at[c.space as usize].is_some_and(|q| inside(&c.rect, q)); open.push(ok) }
        let q: Vec<Option<[f32; 2]>> = self.spaces.iter().zip(&at).map(|(s, q)| q.filter(|_| s.clip == NO || open[s.clip as usize])).collect();
        let ok = |s: &ComputedStyle| s.visibility == Visibility::Visible && !s.pointer_events_none;
        let mut found: Vec<((u32, Key), NodeId)> = vec![]; let mut add = |k: (u32, Key), n: NodeId| if all || found.is_empty() { found.push((k, n)) } else if self.on_top(k, found[0].0) == Ordering::Greater { found[0] = (k, n) };
        for (b, pl) in t.boxes.iter().zip(&self.places) {
            if !pl.live { continue } let Some(p) = q[pl.space as usize] else { continue };
            if !b.text.is_empty() { for r in &b.text { if inside(&[r.x, r.y, r.width, r.line_height], p) && ok(&r.style) { add((pl.layer, (0, 2, pl.at.2)), r.node); break } } }
            if b.anonymous || !(if b.fragments.is_empty() { inside(&b.rect, p) } else { b.fragments.iter().any(|f| inside(f, p)) }) || !ok(&b.style) { continue }
            add((pl.layer, pl.at), b.node)
        }
        found.sort_by(|a, b| self.on_top(b.0, a.0)); let mut o: Vec<NodeId> = found.into_iter().map(|f| f.1).collect();
        match self.modal { Some(m) if !o.contains(&m) => o.push(m), None if t.boxes.first().is_some_and(|r| self.places[0].live && !o.contains(&r.node)) => o.push(t.boxes[0].node), _ => {} } o
    }
}
/// Properties that make a stacking context and are not in `ComputedStyle`
fn isolated(s: &ComputedStyle) -> bool { !s.other.is_empty() && [("isolation", "auto"), ("filter", "none"), ("backdrop-filter", "none"), ("mix-blend-mode", "normal"), ("will-change", "auto")].iter().any(|(k, no)| s.other.get(*k).is_some_and(|v| &**v != *no && (*k != "will-change" || v.contains("transform") || v.contains("opacity")))) }
fn stick(b: &LayoutBox, holder: &[f32; 4], v: [f32; 4]) -> [f32; 2] {
    std::array::from_fn(|k| {
        let (near, far) = if k == 0 { (3, 1) } else { (0, 2) }; let (start, size) = (b.rect[k], b.rect[k + 2]); let (from, to) = (holder[k], holder[k] + holder[k + 2]); let mut o = 0.0f32;
        if let Some(e) = b.style.inset[far].resolve(v[k + 2]) { let edge = v[k] + v[k + 2] - e; if start + size > edge { o = (edge - start - size).max((from - start).min(0.0)) } }
        if let Some(e) = b.style.inset[near].resolve(v[k + 2]) { let edge = v[k] + e; if start + o < edge { o = (edge - start).min((to - start - size).max(0.0)) } }
        o
    })
}

/// Kept with the layout, for one state of the scroll positions
pub(crate) fn geo(doc: &Document, b: &Built, at: &Scrolls, view: [f32; 2]) -> Arc<Geo> {
    if let Some((k, g)) = &*b.geo.borrow() { if *k == at.id { return g.clone() } }
    let g = Arc::new(Geo::new(doc, b, at, view)); *b.geo.borrow_mut() = Some((at.id, g.clone())); g
}
/// The element that shows a text: its parent, or the slot for text put into a shadow tree
fn holder(doc: &Document, text: NodeId) -> NodeId {
    let p = doc.node(text).parent; let NodeData::Element { shadow, .. } = &doc.node(p).data else { return p }; if *shadow == NIL { return p }
    doc.descendants(*shadow).find(|n| doc.tag(*n) == "slot" && doc.attr(*n, "name").unwrap_or("").is_empty()).unwrap_or(p)
}
pub(crate) fn hits(doc: &Document, b: &Built, at: &Scrolls, view: [f32; 2], p: [f32; 2], all: bool) -> Vec<NodeId> {
    let mut l = geo(doc, b, at, view).hits(&b.tree, p, all); for n in &mut l { if !doc.is_element(*n) { *n = holder(doc, *n) } } l.dedup(); if !all { l.truncate(1) } l
}
/// The box of an element in the window, then one rect for each line it covers when there are several. Empty without a box.
pub(crate) fn window_rects(doc: &Document, b: &Built, at: &Scrolls, view: [f32; 2], n: NodeId) -> Vec<[f32; 4]> {
    let Some(&i) = b.tree.by_node.get(&n) else { return vec![] }; let bx = &b.tree.boxes[i]; let g;
    let moved = [1.0, 0.0, 0.0, 1.0, -at.window[0], -at.window[1]];
    let m = if b.as_one && at.boxes.is_empty() && b.visual.is_empty() { &moved } else { g = geo(doc, b, at, view); &g.spaces[g.places[i].space as usize].m };
    let mut o = vec![seen(m, &bx.rect)]; if bx.fragments.len() > 1 { o.extend(bx.fragments.iter().map(|r| seen(m, r))) } o
}

/// Size of what can be scrolled to in a box, or in the window for the root element. As in browsers: what an inner box cuts off
/// does not count, nor do fixed boxes, nor absolute ones that are placed by something further out.
pub(crate) fn extent(doc: &Document, b: &Built, n: NodeId) -> [f32; 2] {
    let Some(&i) = b.tree.by_node.get(&n) else { return [0.0; 2] }; if let Some(e) = b.extents.borrow().get(&i) { return *e }
    let t = &b.tree.boxes; let bx = &t[i]; let window = window_box(doc, b); let root = i == 0;
    let pad = [bx.rect[0] + bx.border[3], bx.rect[1] + bx.border[0], (bx.rect[2] - bx.border[1] - bx.border[3]).max(0.0), (bx.rect[3] - bx.border[0] - bx.border[2]).max(0.0)];
    let from = if root { [0.0, 0.0] } else { [pad[0], pad[1]] }; let mut end = if root { [0.0, 0.0] } else { [pad[0] + pad[2], pad[1] + pad[3]] };
    // room after the content: the margin of the last child and the padding of the box itself
    if root || port_of(bx) {
        let edge = if root { [0.0, 0.0] } else { [pad[0] + pad[2] - bx.content[0] - bx.content[2], pad[1] + pad[3] - bx.content[1] - bx.content[3]] };
        let mut l: Vec<usize> = if root { vec![i] } else { bx.children.clone() };
        while let Some(k) = l.pop() {
            let c = &t[k]; if matches!(c.style.position, Position::Absolute | Position::Fixed) { continue }
            for r in &c.text { end[0] = end[0].max(r.x + r.width + edge[0]) }
            if c.anonymous || !c.fragments.is_empty() { l.extend(&c.children) }
            let m = b.margins.get(&k).copied().unwrap_or([0.0; 4]); if c.style.display != Display::Inline || c.replaced { end[0] = end[0].max(c.rect[0] + c.rect[2] + m[1] + edge[0]); } end[1] = end[1].max(c.rect[1] + c.rect[3] + m[2].max(0.0) + edge[1]);
        }
    }
    if root { // the margin of the last child goes through its parents down to the window
        let (mut p, mut m) = (0, 0.0f32);
        while t[p].border[2] == 0.0 && t[p].content[1] + t[p].content[3] >= t[p].rect[1] + t[p].rect[3] {
            let Some(&k) = t[p].children.iter().rev().find(|k| !matches!(t[**k].style.position, Position::Absolute | Position::Fixed) && t[**k].style.float == Float::None) else { break }; let (c, low) = (&t[k], t[p].rect[1] + t[p].rect[3]);
            if c.anonymous || c.rect[1] + c.rect[3] < low - 0.01 || !matches!(t[p].style.display, Display::Block | Display::ListItem) || (p != 0 && t[p].clip.is_some()) { break }
            m = m.max(b.margins.get(&k).map_or(0.0, |m| m[2])); end[1] = end[1].max(c.rect[1] + c.rect[3] + m); p = k
        }
    }
    // `on`: do boxes in the flow, absolute and fixed ones still count here, across and down?
    struct Walk { i: usize, m: M, on: [bool; 2], abs: [bool; 2], fixed: [bool; 2] }
    let placed = |b: &LayoutBox| !b.anonymous && (b.style.position != Position::Static || b.style.transform.is_some());
    let first = Walk { i, m: ONE, abs: [root || placed(bx); 2], fixed: [!root && holds_fixed(bx); 2], on: [true; 2] }; let mut l = vec![];
    if root { l.push(Walk { i, ..first }) } else { l.extend(bx.children.iter().map(|c| Walk { i: *c, ..first })) }
    while let Some(w) = l.pop() {
        let c = &t[w.i]; let s = &*c.style;
        let mut on = match s.position { Position::Absolute if !c.anonymous => w.abs, Position::Fixed if !c.anonymous => w.fixed, _ => w.on };
        let m = match &s.transform { Some(n) => mul(&w.m, &turned(c, n)), None => w.m };
        let mut add = |r: &[f32; 4]| { let r = seen(&m, r); for k in 0..2 { if on[k] { end[k] = end[k].max(r[k] + r[k + 2]) } } };
        add(&c.rect); for r in &c.text { add(&[r.x, r.y, r.width, r.line_height]) }
        if c.clip.is_some() && window != Some(w.i) { on = [on[0] && s.overflow_x == Overflow::Visible, on[1] && s.overflow_y == Overflow::Visible] }
        let (abs, fixed) = (if placed(c) { on } else { w.abs }, if holds_fixed(c) { on } else { w.fixed }); if !(on[0] || on[1] || abs[0] || abs[1] || fixed[0] || fixed[1]) { continue }
        l.extend(c.children.iter().map(|k| Walk { i: *k, m, on, abs, fixed }));
    }
    let e = [end[0] - from[0], end[1] - from[1]]; b.extents.borrow_mut().insert(i, e); e
}
