//! Layout cache and the `LayoutProvider` the engine calls for rects, computed values and hit tests.
use crate::{geometry, layout::{self, Built}, style::{Styled, Styler}, types::*};
use rl_dom::{Document, NIL, NodeData, NodeId, output::Veil};
use rl_engine::{LayoutProvider, PageView, Scrolls};
use rustc_hash::{FxHashMap, FxHasher};
use std::{cell::RefCell, hash::{Hash, Hasher}, rc::Rc};

/// Key, address and version of the document, and its layout
type Cache = Vec<(u64, (usize, u64), Rc<Built>)>;
thread_local! { static CACHE: RefCell<Cache> = const { RefCell::new(Vec::new()) }; }

/// Documents carry no unique id, so the key mixes the version with addresses and a sample of the nodes.
fn key(v: &PageView) -> u64 {
    let mut h = FxHasher::default(); let d: &Document = v.doc; let n = d.nodes.len();
    (d as *const Document as usize, d.nodes.as_ptr() as usize, n, d.version, &v.url, v.viewport.width, v.viewport.height, v.viewport.device_scale_factor.to_bits(), v.viewport.mobile).hash(&mut h);
    for (id, s) in &v.stylesheets { (id, s.as_ptr() as usize, s.len()).hash(&mut h); if s.len() < 4096 { s.hash(&mut h) } }
    let mut one = |i: usize| match &d.nodes[i].data { NodeData::Text(t) => t.hash(&mut h), NodeData::Element { attrs, .. } => for a in attrs { a.value.as_bytes().hash(&mut h) }, _ => {} };
    if n <= 256 { (0..n).for_each(&mut one) } else { (0..64).chain(n - 64..n).chain((64..n - 64).step_by(n / 128 + 1)).for_each(&mut one) }
    h.finish()
}
pub(crate) fn built(view: &PageView) -> Rc<Built> {
    let k = key(view);
    if let Some(b) = CACHE.with_borrow(|c| c.iter().find(|e| e.0 == k).map(|e| e.2.clone())) { return b; }
    // Older versions of this document never come back: they go before the new layout needs its room.
    let doc = (view.doc as *const Document as usize, view.doc.version as u64);
    CACHE.with_borrow_mut(|c| { c.retain(|e| e.1.0 != doc.0 || e.1.1 == doc.1); if c.len() >= 4 { c.remove(0); } });
    let b = Rc::new(layout::build(view)); CACHE.with_borrow_mut(|c| c.push((k, doc, b.clone()))); b
}
#[cfg(test)]
pub(crate) fn layouts() -> usize { CACHE.with_borrow(|c| c.len()) }
/// Lays the page out, or returns a copy of the cached result.
pub fn build(view: &PageView) -> LayoutTree { built(view).tree.clone() }
/// Runs `f` on the cached layout without copying it.
pub fn layout_of<R>(view: &PageView, f: impl FnOnce(&LayoutTree) -> R) -> R { f(&built(view).tree) }

