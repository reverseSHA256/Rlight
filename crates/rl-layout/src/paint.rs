//! Paints a LayoutTree into a pixmap.
use crate::images::{Images, Img};
use crate::text::{self, TextStyle};
use crate::*;
use cosmic_text::{Command, SwashContent};
use rl_dom::NodeId;
use rustc_hash::FxHashMap;
use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::{
    BlendMode, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

/// What a replaced element shows.
#[derive(Clone, Debug)]
pub enum Content {
    /// Absolute URL and the text to show when it did not load
    Image { url: String, alt: String },
    Svg(String),
    /// Value of a form control; `dim` for placeholders
    Text { text: String, dim: bool, multiline: bool, center: bool },
    Check { on: bool, radio: bool },
    Range(f32),
    Arrow(String),
    /// The page in a child window. It is painted straight into the picture, so a large frame needs no picture of its own.
    Page { scene: Arc<Scene>, images: Arc<Images>, scroll: (f32, f32) },
}
/// Everything painting needs; can move to another thread.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub tree: LayoutTree,
    pub contents: FxHashMap<NodeId, Content>,
    pub base_url: String,
    /// Rects and absolute URLs of links, for PDF
    pub links: Vec<([f32; 4], String)>,
    pub title: String,
}
#[derive(Clone, Copy, Debug)]
pub struct PaintArea {
    /// Page area in CSS pixels
    pub x: f32, pub y: f32, pub w: f32, pub h: f32,
    pub scale: f32,
    /// None = transparent
    pub base: Option<Color>,
    pub backgrounds: bool,
}

type R4 = [f32; 4]; // left, top, right, bottom
fn isect(a: R4, b: R4) -> R4 { [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])] }
fn union(a: R4, b: R4) -> R4 { [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])] }
fn is_empty(a: R4) -> bool { !(a[2] > a[0] && a[3] > a[1]) }
fn inside(a: R4, o: R4) -> bool { a[0] >= o[0] && a[1] >= o[1] && a[2] <= o[2] && a[3] <= o[3] }
fn ltrb(r: [f32; 4]) -> R4 { [r[0], r[1], r[0] + r[2], r[1] + r[3]] }
fn map_rect(ts: Transform, r: R4) -> R4 {
    let mut p = [Point::from_xy(r[0], r[1]), Point::from_xy(r[2], r[1]), Point::from_xy(r[2], r[3]), Point::from_xy(r[0], r[3])];
    ts.map_points(&mut p);
    let f = |g: fn(f32, f32) -> f32, v: fn(&Point) -> f32| p.iter().map(v).reduce(g).unwrap_or(0.0);
    [f(f32::min, |p| p.x), f(f32::min, |p| p.y), f(f32::max, |p| p.x), f(f32::max, |p| p.y)]
}
fn col(c: Color) -> tiny_skia::Color { tiny_skia::Color::from_rgba(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a.clamp(0.0, 1.0)).unwrap_or(tiny_skia::Color::TRANSPARENT) }
fn paint_of<'a>(shader: Shader<'a>) -> Paint<'a> { Paint { shader, anti_alias: true, ..Default::default() } }
fn solid(c: Color) -> Paint<'static> { paint_of(Shader::SolidColor(col(c))) }
fn dark(c: Color, f: f32) -> Color { Color { r: (c.r as f32 * f) as u8, g: (c.g as f32 * f) as u8, b: (c.b as f32 * f) as u8, a: c.a } }

/// Corner radii (x, y): tl, tr, br, bl
type Radii = [(f32, f32); 4];
fn radii(st: &ComputedStyle, w: f32, h: f32) -> Radii {
    let mut r: Radii = std::array::from_fn(|i| (st.border_radius[i].resolve(w).unwrap_or(0.0).max(0.0), st.border_radius[i].resolve(h).unwrap_or(0.0).max(0.0)));
    let f = [(w, r[0].0 + r[1].0), (h, r[1].1 + r[2].1), (w, r[2].0 + r[3].0), (h, r[3].1 + r[0].1)].iter().filter(|(_, s)| *s > 0.0).map(|(l, s)| l / s).fold(1.0f32, f32::min);
    if f < 1.0 { for c in &mut r { c.0 *= f; c.1 *= f; } }
    r
}
fn shrink(r: Radii, b: [f32; 4]) -> Radii {
    let g = |v: f32, d: f32| if v <= 0.0 { 0.0 } else { (v - d).max(0.0) };
    [(g(r[0].0, b[3]), g(r[0].1, b[0])), (g(r[1].0, b[1]), g(r[1].1, b[0])), (g(r[2].0, b[1]), g(r[2].1, b[2])), (g(r[3].0, b[3]), g(r[3].1, b[2]))]
}
fn round(r: &Radii) -> bool { r.iter().any(|c| c.0 > 0.05 && c.1 > 0.05) }
fn add_rrect(pb: &mut PathBuilder, b: R4, r: &Radii) {
    let [l, t, rr, bt] = b;
    if !round(r) { if let Some(x) = Rect::from_ltrb(l, t, rr, bt) { pb.push_rect(x) } return; }
    const K: f32 = 0.447_715_3; // 1 - kappa
    pb.move_to(l + r[0].0, t);
    pb.line_to(rr - r[1].0, t);
    pb.cubic_to(rr - r[1].0 * K, t, rr, t + r[1].1 * K, rr, t + r[1].1);
    pb.line_to(rr, bt - r[2].1);
    pb.cubic_to(rr, bt - r[2].1 * K, rr - r[2].0 * K, bt, rr - r[2].0, bt);
    pb.line_to(l + r[3].0, bt);
    pb.cubic_to(l + r[3].0 * K, bt, l, bt - r[3].1 * K, l, bt - r[3].1);
    pb.line_to(l, t + r[0].1);
    pb.cubic_to(l, t + r[0].1 * K, l + r[0].0 * K, t, l + r[0].0, t);
    pb.close();
}
fn rrect(b: R4, r: &Radii) -> Option<Path> { let mut pb = PathBuilder::new(); add_rrect(&mut pb, b, r); pb.finish() }
fn poly(p: &[(f32, f32)]) -> Option<Path> { let mut pb = PathBuilder::new(); pb.move_to(p[0].0, p[0].1); for q in &p[1..] { pb.line_to(q.0, q.1) } pb.close(); pb.finish() }

/// Clip in device pixels: a rectangle plus any number of rounded or rotated shapes.
struct ClipState { rect: R4, shapes: Vec<(Path, R4)>, mask: OnceCell<Option<Mask>> }
type ClipRef = Rc<ClipState>;
impl ClipState {
    fn new(rect: R4, shapes: Vec<(Path, R4)>) -> ClipRef { Rc::new(ClipState { rect, shapes, mask: OnceCell::new() }) }
}
struct Surface { pm: Pixmap, x: f32, y: f32 }

struct Painter<'a> {
    s: &'a Scene,
    images: &'a Images,
    surf: Surface,
    sized: FxHashMap<(usize, u32, u32), Option<Arc<Pixmap>>>,
    svgs: FxHashMap<NodeId, Option<Arc<Img>>>,
    backgrounds: bool,
    /// Inside the layer of a masked box
    masking: bool,
}