#[derive(Clone, Copy, Debug, Default)]
pub struct Provider;
impl LayoutProvider for Provider {
    fn draw(&self, w: u32, h: u32, px: &mut [u8], cmds: &str, images: &[Vec<u8>]) -> Result<(), String> { crate::canvas::draw(w, h, px, cmds, images) }
    fn measure_text(&self, font: &str, text: &str) -> Option<[f32; 3]> { Some(crate::canvas::measure(font, text)) }
    fn decode_image(&self, data: &[u8]) -> Option<(u32, u32, Vec<u8>)> { crate::canvas::decode(data) }
    fn rects(&self, view: &PageView) -> FxHashMap<NodeId, [f32; 4]> { let b = built(view); b.tree.by_node.iter().map(|(n, i)| (*n, b.visual.get(i).copied().unwrap_or(b.tree.boxes[*i].rect))).collect() }
    fn hits(&self, view: &PageView, at: &Scrolls, x: f32, y: f32, all: bool) -> Vec<NodeId> { geometry::hits(view.doc, &built(view), at, window(view), [x, y], all) }
    fn window_rects(&self, view: &PageView, at: &Scrolls, node: NodeId) -> Vec<[f32; 4]> { geometry::window_rects(view.doc, &built(view), at, window(view), node) }
    fn sights(&self, view: &PageView, at: &Scrolls, nodes: &[NodeId], root: Option<NodeId>) -> Vec<Option<rl_engine::Sight>> { crate::visibility::sights(view, at, nodes, root) }
    fn sizes(&self, view: &PageView, nodes: &[NodeId]) -> Vec<[f32; 6]> {
        let b = built(view); nodes.iter().map(|n| b.tree.by_node.get(n).map(|i| &b.tree.boxes[*i]).filter(|x| x.replaced || x.style.display != Display::Inline)
            .map_or([0.0; 6], |x| [x.rect[2], x.rect[3], x.content[2], x.content[3], x.content[0] - x.rect[0] - x.border[3], x.content[1] - x.rect[1] - x.border[0]])).collect()
    }
    fn moves_as_one(&self, view: &PageView) -> bool { built(view).as_one }
    fn extent(&self, view: &PageView, node: NodeId) -> [f32; 2] { geometry::extent(view.doc, &built(view), node) }
    fn shown<'v>(&self, view: &'v PageView<'_>) -> Option<Box<dyn Fn(NodeId) -> Option<rl_dom::output::Shown> + 'v>> {
        let b = built(view); let what = |s: &Styled| rl_dom::output::Shown { gone: s.cs.display == Display::None || content_hidden(&s.cs), hidden: s.cs.visibility != Visibility::Visible };
        Some(Box::new(move |n| if let Some(s) = b.styles.get(&n) { Some(what(s)) } else if view.doc.is_element(n) { below_none(view, &b, n).as_ref().map(what) } else { None }))
    }
    fn computed_all(&self, view: &PageView, node: NodeId, props: &[&str]) -> Vec<Option<String>> {
        if node == NIL || node as usize >= view.doc.nodes.len() || !view.doc.is_element(node) { return vec![]; }
        // A node with a style was laid out, so it is in the document: no walk up to the root.
        let b = built(view); let Some(st) = b.styles.get(&node).cloned().or_else(|| below_none(view, &b, node)) else { return vec![] };
        let bx = b.tree.by_node.get(&node).copied(); let (bx, used) = (bx.map(|i| &b.tree.boxes[i]), bx.and_then(|i| b.margins.get(&i)).copied());
        props.iter().map(|p| value(&st, bx, used, p)).collect()
    }
    fn computed_pseudo(&self, view: &PageView, node: NodeId, after: bool, prop: &str) -> Option<String> {
        if node == NIL || node as usize >= view.doc.nodes.len() || !view.doc.is_element(node) { return None; }
        let s = built(view).pseudo.get(&(node, after)).cloned()?;
        if prop.eq_ignore_ascii_case("content") { return Some(s.content.map_or("none".into(), |t| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))) }
        value(&s.style, None, None, prop)
    }
    fn veil<'v>(&self, view: &'v PageView<'_>, always: bool) -> Option<Veil<'v>> {
        let marks = crate::style::veiled(view); if marks.is_empty() && !always { return None }
        let d: &Document = view.doc; let all = RefCell::new(None::<Styles>);
        Some(Veil { marks, look: Box::new(move |n| {
            let mut all = all.borrow_mut(); let all = all.get_or_insert_with(|| Styles::new(view)); let s = all.at(d, n).0; let mut hidden = s.cs.visibility != Visibility::Visible;
            // what an animation does to it is not known, so it counts as shown; its content inherits that
            if hidden && s.cs.display != Display::None {
                let mut p = n; while p != NIL { if d.is_element(p) { let a = all.at(d, p).0; if a.cs.visibility == Visibility::Visible { break } if animated(&a.cs) { hidden = false; break } } p = d.node(p).parent }
            }
            Some(rl_dom::output::Shown { gone: s.cs.display == Display::None || content_hidden(&s.cs), hidden })
        }) })
    }
    fn hides(&self, view: &PageView, nodes: &[NodeId]) -> Vec<bool> {
        let d: &Document = view.doc; let mut st = Styles::new(view);
        nodes.iter().map(|&n| { let (s, gone) = st.at(d, n); gone || s.cs.visibility != Visibility::Visible }).collect()
    }
}
fn animated(s: &ComputedStyle) -> bool { ["animation", "animation-name"].iter().any(|k| s.other.get(*k).is_some_and(|v| !v.is_empty() && &**v != "none")) }
fn content_hidden(s: &ComputedStyle) -> bool { s.other.get("content-visibility").is_some_and(|v| &**v == "hidden") }
/// What hides single elements, without a layout and without fonts
struct Styles { st: Styler, known: FxHashMap<NodeId, (Styled, bool, NodeId)> }
impl Styles {
    fn new(view: &PageView) -> Self { let mut st = Styler::new(view); st.hiding_only = true; Styles { st, known: FxHashMap::default() } }
    /// The style of an element, and whether something around it or itself keeps it from being drawn
    fn at(&mut self, d: &Document, n: NodeId) -> (Styled, bool) {
        let (st, known) = (&mut self.st, &mut self.known);
        // Up to the root or to something known, then down again, as styles are inherited. Each element with the tree whose sheets apply to it.
        let (mut chain, mut p, mut cur, mut tree) = (Vec::<(NodeId, NodeId)>::new(), n, (st.root(), false, rl_dom::DOC), 0);
        while p != NIL {
            if let Some(k) = known.get(&p) { cur = k.clone(); for c in &mut chain[tree..] { c.1 = k.2 } break }
            if d.is_element(p) { chain.push((p, rl_dom::DOC)) }
            p = if let NodeData::ShadowRoot { host, .. } = &d.node(p).data { for c in &mut chain[tree..] { c.1 = p } tree = chain.len(); *host } else { d.node(p).parent };
        }
        for (n, tree) in chain.into_iter().rev() {
            let s = st.style(d, n, &cur.0, tree); let gone = cur.1 || s.cs.display == Display::None || s.cs.opacity == 0.0;
            cur = (s, gone, tree); known.insert(n, cur.clone());
        }
        (cur.0, cur.1)
    }
}
/// Style of an element that layout never visited: inside display:none, or deeper than `MAX_DEPTH`. None outside the document.
fn below_none(view: &PageView, b: &Built, node: NodeId) -> Option<Styled> {
    let mut late = b.late.borrow_mut(); let st = late.get_or_insert_with(|| crate::style::Styler::new(view));
    let known = |st: &crate::style::Styler, p| b.styles.get(&p).or_else(|| st.styles.get(&p)).cloned();
    if let Some(s) = known(st, node) { return Some(s); }
    let mut chain = vec![node]; let mut p = view.doc.node(node).parent; let mut cur;
    loop {
        if p == NIL { return None; }
        cur = known(st, p); if cur.is_some() || p == rl_dom::DOC { break; }
        chain.push(p); p = view.doc.node(p).parent
    }
    let root = view.doc.document_element(); if let Some(r) = b.styles.get(&root) { st.set_root_font(r.cs.font_size) }
    let mut cur = cur.take().unwrap_or_else(|| st.root());
    for n in chain.into_iter().rev() { cur = st.style(view.doc, n, &cur, rl_dom::DOC) }
    Some(cur)
}
pub(crate) fn window(v: &PageView) -> [f32; 2] { [v.viewport.width as f32, v.viewport.height as f32] }