/// Paints one area of the page.
pub fn paint(scene: &Scene, images: &Images, a: PaintArea) -> anyhow::Result<Pixmap> {
    let (w, h) = ((a.w * a.scale).round().max(1.0), (a.h * a.scale).round().max(1.0));
    if w > 32_767.0 || h > 65_535.0 || w * h > 400_000_000.0 { anyhow::bail!("image of {w} x {h} pixels is too large; use a clip or a smaller scale"); }
    let mut pm = Pixmap::new(w as u32, h as u32).ok_or_else(|| anyhow::anyhow!("cannot allocate a {w} x {h} image"))?;
    if let Some(c) = a.base { pm.fill(col(c)); }
    if a.backgrounds && scene.tree.background.a > 0.0 {
        if let Some(r) = Rect::from_xywh(0.0, 0.0, w, h) { pm.fill_rect(r, &solid(scene.tree.background), Transform::identity(), None); }
    }
    let ts = Transform::from_row(a.scale, 0.0, 0.0, a.scale, -a.x * a.scale, -a.y * a.scale);
    let mut p = Painter { s: scene, images, surf: Surface { pm, x: 0.0, y: 0.0 }, sized: Default::default(), svgs: Default::default(), backgrounds: a.backgrounds, masking: false };
    if !scene.tree.boxes.is_empty() { p.stacking(0, ts, ClipState::new([0.0, 0.0, w, h], vec![])); }
    Ok(p.surf.pm)
}

struct Deferred { idx: usize, clip: ClipRef, z: i32 }
/// Clips seen by normal, absolute and fixed descendants
#[derive(Clone)]
struct Clips { flow: ClipRef, abs: ClipRef, root: ClipRef }

impl<'a> Painter<'a> {
    fn device(&self, ts: Transform) -> Transform { ts.post_translate(-self.surf.x, -self.surf.y) }

    /// Draws with the current clip. `f` gets the pixmap, transform and optional mask.
    fn with_clip(&mut self, bounds: R4, clip: &ClipRef, ts: Transform, f: impl FnOnce(&mut Pixmap, Transform, Option<&Mask>)) {
        let vis = isect(bounds, clip.rect);
        if is_empty(vis) { return; }
        let dts = self.device(ts);
        if inside(bounds, clip.rect) && clip.shapes.iter().all(|s| inside(vis, s.1)) { return f(&mut self.surf.pm, dts, None); }
        let (ox, oy, w, h) = (self.surf.x, self.surf.y, self.surf.pm.width(), self.surf.pm.height());
        let m = clip.mask.get_or_init(|| {
            let mut m = Mask::new(w, h)?;
            let r = clip.rect;
            m.fill_path(&PathBuilder::from_rect(Rect::from_ltrb(r[0] - ox, r[1] - oy, r[2] - ox, r[3] - oy)?), FillRule::Winding, true, Transform::identity());
            for (p, _) in &clip.shapes { m.intersect_path(p, FillRule::Winding, true, Transform::from_translate(-ox, -oy)); }
            Some(m)
        });
        if let Some(m) = m { f(&mut self.surf.pm, dts, Some(m)) }
    }
    fn fill(&mut self, path: Option<Path>, rule: FillRule, paint: &Paint, ts: Transform, clip: &ClipRef) {
        let Some(path) = path else { return };
        let b = path.bounds();
        let d = map_rect(ts, [b.left(), b.top(), b.right(), b.bottom()]);
        self.with_clip([d[0] - 1.0, d[1] - 1.0, d[2] + 1.0, d[3] + 1.0], clip, ts, |pm, ts, m| pm.fill_path(&path, paint, rule, ts, m));
    }
    /// Axis-aligned rectangle, clipped without a mask when possible and snapped to whole pixels.
    fn fill_rect(&mut self, r: R4, paint: &Paint, ts: Transform, clip: &ClipRef) {
        if is_empty(r) { return; }
        if ts.is_scale_translate() && ts.sx > 0.0 && ts.sy > 0.0 {
            let mut d = map_rect(ts, r);
            for i in 0..2 {
                let (a, b) = (d[i].round(), d[i + 2].round());
                if b > a { d[i] = a; d[i + 2] = b; }
            }
            let v = isect(d, clip.rect);
            if is_empty(v) { return; }
            if clip.shapes.iter().all(|s| inside(v, s.1)) {
                // back to user space so that shaders keep their coordinates
                let u = [(v[0] - ts.tx) / ts.sx, (v[1] - ts.ty) / ts.sy, (v[2] - ts.tx) / ts.sx, (v[3] - ts.ty) / ts.sy];
                let dts = self.device(ts);
                if let Some(x) = Rect::from_ltrb(u[0], u[1], u[2], u[3]) {
                    let whole = v.iter().all(|c| (c - c.round()).abs() < 0.01);
                    let mut p = paint.clone();
                    p.anti_alias = !whole;
                    self.surf.pm.fill_rect(x, &p, dts, None);
                }
                return;
            }
        }
        self.fill(Rect::from_ltrb(r[0], r[1], r[2], r[3]).map(PathBuilder::from_rect), FillRule::Winding, paint, ts, clip);
    }
    fn fill_shape(&mut self, r: R4, rad: &Radii, paint: &Paint, ts: Transform, clip: &ClipRef) {
        if is_empty(r) { return; }
        if round(rad) { self.fill(rrect(r, rad), FillRule::Winding, paint, ts, clip) } else { self.fill_rect(r, paint, ts, clip) }
    }
    fn clip_to(&self, clip: &ClipRef, r: R4, rad: &Radii, ts: Transform) -> ClipRef {
        let d = map_rect(ts, r);
        let rect = isect(clip.rect, d);
        let mut shapes = clip.shapes.clone();
        let straight = ts.is_scale_translate();
        if !is_empty(r) && (round(rad) || !straight) && let Some(p) = rrect(r, rad).and_then(|p| p.transform(ts)) {
            let safe = if straight {
                // a rectangle that the corners never touch
                let k = |f: fn(&(f32, f32)) -> f32, s: f32| rad.iter().map(f).fold(0.0, f32::max) * 0.3 * s.abs() + 0.5;
                let (x, y) = (k(|c| c.0, ts.sx), k(|c| c.1, ts.sy));
                [d[0] + x, d[1] + y, d[2] - x, d[3] - y]
            } else { [0.0; 4] };
            shapes.push((p, safe));
        }
        ClipState::new(rect, shapes)
    }
    /// Runs `f` on a transparent layer covering `bounds` (device space) and returns the layer.
    fn layer(&mut self, bounds: R4, f: impl FnOnce(&mut Self)) -> Option<Surface> {
        let b = [bounds[0].floor(), bounds[1].floor(), bounds[2].ceil(), bounds[3].ceil()];
        if is_empty(b) || (b[2] - b[0]) as f64 * (b[3] - b[1]) as f64 > 200e6 { return None; }
        let new = Surface { pm: Pixmap::new((b[2] - b[0]) as u32, (b[3] - b[1]) as u32)?, x: b[0], y: b[1] };
        let old = std::mem::replace(&mut self.surf, new);
        f(self);
        Some(std::mem::replace(&mut self.surf, old))
    }
    fn draw_layer(&mut self, l: &Surface, opacity: f32, clip: &ClipRef) {
        let b = [l.x, l.y, l.x + l.pm.width() as f32, l.y + l.pm.height() as f32];
        let sh = Pattern::new(l.pm.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, opacity, Transform::from_translate(l.x, l.y));
        self.fill_rect(b, &paint_of(sh), Transform::identity(), clip);
    }