fn px(v: f32) -> String { let r = (v * 10000.0).round() / 10000.0; format!("{}px", if r == 0.0 { 0.0 } else { r }) }
fn len(l: &Length) -> String { match l { Length::Auto => "auto".into(), Length::Px(v) => px(*v), Length::Percent(p) => format!("{}%", (p * 1e6).round() / 1e4), Length::Calc { px: v, pct } => format!("calc({}% + {})", (pct * 1e6).round() / 1e4, px(*v)), Length::MinContent => "min-content".into(), Length::MaxContent => "max-content".into(), Length::FitContent => "fit-content".into() } }
/// "InlineBlock" -> "inline-block"
fn kebab(d: impl std::fmt::Debug) -> String { let mut o = String::new(); for c in format!("{d:?}").chars() { if c.is_uppercase() { if !o.is_empty() { o.push('-') } o.push(c.to_ascii_lowercase()) } else { o.push(c) } } o }
fn shadows(v: &[Shadow], spread: bool) -> String { if v.is_empty() { return "none".into(); } v.iter().map(|s| { let mut o = format!("{} {} {} {}", s.color.css(), px(s.x), px(s.y), px(s.blur)); if spread { o += &format!(" {}", px(s.spread)) } if s.inset { o += " inset" } o }).collect::<Vec<_>>().join(", ") }
fn side(p: &str) -> Option<usize> { ["top", "right", "bottom", "left"].iter().position(|s| p == *s) }
fn four(v: [String; 4]) -> String { if v[1] == v[3] { if v[0] == v[2] { if v[0] == v[1] { return v[0].clone(); } return format!("{} {}", v[0], v[1]); } return format!("{} {} {}", v[0], v[1], v[2]); } v.join(" ") }