    /// Device bounds of a box and everything below it.
    fn subtree(&self, i: usize, ts: Transform, depth: u32) -> R4 {
        let b = &self.s.tree.boxes[i];
        let ts = if depth == 0 { ts } else { self.transform(i, ts) };
        let mut e = b.style.outline_width;
        for s in b.style.box_shadow.iter().filter(|s| !s.inset) { e = e.max(s.x.abs().max(s.y.abs()) + s.spread + s.blur); }
        let r = ltrb(b.rect);
        let mut o = map_rect(ts, [r[0] - e, r[1] - e, r[2] + e, r[3] + e]);
        for t in &b.text {
            let e = t.style.font_size * 0.5 + t.style.text_shadow.iter().map(|s| s.x.abs().max(s.y.abs()) + s.blur).fold(0.0, f32::max);
            o = union(o, map_rect(ts, [t.x - e, t.y - e, t.x + t.width + e, t.y + t.line_height + e]));
        }
        if depth < 2000 { for &c in &b.children { if c != i { o = union(o, self.subtree(c, ts, depth + 1)); } } }
        o
    }
    fn transform(&self, i: usize, ts: Transform) -> Transform {
        let b = &self.s.tree.boxes[i];
        let Some(m) = b.style.transform else { return ts };
        let (ox, oy) = (b.rect[0] + b.style.transform_origin.0.resolve(b.rect[2]).unwrap_or(0.0), b.rect[1] + b.style.transform_origin.1.resolve(b.rect[3]).unwrap_or(0.0));
        ts.pre_translate(ox, oy).pre_concat(Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5])).pre_translate(-ox, -oy)
    }

    fn stacking(&mut self, i: usize, ts: Transform, clip: ClipRef) {
        let ts = self.transform(i, ts);
        if !ts.is_finite() || ts.sx * ts.sy - ts.kx * ts.ky == 0.0 { return; }
        let o = self.s.tree.boxes[i].style.opacity;
        if o <= 0.0 { return; }
        if o >= 1.0 { return self.context(i, ts, clip); }
        let b = isect(self.subtree(i, ts, 0), clip.rect);
        let inner = ClipState::new(b, vec![]);
        if let Some(l) = self.layer(b, |p| p.context(i, ts, inner)) { self.draw_layer(&l, o, &clip); }
    }
    fn context(&mut self, i: usize, ts: Transform, clip: ClipRef) {
        let clips = Clips { flow: clip.clone(), abs: clip.clone(), root: clip };
        let inner = self.own(i, ts, &clips);
        let mut later = vec![];
        self.collect(i, ts, &inner, &mut later);
        later.sort_by_key(|d| d.z);
        let split = later.partition_point(|d| d.z < 0);
        for d in &later[..split] { self.stacking(d.idx, ts, d.clip.clone()); }
        self.flow(i, ts, &inner);
        for d in &later[split..] { self.stacking(d.idx, ts, d.clip.clone()); }
    }
    fn inner_clips(&self, i: usize, ts: Transform, c: &Clips) -> Clips {
        let b = &self.s.tree.boxes[i];
        let mut c = c.clone();
        if let Some(r) = b.clip {
            let rad = shrink(radii(&b.style, b.rect[2], b.rect[3]), b.border);
            c.flow = self.clip_to(&c.flow, ltrb(r), &rad, ts);
        }
        if b.style.position != Position::Static || b.style.transform.is_some() || i == 0 { c.abs = c.flow.clone(); }
        c
    }
    /// Finds the stacking boxes that belong to this context.
    fn collect(&mut self, i: usize, ts: Transform, clips: &Clips, out: &mut Vec<Deferred>) {
        let s = self.s;
        for &c in &s.tree.boxes[i].children {
            if c == i { continue; }
            let b = &s.tree.boxes[c];
            if b.stacking {
                let clip = match b.style.position { Position::Fixed => &clips.root, Position::Absolute => &clips.abs, _ => &clips.flow };
                out.push(Deferred { idx: c, clip: clip.clone(), z: b.z });
            } else {
                let inner = if b.clip.is_some() { self.inner_clips(c, ts, clips) } else { clips.clone() };
                self.collect(c, ts, &inner, out);
            }
        }
    }
    /// Children in normal flow, then the box's own text.
    fn flow(&mut self, i: usize, ts: Transform, clips: &Clips) {
        let s = self.s;
        let b = &s.tree.boxes[i];
        for &c in &b.children {
            if c == i || s.tree.boxes[c].stacking { continue; }
            let inner = self.own(c, ts, clips);
            self.flow(c, ts, &inner);
        }
        self.text(&b.text, ts, &clips.flow);
    }

    /// Background, border and replaced content of one box; returns the clips for its descendants.
    fn own(&mut self, i: usize, ts: Transform, clips: &Clips) -> Clips {
        let s = self.s;
        let b = &s.tree.boxes[i];
        let st = &*b.style;
        if !st.mask.is_empty() && !self.masking {
            // the box is painted on a layer of its own, then cut out with the alpha of the mask images
            let r = ltrb(b.rect); let area = isect(map_rect(ts, r), clips.flow.rect);
            let inner = Clips { flow: ClipState::new(area, vec![]), abs: clips.abs.clone(), root: clips.root.clone() };
            self.masking = true;
            let l = self.layer(area, |p| { p.own(i, ts, &inner); });
            let m = self.layer(area, |p| for l in st.mask.iter().rev() { p.background(l, r, r, &Radii::default(), ts, &inner.flow) });
            self.masking = false;
            if let (Some(mut l), Some(m)) = (l, m) { l.pm.draw_pixmap(0, 0, m.pm.as_ref(), &tiny_skia::PixmapPaint { blend_mode: BlendMode::DestinationIn, ..Default::default() }, Transform::identity(), None); self.draw_layer(&l, 1.0, &clips.flow); }
            return if b.clip.is_some() || st.position != Position::Static { self.inner_clips(i, ts, clips) } else { clips.clone() };
        }
        let clip = &clips.flow;
        // boxes without an element are ::before, ::after and lines of text; the last have a style that paints nothing
        if st.visibility == Visibility::Visible {
            let one = [b.rect];
            let frags: &[[f32; 4]] = if b.fragments.is_empty() { &one } else { &b.fragments };
            let n = frags.len();
            for (k, f) in frags.iter().enumerate() {
                let mut bw = b.border;
                if n > 1 { if k > 0 { bw[3] = 0.0; } if k + 1 < n { bw[1] = 0.0; } }
                self.decorations(st, *f, bw, ts, clip, i == 0);
            }
            if !b.anonymous && (b.replaced || s.contents.contains_key(&b.node)) { self.replaced(b, ts, clip); }
        }
        if b.clip.is_some() || st.position != Position::Static { self.inner_clips(i, ts, clips) } else { clips.clone() }
    }
    fn decorations(&mut self, st: &ComputedStyle, rect: [f32; 4], bw: [f32; 4], ts: Transform, clip: &ClipRef, root: bool) {
        let r = ltrb(rect);
        let e = st.outline_width + st.box_shadow.iter().map(|s| s.x.abs().max(s.y.abs()) + s.spread.abs() + s.blur * 1.5).fold(0.0, f32::max);
        if is_empty(isect(map_rect(ts, [r[0] - e, r[1] - e, r[2] + e, r[3] + e]), clip.rect)) { return; }
        let rad = radii(st, rect[2], rect[3]);
        let pad = [r[0] + bw[3], r[1] + bw[0], r[2] - bw[1], r[3] - bw[2]];
        if self.backgrounds {
            for s in st.box_shadow.iter().rev().filter(|s| !s.inset) { self.shadow(s, r, &rad, ts, clip); }
            if !(root && self.s.tree.background == st.background_color) && st.background_color.a > 0.0 { self.fill_shape(r, &rad, &solid(st.background_color), ts, clip); }
            for l in st.background.iter().rev() { self.background(l, r, pad, &rad, ts, clip); }
            for s in st.box_shadow.iter().rev().filter(|s| s.inset) { self.inset_shadow(s, pad, &shrink(rad, bw), ts, clip); }
        }
        if bw.iter().any(|w| *w > 0.0) { self.border(st, r, bw, &rad, ts, clip); }
        if st.outline_width > 0.0 && !matches!(st.outline_style, BorderStyle::None | BorderStyle::Hidden) {
            let w = st.outline_width;
            let o = [r[0] - w, r[1] - w, r[2] + w, r[3] + w];
            let out: Radii = rad.map(|c| if c.0 > 0.0 { (c.0 + w, c.1 + w) } else { c });
            self.ring(o, &out, r, &rad, st.outline_color, ts, clip);
        }
    }
    fn ring(&mut self, o: R4, or: &Radii, i: R4, ir: &Radii, c: Color, ts: Transform, clip: &ClipRef) {
        let mut pb = PathBuilder::new();
        add_rrect(&mut pb, o, or);
        if !is_empty(i) { add_rrect(&mut pb, i, ir); }
        self.fill(pb.finish(), FillRule::EvenOdd, &solid(c), ts, clip);
    }
    fn border(&mut self, st: &ComputedStyle, r: R4, w: [f32; 4], rad: &Radii, ts: Transform, clip: &ClipRef) {
        let inner = [r[0] + w[3], r[1] + w[0], r[2] - w[1], r[3] - w[2]];
        let live = |i: usize| w[i] > 0.0 && !matches!(st.border_style[i], BorderStyle::None | BorderStyle::Hidden);
        let sides: Vec<usize> = (0..4).filter(|&i| live(i)).collect();
        let Some(&f) = sides.first() else { return };
        let same = sides.iter().all(|&i| st.border_color[i] == st.border_color[f] && st.border_style[i] == BorderStyle::Solid);
        if same && round(rad) { return self.ring(r, rad, inner, &shrink(*rad, w), st.border_color[f], ts, clip); }
        let clip = &if round(rad) { self.clip_to(clip, r, rad, ts) } else { clip.clone() };
        for i in sides {
            let mut c = st.border_color[i];
            let style = st.border_style[i];
            let light_side = i == 0 || i == 3;
            match style {
                BorderStyle::Inset if light_side => c = dark(c, 0.6),
                BorderStyle::Outset if !light_side => c = dark(c, 0.6),
                BorderStyle::Groove if light_side => c = dark(c, 0.7),
                BorderStyle::Ridge if !light_side => c = dark(c, 0.7),
                _ => {}
            }
            // outer edge a-b, inner edge at depth k (0 = outer, 1 = inner)
            let band = |k0: f32, k1: f32| -> Option<Path> {
                let at = |k: f32| [r[0] + w[3] * k, r[1] + w[0] * k, r[2] - w[1] * k, r[3] - w[2] * k];
                let (o, n) = (at(k0), at(k1));
                poly(&match i {
                    0 => [(o[0], o[1]), (o[2], o[1]), (n[2], n[1]), (n[0], n[1])],
                    1 => [(o[2], o[1]), (o[2], o[3]), (n[2], n[3]), (n[2], n[1])],
                    2 => [(o[2], o[3]), (o[0], o[3]), (n[0], n[3]), (n[2], n[3])],
                    _ => [(o[0], o[3]), (o[0], o[1]), (n[0], n[1]), (n[0], n[3])],
                })
            };
            match style {
                BorderStyle::Dashed | BorderStyle::Dotted => {
                    let t = w[i];
                    let (a, b) = match i {
                        0 => ((r[0], r[1] + t / 2.0), (r[2], r[1] + t / 2.0)),
                        1 => ((r[2] - t / 2.0, r[1]), (r[2] - t / 2.0, r[3])),
                        2 => ((r[0], r[3] - t / 2.0), (r[2], r[3] - t / 2.0)),
                        _ => ((r[0] + t / 2.0, r[1]), (r[0] + t / 2.0, r[3])),
                    };
                    let mut pb = PathBuilder::new();
                    pb.move_to(a.0, a.1);
                    pb.line_to(b.0, b.1);
                    let dotted = style == BorderStyle::Dotted && t >= 2.0;
                    let dash = if dotted { vec![0.01, t * 2.0] } else if style == BorderStyle::Dotted { vec![t, t] } else { vec![t.max(1.0) * 3.0, t.max(1.0) * 2.0] };
                    let stroke = Stroke { width: t, line_cap: if dotted { tiny_skia::LineCap::Round } else { tiny_skia::LineCap::Butt }, dash: StrokeDash::new(dash, 0.0), ..Default::default() };
                    if let Some(p) = pb.finish() {
                        let d = map_rect(ts, [a.0 - t, a.1 - t, b.0 + t, b.1 + t]);
                        self.with_clip(d, clip, ts, |pm, ts, m| pm.stroke_path(&p, &solid(c), &stroke, ts, m));
                    }
                }
                BorderStyle::Double if w[i] >= 3.0 => {
                    self.fill(band(0.0, 1.0 / 3.0), FillRule::Winding, &solid(c), ts, clip);
                    self.fill(band(2.0 / 3.0, 1.0), FillRule::Winding, &solid(c), ts, clip);
                }
                _ => {
                    let (p, n) = ((i + 3) % 4, (i + 1) % 4);
                    if w[p] <= 0.0 && w[n] <= 0.0 || same {
                        let s = match i { 0 => [r[0], r[1], r[2], inner[1]], 1 => [inner[2], inner[1], r[2], inner[3]], 2 => [r[0], inner[3], r[2], r[3]], _ => [r[0], inner[1], inner[0], inner[3]] };
                        self.fill_rect(s, &solid(c), ts, clip);
                    } else { self.fill(band(0.0, 1.0), FillRule::Winding, &solid(c), ts, clip); }
                }
            }
        }
    }

    fn shadow(&mut self, s: &Shadow, r: R4, rad: &Radii, ts: Transform, clip: &ClipRef) {
        let sp = s.spread;
        let o = [r[0] + s.x - sp, r[1] + s.y - sp, r[2] + s.x + sp, r[3] + s.y + sp];
        if is_empty(o) || s.color.a <= 0.0 { return; }
        let srad: Radii = rad.map(|c| if c.0 > 0.0 { ((c.0 + sp).max(0.0), (c.1 + sp).max(0.0)) } else { c });
        let k = ts.sx.hypot(ts.ky);
        let blur = s.blur * k;
        let d = map_rect(ts, o);
        let lim = isect([d[0] - blur * 1.5 - 1.0, d[1] - blur * 1.5 - 1.0, d[2] + blur * 1.5 + 1.0, d[3] + blur * 1.5 + 1.0],
            [clip.rect[0] - blur * 1.5, clip.rect[1] - blur * 1.5, clip.rect[2] + blur * 1.5, clip.rect[3] + blur * 1.5]);
        let lc = ClipState::new(lim, vec![]);
        let Some(mut l) = self.layer(lim, |p| p.fill_shape(o, &srad, &solid(s.color), ts, &lc)) else { return };
        blur_pixmap(&mut l.pm, blur / 2.0);
        // the shadow is not visible under the box itself
        if let Some(p) = rrect(r, rad) {
            let paint = Paint { blend_mode: BlendMode::DestinationOut, ..solid(Color::BLACK) };
            l.pm.fill_path(&p, &paint, FillRule::Winding, ts.post_translate(-l.x, -l.y), None);
        }
        self.draw_layer(&l, 1.0, clip);
    }
    fn inset_shadow(&mut self, s: &Shadow, pad: R4, rad: &Radii, ts: Transform, clip: &ClipRef) {
        if is_empty(pad) || s.color.a <= 0.0 { return; }
        let hole = [pad[0] + s.x + s.spread, pad[1] + s.y + s.spread, pad[2] + s.x - s.spread, pad[3] + s.y - s.spread];
        let e = s.blur * 2.0 + s.x.abs().max(s.y.abs()) + s.spread.abs() + 2.0;
        let big = [pad[0] - e, pad[1] - e, pad[2] + e, pad[3] + e];
        let lim = map_rect(ts, big);
        let lc = ClipState::new(lim, vec![]);
        let Some(mut l) = self.layer(lim, |p| p.ring(big, &Radii::default(), hole, rad, s.color, ts, &lc)) else { return };
        blur_pixmap(&mut l.pm, s.blur * ts.sx.hypot(ts.ky) / 2.0);
        let c = self.clip_to(clip, pad, rad, ts);
        self.draw_layer(&l, 1.0, &c);
    }

    fn background(&mut self, l: &BgLayer, r: R4, pad: R4, rad: &Radii, ts: Transform, clip: &ClipRef) {
        let (pw, ph) = (pad[2] - pad[0], pad[3] - pad[1]);
        if pw <= 0.0 || ph <= 0.0 { return; }
        let img = match &l.image { BgImage::Url(u) => { let Some(i) = self.images.get(&crate::images::resolve_url(&self.s.base_url, u)) else { return }; Some(i.clone()) } _ => None };
        let nat = img.as_ref().map(|i| i.size());
        let (tw, th) = match (l.size, nat) {
            (BgSize::Auto, n) => n.unwrap_or((pw, ph)),
            (BgSize::Cover, Some((w, h))) => { let k = (pw / w).max(ph / h); (w * k, h * k) }
            (BgSize::Contain, Some((w, h))) => { let k = (pw / w).min(ph / h); (w * k, h * k) }
            (BgSize::Cover | BgSize::Contain, None) => (pw, ph),
            (BgSize::Size(w, h), n) => match (w.resolve(pw), h.resolve(ph), n) {
                (Some(w), Some(h), _) => (w, h),
                (Some(w), None, Some(n)) => (w, w * n.1 / n.0),
                (None, Some(h), Some(n)) => (h * n.0 / n.1, h),
                (w, h, n) => (w.unwrap_or(n.map_or(pw, |n| n.0)), h.unwrap_or(n.map_or(ph, |n| n.1))),
            },
        };
        if !(tw > 0.01 && th > 0.01) { return; }
        let x = pad[0] + l.pos.0.resolve(pw - tw).unwrap_or(0.0);
        let y = pad[1] + l.pos.1.resolve(ph - th).unwrap_or(0.0);
        let mut area = r;
        if !l.repeat.0 { area[0] = area[0].max(x); area[2] = area[2].min(x + tw); }
        if !l.repeat.1 { area[1] = area[1].max(y); area[3] = area[3].min(y + th); }
        if is_empty(area) { return; }
        let single = area[0] >= x - 0.01 && area[1] >= y - 0.01 && area[2] <= x + tw + 0.01 && area[3] <= y + th + 0.01;
        let clip = &if round(rad) && area != r { self.clip_to(clip, r, rad, ts) } else { clip.clone() };
        let rad = &if area == r { *rad } else { Radii::default() };
        let grad_paint = |s: Shader<'static>| Paint { force_hq_pipeline: true, ..paint_of(s) };
        if img.is_none() && (single || area == r && tw >= pw && th >= ph && x == pad[0] && y == pad[1]) {
            if let Some(s) = gradient(&l.image, x, y, tw, th) { self.fill_shape(area, rad, &grad_paint(s), ts, clip); }
            return;
        }
        let (kx, ky) = (ts.sx.hypot(ts.ky), ts.kx.hypot(ts.sy));
        let (dw, dh) = (((tw * kx).round().max(1.0)) as u32, ((th * ky).round().max(1.0)) as u32);
        let tile = match img {
            Some(i) => self.sized(&i, dw, dh),
            None => (|| {
                if dw as u64 * dh as u64 > 50_000_000 { return None; }
                let mut p = Pixmap::new(dw, dh)?;
                let s = gradient(&l.image, 0.0, 0.0, tw, th)?;
                p.fill_rect(Rect::from_xywh(0.0, 0.0, tw, th)?, &paint_of(s), Transform::from_scale(dw as f32 / tw, dh as f32 / th), None);
                Some(Arc::new(p))
            })(),
        };
        let Some(tile) = tile else { return };
        let sh = Pattern::new((*tile).as_ref(), if single { SpreadMode::Pad } else { SpreadMode::Repeat }, FilterQuality::Bilinear, 1.0,
            Transform::from_row(tw / tile.width() as f32, 0.0, 0.0, th / tile.height() as f32, x, y));
        self.fill_shape(area, rad, &paint_of(sh), ts, clip);
    }
    /// Image scaled for the device; small enlargements are left to the pattern filter.
    fn sized(&mut self, i: &Arc<Img>, w: u32, h: u32) -> Option<Arc<Pixmap>> {
        if let Img::Raster(p) = &**i && (w >= p.width() && h >= p.height() || w as u64 * h as u64 > 60_000_000) { return Some(p.clone()); }
        if self.sized.len() > 256 { self.sized.clear(); }
        self.sized.entry((Arc::as_ptr(i) as usize, w, h)).or_insert_with(|| i.at_size(w.min(8000), h.min(8000))).clone()
    }
    fn image(&mut self, i: &Arc<Img>, st: &ComputedStyle, area: R4, rad: &Radii, ts: Transform, clip: &ClipRef) {
        let (w, h) = (area[2] - area[0], area[3] - area[1]);
        let (nw, nh) = i.size();
        if w <= 0.0 || h <= 0.0 || nw <= 0.0 || nh <= 0.0 { return; }
        let fit = |k: f32| (nw * k, nh * k);
        let (iw, ih) = match st.object_fit {
            ObjectFit::Fill => (w, h),
            ObjectFit::Contain => fit((w / nw).min(h / nh)),
            ObjectFit::Cover => fit((w / nw).max(h / nh)),
            ObjectFit::None => (nw, nh),
            ObjectFit::ScaleDown => fit((w / nw).min(h / nh).min(1.0)),
        };
        let (x, y) = (area[0] + (w - iw) / 2.0, area[1] + (h - ih) / 2.0);
        let (kx, ky) = (ts.sx.hypot(ts.ky), ts.kx.hypot(ts.sy));
        let Some(px) = self.sized(i, (iw * kx).round().max(1.0) as u32, (ih * ky).round().max(1.0) as u32) else { return };
        let sh = Pattern::new((*px).as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::from_row(iw / px.width() as f32, 0.0, 0.0, ih / px.height() as f32, x, y));
        let vis = isect(area, [x, y, x + iw, y + ih]);
        self.fill_shape(vis, rad, &paint_of(sh), ts, clip);
    }

    fn replaced(&mut self, b: &LayoutBox, ts: Transform, clip: &ClipRef) {
        let s = self.s;
        let area = ltrb(b.content);
        let st = &*b.style;
        let Some(c) = s.contents.get(&b.node) else { return };
        if is_empty(isect(map_rect(ts, area), clip.rect)) { return; }
        let within = [b.rect[0] + b.border[3], b.rect[1] + b.border[0], b.rect[0] + b.rect[2] - b.border[1], b.rect[1] + b.rect[3] - b.border[2]];
        let pads = [b.content[1] - b.rect[1], b.rect[0] + b.rect[2] - area[2], b.rect[1] + b.rect[3] - area[3], b.content[0] - b.rect[0]];
        let rad = shrink(radii(st, b.rect[2], b.rect[3]), pads);
        let gray = Color { r: 118, g: 118, b: 118, a: 1.0 };
        match c {
            Content::Image { url, alt } => match self.images.get(url).cloned() {
                Some(i) => self.image(&i, st, area, &rad, ts, clip),
                None if area[2] - area[0] > 24.0 && area[3] - area[1] > 12.0 && !alt.is_empty() => {
                    let c = self.clip_to(clip, area, &Radii::default(), ts);
                    let light = Color { r: 200, g: 200, b: 200, a: 1.0 };
                    let i = [area[0] + 1.0, area[1] + 1.0, area[2] - 1.0, area[3] - 1.0];
                    self.ring(area, &Radii::default(), i, &Radii::default(), light, ts, &c);
                    self.lines(alt, st, st.color, area, true, ts, &c);
                }
                None => {}
            },
            Content::Page { scene, images, scroll } => {
                let c = self.clip_to(clip, area, &rad, ts); if is_empty(c.rect) { return; }
                let ts = ts.pre_translate(area[0] - scroll.0, area[1] - scroll.1); let (rect, shapes, backgrounds) = (c.rect, c.shapes.clone(), self.backgrounds);
                let window = [scroll.0, scroll.1, scroll.0 + area[2] - area[0], scroll.1 + area[3] - area[1]];
                let surf = std::mem::replace(&mut self.surf, Surface { pm: Pixmap::new(1, 1).expect("one pixel"), x: 0.0, y: 0.0 });
                // every page may be as deep as the stack of a paint thread allows, so each gets one
                let done = std::thread::scope(|t| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(t, move || {
                    let mut p = Painter { s: scene, images, surf, sized: Default::default(), svgs: Default::default(), backgrounds, masking: false }; let c = ClipState::new(rect, shapes);
                    if backgrounds && scene.tree.background.a > 0.0 { p.fill_rect(window, &solid(scene.tree.background), ts, &c); }
                    if !scene.tree.boxes.is_empty() { p.stacking(0, ts, c); }
                    p.surf
                }).expect("a thread to paint a frame").join());
                self.surf = done.unwrap_or_else(|e| std::panic::resume_unwind(e));
            }
            Content::Svg(xml) => {
                let i = self.svgs.entry(b.node).or_insert_with(|| crate::images::decode_svg(xml.as_bytes()).map(Arc::new)).clone();
                if let Some(i) = i { let st = ComputedStyle { object_fit: ObjectFit::Contain, ..st.clone() }; self.image(&i, &st, area, &rad, ts, clip); }
            }
            Content::Text { text, dim, multiline, center } => {
                if !b.text.is_empty() { return; }
                let c = self.clip_to(clip, within, &Radii::default(), ts);
                let ink = if *dim { gray } else { st.color };
                let mut a = area;
                if *center {
                    let w = text::measure(text, &TextStyle::of(st));
                    a[0] += ((a[2] - a[0] - w) / 2.0).max(0.0);
                }
                self.lines(text, st, ink, a, *multiline, ts, &c);
            }
            Content::Arrow(t) => {
                let c = self.clip_to(clip, within, &Radii::default(), ts);
                if b.text.is_empty() { self.lines(t, st, st.color, area, false, ts, &c); }
                let (x, y) = (b.rect[0] + b.rect[2] - 12.0, b.rect[1] + b.rect[3] / 2.0);
                self.fill(poly(&[(x - 4.0, y - 2.0), (x + 4.0, y - 2.0), (x, y + 3.0)]), FillRule::Winding, &solid(st.color), ts, clip);
            }
            Content::Check { on, radio } => {
                let r = ltrb(b.rect);
                let blue = Color { r: 0, g: 117, b: 255, a: 1.0 };
                let k = if *radio { (r[2] - r[0]) / 2.0 } else { 2.0 };
                let full: Radii = [(k, k); 4];
                let i = [r[0] + 1.0, r[1] + 1.0, r[2] - 1.0, r[3] - 1.0];
                self.fill(rrect(r, &full), FillRule::Winding, &solid(if *on { blue } else { gray }), ts, clip);
                let ir = shrink(full, [1.0; 4]);
                if !*on || *radio { self.fill(rrect(i, &ir), FillRule::Winding, &solid(Color::WHITE), ts, clip); }
                let (w, h) = (r[2] - r[0], r[3] - r[1]);
                if *on && *radio {
                    self.fill(PathBuilder::from_circle(r[0] + w / 2.0, r[1] + h / 2.0, w * 0.28), FillRule::Winding, &solid(blue), ts, clip);
                } else if *on {
                    let at = |x: f32, y: f32| (r[0] + w * x, r[1] + h * y);
                    self.fill(poly(&[at(0.18, 0.5), at(0.3, 0.38), at(0.43, 0.52), at(0.72, 0.2), at(0.84, 0.32), at(0.43, 0.77)]), FillRule::Winding, &solid(Color::WHITE), ts, clip);
                }
            }
            Content::Range(v) => {
                let r = ltrb(b.rect);
                let (y, x) = ((r[1] + r[3]) / 2.0, r[0] + 8.0 + (r[2] - r[0] - 16.0) * v.clamp(0.0, 1.0));
                self.fill(rrect([r[0], y - 3.0, r[2], y + 3.0], &[(3.0, 3.0); 4]), FillRule::Winding, &solid(Color { r: 210, g: 210, b: 210, a: 1.0 }), ts, clip);
                self.fill(PathBuilder::from_circle(x, y, 8.0), FillRule::Winding, &solid(Color { r: 0, g: 117, b: 255, a: 1.0 }), ts, clip);
            }
        }
    }
    /// Plain wrapped text inside a control; a single line is centred vertically.
    fn lines(&mut self, t: &str, st: &ComputedStyle, c: Color, area: R4, wrap: bool, ts: Transform, clip: &ClipRef) {
        let style = Arc::new(ComputedStyle { color: c, text_decoration: TextDecoration::default(), ..st.clone() });
        let f = TextStyle::of(st);
        let m = text::metrics(&f);
        let lh = st.line_height.max(m.ascent + m.descent);
        let mut lines: Vec<String> = vec![];
        for l in t.split('\n') {
            if !wrap { lines.push(l.into()); break; }
            let mut cur = String::new();
            for w in l.split_inclusive(' ') {
                if !cur.is_empty() && text::measure(&format!("{cur}{}", w.trim_end()), &f) > area[2] - area[0] { lines.push(std::mem::take(&mut cur)); }
                cur.push_str(w);
            }
            lines.push(cur);
            if lines.len() as f32 * lh > area[3] - area[1] { break; }
        }
        let y0 = if wrap { area[1] } else { (area[1] + area[3] - lh) / 2.0 };
        let runs: Vec<TextRun> = lines.into_iter().enumerate().map(|(i, text)| {
            let y = y0 + i as f32 * lh;
            TextRun { node: 0, width: text::measure(&text, &f), text, x: area[0], y, baseline: y + (lh - m.ascent - m.descent) / 2.0 + m.ascent, line_height: lh, style: style.clone() }
        }).collect();
        self.text(&runs, ts, clip);
    }

    fn text(&mut self, runs: &[TextRun], ts: Transform, clip: &ClipRef) {
        for r in runs {
            let st = &*r.style;
            if st.visibility != Visibility::Visible || st.font_size <= 0.0 { continue; }
            let e = st.font_size * 0.6 + st.text_shadow.iter().map(|s| s.x.abs().max(s.y.abs()) + s.blur * 1.5).fold(0.0, f32::max);
            let top = r.baseline - st.font_size * 1.3;
            let d = map_rect(ts, [r.x - e, top - e, r.x + r.width + e, r.baseline + st.font_size * 0.5 + e]);
            if is_empty(isect(d, clip.rect)) { continue; }
            for s in st.text_shadow.iter().rev() {
                let sts = ts.pre_translate(s.x, s.y);
                if s.blur < 0.5 { self.glyphs(r, s.color, sts, clip); continue; }
                let lc = ClipState::new(d, vec![]);
                if let Some(mut l) = self.layer(d, |p| p.glyphs(r, s.color, sts, &lc)) {
                    blur_pixmap(&mut l.pm, s.blur * ts.sx.hypot(ts.ky) / 2.0);
                    self.draw_layer(&l, 1.0, clip);
                }
            }
            let t = (st.font_size / 16.0).max(1.0);
            let deco = st.text_decoration;
            let dc = st.text_decoration_color.unwrap_or(st.color);
            let line = |p: &mut Self, y: f32| p.fill_rect([r.x, y, r.x + r.width, y + t], &solid(dc), ts, clip);
            if deco.underline { line(self, r.baseline + (st.font_size * 0.11).max(1.0)); }
            if deco.overline { line(self, r.baseline - st.font_size * 0.9); }
            self.glyphs(r, st.color, ts, clip);
            if deco.line_through { line(self, r.baseline - st.font_size * 0.3); }
        }
    }
    fn glyphs(&mut self, r: &TextRun, c: Color, ts: Transform, clip: &ClipRef) {
        if c.a <= 0.0 || r.text.trim().is_empty() { return; }
        let mut fonts = text::fonts();
        let sh = fonts.shape(&r.text, &TextStyle::of(&r.style));
        // justified text: spread the missing width over the spaces
        let gaps = r.text.trim_end().bytes().filter(|b| *b == b' ').count();
        let extra = if gaps > 0 && r.width - sh.width > 0.5 { (r.width - sh.width) / gaps as f32 } else { 0.0 };
        let straight = ts.kx == 0.0 && ts.ky == 0.0 && ts.sx > 0.0 && (ts.sx - ts.sy).abs() < 1e-3 && r.style.font_size * ts.sx < 200.0;
        let fonts = &mut *fonts;
        let mut add = 0.0;
        let mut path = PathBuilder::new();
        let base = Transform::from_translate(r.x, r.baseline);
        for g in &sh.glyphs {
            let dx = add;
            if extra > 0.0 && r.text.as_bytes().get(g.start) == Some(&b' ') { add += extra; }
            if !straight {
                // outlines at the real size, moved by the full transform
                let k = ts.sx.hypot(ts.ky).max(0.01);
                let key = g.physical((0.0, 0.0), k).cache_key;
                let (gx, gy) = (g.x + dx + g.font_size * g.x_offset, g.y - g.font_size * g.y_offset);
                let Some(cmds) = fonts.swash.get_outline_commands(&mut fonts.system, key) else { continue };
                let (px, py) = (|x: f32| gx + x / k, |y: f32| gy - y / k);
                for c in cmds {
                    match c {
                        Command::MoveTo(p) => path.move_to(px(p.x), py(p.y)),
                        Command::LineTo(p) => path.line_to(px(p.x), py(p.y)),
                        Command::QuadTo(a, p) => path.quad_to(px(a.x), py(a.y), px(p.x), py(p.y)),
                        Command::CurveTo(a, b, p) => path.cubic_to(px(a.x), py(a.y), px(b.x), py(b.y), px(p.x), py(p.y)),
                        Command::Close => path.close(),
                    }
                }
                continue;
            }
            let at = (ts.tx + (r.x + dx) * ts.sx - self.surf.x, (ts.ty + r.baseline * ts.sy - self.surf.y).round());
            let ph = g.physical(at, ts.sx);
            let Some(im) = fonts.swash.get_image(&mut fonts.system, ph.cache_key) else { continue };
            let (x, y, w, h) = (ph.x + im.placement.left, ph.y - im.placement.top, im.placement.width as i32, im.placement.height as i32);
            let dev = [x as f32 + self.surf.x, y as f32 + self.surf.y, (x + w) as f32 + self.surf.x, (y + h) as f32 + self.surf.y];
            let v = isect(dev, clip.rect);
            if is_empty(v) { continue; }
            let color = im.content == SwashContent::Color;
            let simple = clip.shapes.iter().all(|s| inside(v, s.1));
            if !simple {
                // through a small layer so that the clip mask applies
                let Some(mut pm) = Pixmap::new(w as u32, h as u32) else { continue };
                blit(&mut pm, &im.data, color, c, (0, 0, w, h), (0, 0, w, h));
                let l = Surface { pm, x: dev[0], y: dev[1] };
                self.draw_layer(&l, 1.0, clip);
                continue;
            }
            let lim = ((v[0] - self.surf.x).round() as i32, (v[1] - self.surf.y).round() as i32, (v[2] - self.surf.x).round() as i32, (v[3] - self.surf.y).round() as i32);
            blit(&mut self.surf.pm, &im.data, color, c, (x, y, w, h), lim);
        }
        self.fill(path.finish(), FillRule::Winding, &solid(c), ts.pre_concat(base), clip);
    }
}

/// Draws a glyph bitmap at (x, y, w, h), limited to the l, t, r, b box.
fn blit(pm: &mut Pixmap, data: &[u8], color: bool, c: Color, (x, y, w, h): (i32, i32, i32, i32), lim: (i32, i32, i32, i32)) {
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let out = pm.data_mut();
    let alpha = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    let (x0, x1) = (x.max(lim.0).max(0), (x + w).min(lim.2).min(pw));
    let bpp = if color { 4 } else { 1 };
    if data.len() < (w * h) as usize * bpp { return; }
    for yy in y.max(lim.1).max(0)..(y + h).min(lim.3).min(ph) {
        for xx in x0..x1 {
            let i = ((yy - y) * w + (xx - x)) as usize;
            let (s, a) = if color { let p = &data[i * 4..i * 4 + 4]; ([p[0], p[1], p[2]], p[3] as u32 * alpha / 255) } else { ([c.r, c.g, c.b], (data[i] as u32 * alpha + 127) / 255) };
            if a == 0 { continue; }
            let o = ((yy * pw + xx) * 4) as usize;
            let d = &mut out[o..o + 4];
            for k in 0..3 { d[k] = ((s[k] as u32 * a + d[k] as u32 * (255 - a) + 127) / 255) as u8; }
            d[3] = (a + (d[3] as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
}

/// Three box blurs, close to a gaussian with this sigma.
pub(crate) fn blur_pixmap(pm: &mut Pixmap, sigma: f32) {
    if sigma < 0.3 { return; }
    let r = ((sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5) / 2.0).round().max(1.0) as usize;
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let mut tmp = vec![0u8; w * h * 4];
    fn pass(src: &[u8], dst: &mut [u8], n: usize, lines: usize, step: usize, stride: usize, r: usize) {
        let div = (2 * r + 1) as u32;
        for l in 0..lines {
            for c in 0..4 {
                let at = |i: usize| l * stride + i * step + c;
                let mut sum: u32 = (0..=r.min(n - 1)).map(|i| src[at(i)] as u32).sum();
                for i in 0..n {
                    dst[at(i)] = (sum / div) as u8;
                    if i + r + 1 < n { sum += src[at(i + r + 1)] as u32; }
                    if i >= r { sum -= src[at(i - r)] as u32; }
                }
            }
        }
    }
    let d = pm.data_mut();
    for _ in 0..3 {
        pass(d, &mut tmp, w, h, 4, w * 4, r);
        pass(&tmp, d, h, w, w * 4, 4, r);
    }
}

fn stops(list: &[ColorStop], len: f32) -> Vec<(f32, Color)> {
    let n = list.len();
    let mut p: Vec<Option<f32>> = list.iter().map(|s| s.pos.and_then(|l| l.resolve(len)).map(|v| if len > 0.0 { v / len } else { 0.0 })).collect();
    if n == 0 { return vec![]; }
    if p[0].is_none() { p[0] = Some(0.0); }
    if p[n - 1].is_none() { p[n - 1] = Some(1.0f32.max(p.iter().flatten().copied().fold(0.0, f32::max))); }
    let mut i = 0;
    while i < n {
        if p[i].is_none() {
            let j = (i..n).find(|&j| p[j].is_some()).unwrap_or(n - 1);
            let (a, b) = (p[i - 1].unwrap_or(0.0), p[j].unwrap_or(1.0));
            let m = (j - i + 1) as f32;
            for k in i..j { p[k] = Some(a + (b - a) * (k - i + 1) as f32 / m); }
            i = j;
        }
        i += 1;
    }
    let mut last = f32::MIN;
    list.iter().zip(p).map(|(s, p)| { last = last.max(p.unwrap_or(0.0)); (last, s.color) }).collect()
}
fn gradient(g: &BgImage, x: f32, y: f32, w: f32, h: f32) -> Option<Shader<'static>> {
    let make = |st: Vec<(f32, Color)>, a: f32, b: f32| -> Vec<GradientStop> { let d = (b - a).max(1e-6); st.into_iter().map(|(p, c)| GradientStop::new(((p - a) / d).clamp(0.0, 1.0), col(c))).collect() };
    // positions may lie outside 0..1, so the gradient line is moved to the first and last stop
    let range = |st: &[(f32, Color)]| { let a = st.first()?.0; let b = st.last()?.0; Some(if b - a < 1e-5 { (a, a + 1e-3) } else { (a, b) }) };
    match g {
        BgImage::Url(_) => None,
        BgImage::Linear { angle, stops: s, repeating } => {
            let (sin, cos) = angle.to_radians().sin_cos();
            let len = (w * sin).abs() + (h * cos).abs();
            let st = stops(s, len);
            let (a, b) = range(&st)?;
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let at = |t: f32| Point::from_xy(cx + sin * len * (t - 0.5), cy - cos * len * (t - 0.5));
            LinearGradient::new(at(a), at(b), make(st, a, b), if *repeating { SpreadMode::Repeat } else { SpreadMode::Pad }, Transform::identity())
        }
        BgImage::Radial { circle, stops: s, repeating } => {
            let (rx, ry) = if *circle { let r = (w / 2.0).hypot(h / 2.0); (r, r) } else { (w / 2.0 * std::f32::consts::SQRT_2, h / 2.0 * std::f32::consts::SQRT_2) };
            let st = stops(s, rx);
            let (_, b) = range(&st)?;
            let b = b.max(1e-3);
            let c = Point::from_xy(0.0, 0.0);
            RadialGradient::new(c, 0.0, c, b * 100.0, make(st, 0.0, b), if *repeating { SpreadMode::Repeat } else { SpreadMode::Pad }, Transform::from_row(rx / 100.0, 0.0, 0.0, ry / 100.0, x + w / 2.0, y + h / 2.0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const RED: Color = Color { r: 255, g: 0, b: 0, a: 1.0 };
    const BLUE: Color = Color { r: 0, g: 0, b: 255, a: 1.0 };
    fn bx(rect: [f32; 4], style: ComputedStyle, children: Vec<usize>) -> LayoutBox {
        LayoutBox { node: 0, anonymous: false, rect, content: rect, border: style.border_width, style: Arc::new(style), text: vec![], z: 0, stacking: false, clip: None, replaced: false, fragments: vec![], children }
    }
    fn area(w: f32, h: f32) -> PaintArea { PaintArea { x: 0.0, y: 0.0, w, h, scale: 1.0, base: Some(Color::WHITE), backgrounds: true } }
    fn at(p: &Pixmap, x: u32, y: u32) -> [u8; 3] { let c = p.pixel(x, y).unwrap(); [c.red(), c.green(), c.blue()] }
    fn scene() -> Scene {
        let st = ComputedStyle::default;
        let text = |s: &str, x: f32, y: f32, f: ComputedStyle| TextRun { node: 0, text: s.into(), x, y, width: text::measure(s, &TextStyle::of(&f)), baseline: y + f.font_size, line_height: f.font_size * 1.25, style: Arc::new(f) };
        let mut root = bx([0.0, 0.0, 400.0, 300.0], st(), vec![1, 2, 3, 4, 5]);
        root.text = vec![text("Hello, Rlight! 你好 😀", 20.0, 10.0, ComputedStyle { font_size: 28.0, text_decoration: TextDecoration { underline: true, ..Default::default() }, ..st() })];
        let card = bx([20.0, 60.0, 160.0, 90.0], ComputedStyle { background_color: Color::WHITE, border_radius: [Length::Px(12.0); 4], border_width: [2.0; 4], border_style: [BorderStyle::Solid; 4], border_color: [BLUE; 4],
            box_shadow: vec![Shadow { x: 0.0, y: 4.0, blur: 12.0, spread: 0.0, color: Color { a: 0.5, ..Color::BLACK }, inset: false }], ..st() }, vec![]);
        let stops = vec![ColorStop { color: RED, pos: None }, ColorStop { color: BLUE, pos: None }];
        let grad = bx([200.0, 60.0, 180.0, 90.0], ComputedStyle { background: vec![BgLayer { image: BgImage::Linear { angle: 90.0, stops, repeating: false }, size: BgSize::Auto, pos: (Length::ZERO, Length::ZERO), repeat: (true, true) }], ..st() }, vec![]);
        let mut half = bx([20.0, 170.0, 80.0, 80.0], ComputedStyle { background_color: RED, opacity: 0.5, transform: Some([0.866, 0.5, -0.5, 0.866, 0.0, 0.0]), ..st() }, vec![]);
        half.stacking = true;
        half.text = vec![text("turned", 30.0, 190.0, st())];
        let mut clip = bx([150.0, 170.0, 80.0, 80.0], ComputedStyle { border_radius: [Length::Percent(0.5); 4], ..st() }, vec![6]);
        clip.clip = Some(clip.rect);
        let mut img = bx([260.0, 170.0, 100.0, 80.0], ComputedStyle { border_width: [4.0; 4], border_style: [BorderStyle::Dashed; 4], ..st() }, vec![]);
        img.node = 9;
        img.replaced = true;
        img.content = [264.0, 174.0, 92.0, 72.0];
        let fill = bx([150.0, 170.0, 200.0, 200.0], ComputedStyle { background_color: BLUE, ..st() }, vec![]);
        let mut s = Scene { tree: LayoutTree { boxes: vec![root, card, grad, half, clip, img, fill], width: 400.0, height: 300.0, ..Default::default() }, title: "Test".into(), ..Default::default() };
        s.contents.insert(9, Content::Svg("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10' width='92' height='72'><circle cx='5' cy='5' r='4' fill='green'/><text x='2' y='6' font-size='3'>svg</text></svg>".into()));
        s.links.push(([20.0, 10.0, 200.0, 30.0], "https://example.com/a(b)".into()));
        s
    }
    #[test]
    fn paints_shapes() {
        let p = paint(&scene(), &Images::default(), area(400.0, 300.0)).unwrap();
        if let Ok(d) = std::env::var("RL_OUT") {
            std::fs::write(format!("{d}/paint.png"), crate::png::encode(paint(&scene(), &Images::default(), PaintArea { scale: 2.0, ..area(400.0, 300.0) }).unwrap(), crate::ImageFormat::Png).unwrap()).unwrap();
            std::fs::write(format!("{d}/paint.pdf"), crate::pdf::render(&scene(), &Images::default(), &crate::PdfOptions { paper_height: 3.0, print_background: true, ..Default::default() }).unwrap()).unwrap();
        }
        assert_eq!(at(&p, 100, 100), [255, 255, 255]); // card
        assert_eq!(at(&p, 21, 105), [0, 0, 255]); // its border
        assert!(at(&p, 100, 156)[0] < 235); // shadow below the card
        let (l, r) = (at(&p, 202, 100), at(&p, 377, 100));
        assert!(l[0] > 240 && l[2] < 15 && r[2] > 240 && r[0] < 15, "{l:?} {r:?}");
        assert_eq!(at(&p, 190, 210), [0, 0, 255]); // inside the round clip
        assert_eq!(at(&p, 152, 172), [255, 255, 255]); // its corner
        assert_eq!(at(&p, 60, 235), [255, 128, 128]); // half transparent
        assert_eq!(at(&p, 310, 190), [0, 128, 0]);
        assert!((0..400).any(|x| at(&p, x, 30)[0] < 60)); // text
    }
    #[test]
    fn many_boxes_stay_fast() {
        let mut s = scene();
        for i in 0..20_000 { let mut b = bx([(i % 100) as f32 * 4.0, (i / 100) as f32 * 40.0, 50.0, 30.0], ComputedStyle { border_radius: [Length::Px(4.0); 4], background_color: RED, ..Default::default() }, vec![]); b.clip = Some(b.rect); let n = s.tree.boxes.len(); s.tree.boxes.push(b); s.tree.boxes[0].children.push(n); }
        let t = std::time::Instant::now();
        paint(&s, &Images::default(), area(400.0, 8000.0)).unwrap();
        assert!(t.elapsed().as_secs() < 5, "{:?}", t.elapsed());
    }
}