fn value(st: &Styled, bx: Option<&LayoutBox>, used: Option<[f32; 4]>, prop: &str) -> Option<String> {
    let s = &*st.cs;
    if prop.starts_with("--") { return Some(st.vars.get(prop).map(|v| v.to_string()).unwrap_or_default()); }
    let p = prop.to_ascii_lowercase(); let bx = bx.filter(|b| !(s.display == Display::Inline && !b.replaced));
    let pad = |i: usize| bx.map_or_else(|| len(&s.padding[i]), |b| { let e = [b.content[1] - b.rect[1], b.rect[0] + b.rect[2] - b.content[0] - b.content[2], b.rect[1] + b.rect[3] - b.content[1] - b.content[3], b.content[0] - b.rect[0]][i]; px((e - b.border[i]).max(0.0)) });
    let size = |i: usize, l: &Length| bx.map_or_else(|| len(l), |b| px(if s.border_box { b.rect[2 + i] } else { b.content[2 + i] }));
    let lmax = |l: &Length| if *l == Length::Auto { "none".into() } else { len(l) };
    let bw = |i: usize| px(s.border_width[i]);
    Some(match p.as_str() {
        "display" => if s.display == Display::TableRowGroup { "table-row-group".into() } else { kebab(s.display) }, "position" => kebab(s.position), "float" | "css-float" | "cssfloat" => kebab(s.float), "clear" => kebab(s.clear), "visibility" => kebab(s.visibility), "opacity" => format!("{}", s.opacity),
        "overflow-x" => kebab(s.overflow_x), "overflow-y" => kebab(s.overflow_y), "overflow" => { let (a, b) = (kebab(s.overflow_x), kebab(s.overflow_y)); if a == b { a } else { format!("{a} {b}") } }
        "z-index" => s.z_index.map_or("auto".into(), |z| z.to_string()), "pointer-events" => if s.pointer_events_none { "none" } else { "auto" }.into(),
        "color" => s.color.css(), "background-color" => s.background_color.css(), "outline-color" => s.outline_color.css(), "outline-width" => px(s.outline_width), "outline-style" => kebab(s.outline_style),
        "background-image" => s.other.get("background-image").map_or("none".into(), |v| v.to_string()),
        "font-size" => px(s.font_size), "font-weight" => s.font_weight.to_string(), "font-style" => kebab(s.font_style), "line-height" => if s.line_height_normal { "normal".into() } else { px(s.line_height) },
        "font-family" => s.font_family.iter().map(|f| if f.contains(' ') { format!("\"{f}\"") } else { f.clone() }).collect::<Vec<_>>().join(", "),
        "letter-spacing" => if s.letter_spacing == 0.0 { "normal".into() } else { px(s.letter_spacing) }, "word-spacing" => px(s.word_spacing), "text-align" => kebab(s.text_align), "text-indent" => len(&s.text_indent), "text-transform" => kebab(s.text_transform),
        "white-space" => kebab(s.white_space), "vertical-align" => match s.vertical_align { VerticalAlign::Px(v) => px(v), v => kebab(v) }, "text-overflow" => if s.ellipsis { "ellipsis" } else { "clip" }.into(), "direction" => if s.rtl { "rtl" } else { "ltr" }.into(),
        "text-decoration" | "text-decoration-line" => { let d = s.text_decoration; let mut v = vec![]; if d.underline { v.push("underline") } if d.overline { v.push("overline") } if d.line_through { v.push("line-through") } if v.is_empty() { "none".into() } else { v.join(" ") } }
        "text-decoration-color" => s.text_decoration_color.unwrap_or(s.color).css(), "list-style-type" => kebab(s.list_style), "list-style-position" => if s.list_inside { "inside" } else { "outside" }.into(),
        "transform" => match (s.transform, bx) { (Some(m), _) => matrix(m), (None, Some(b)) => b.style.transform.map_or("none".into(), matrix), _ => s.other.get("transform").map_or("none".into(), |v| v.to_string()) }, "object-fit" => kebab(s.object_fit),
        "box-shadow" => shadows(&s.box_shadow, true), "text-shadow" => shadows(&s.text_shadow, false), "box-sizing" => if s.border_box { "border-box" } else { "content-box" }.into(), "aspect-ratio" => s.aspect_ratio.map_or("auto".into(), |r| format!("{r} / 1")),
        "width" | "inline-size" => size(0, &s.width), "height" | "block-size" => size(1, &s.height), "min-width" => len(&s.min_width), "min-height" => len(&s.min_height), "max-width" => lmax(&s.max_width), "max-height" => lmax(&s.max_height),
        "margin" => four(std::array::from_fn(|i| len(&s.margin[i]))), "padding" => four(std::array::from_fn(pad)), "border-width" => four(std::array::from_fn(bw)), "border-style" => four(std::array::from_fn(|i| kebab(s.border_style[i]))), "border-color" => four(std::array::from_fn(|i| s.border_color[i].css())), "border-radius" => four(std::array::from_fn(|i| len(&s.border_radius[i]))),
        "border-top-left-radius" => len(&s.border_radius[0]), "border-top-right-radius" => len(&s.border_radius[1]), "border-bottom-right-radius" => len(&s.border_radius[2]), "border-bottom-left-radius" => len(&s.border_radius[3]),
        "border" => format!("{} {} {}", bw(0), kebab(s.border_style[0]), s.border_color[0].css()),
        "top" | "right" | "bottom" | "left" => len(&s.inset[side(&p)?]),
        "content" => "normal".into(),
        q => {
            if let Some(i) = q.strip_prefix("margin-").and_then(side) { if let (Length::Auto | Length::Percent(_), Some(b)) = (s.margin[i], used) { return Some(px(b[i])); } return Some(len(&s.margin[i])); }
            if let Some(i) = q.strip_prefix("padding-").and_then(side) { return Some(pad(i)); }
            if let Some(r) = q.strip_prefix("border-") { if let Some((sd, k)) = r.split_once('-') { if let Some(i) = side(sd) { match k { "width" => return Some(bw(i)), "style" => return Some(kebab(s.border_style[i])), "color" => return Some(s.border_color[i].css()), _ => {} } } } }
            if let Some(v) = s.other.get(q) { return Some(v.to_string()); }
            match q { "flex-direction" => "row", "flex-wrap" => "nowrap", "flex-grow" | "order" | "transition-delay" | "animation-delay" => "0", "flex-shrink" => "1", "cursor" | "flex-basis" | "align-self" | "justify-self" | "user-select" | "will-change" | "touch-action" | "clip" | "grid-row-start" | "grid-row-end" | "grid-column-start" | "grid-column-end" | "grid-auto-rows" | "grid-auto-columns" | "scroll-behavior" | "appearance" | "table-layout" | "isolation" | "word-break" => if q == "word-break" { "normal" } else { "auto" },
                "align-items" | "align-content" | "justify-content" | "justify-items" | "row-gap" | "column-gap" | "gap" | "overflow-wrap" | "mix-blend-mode" => "normal", "filter" | "backdrop-filter" | "clip-path" | "mask-image" | "grid-template-columns" | "grid-template-rows" | "grid-template-areas" | "animation-name" | "will-change-contents" | "perspective" | "contain" | "resize" => "none",
                "transition-duration" | "animation-duration" => "0s", "transition-property" => "all", "border-collapse" => "separate", "border-spacing" => "0px 0px", "background-repeat" => "repeat", "background-position" => "0% 0%", "background-size" => "auto", "grid-auto-flow" => "row", _ => return None }.into()
        }
    })
}
fn matrix(m: [f32; 6]) -> String { format!("matrix({})", m.iter().map(|v| format!("{}", (v * 1e6).round() / 1e6)).collect::<Vec<_>>().join(", ")) }
