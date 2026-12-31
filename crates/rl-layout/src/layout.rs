//! Box tree on top of taffy, inline formatting with line breaking, tables as grids, LayoutTree output.
use crate::css::{self, words, split_top};
use crate::style::{PseudoStyle, Styled, Styler};
use crate::text::{self, TextStyle};
use crate::types::*;
use rl_dom::{Document, NIL, NodeData, NodeId};
use rl_engine::PageView;
use rustc_hash::FxHashMap;
use std::{cell::RefCell, sync::Arc};
use taffy::{prelude as t, prelude::{AvailableSpace, TaffyTree}};

type TId = taffy::NodeId;

// ---- text measuring ----
struct FontInfo { style: TextStyle, words: FxHashMap<Box<str>, f32>, ascent: f32, descent: f32 }
#[derive(Default)]
struct Measurer { by: FxHashMap<(usize, u32, u16, bool, u32, u32), usize>, fonts: Vec<FontInfo>, keep: Vec<Arc<[String]>> }
thread_local! { static M: RefCell<Measurer> = RefCell::default(); }
impl Measurer {
    fn font(&mut self, s: &ComputedStyle) -> usize {
        let k = (s.font_family.as_ptr() as usize, s.font_size.to_bits(), s.font_weight, s.font_style != FontStyle::Normal, s.letter_spacing.to_bits(), s.word_spacing.to_bits());
        if let Some(i) = self.by.get(&k) { return *i; }
        if self.fonts.len() > 2000 { *self = Measurer::default(); }
        let style = TextStyle::of(s);
        let m = text::metrics(&style);
        self.keep.push(s.font_family.clone()); self.fonts.push(FontInfo { style, words: Default::default(), ascent: m.ascent, descent: m.descent });
        self.by.insert(k, self.fonts.len() - 1); self.fonts.len() - 1
    }
    fn width(&mut self, f: usize, w: &str) -> f32 {
        let f = &mut self.fonts[f]; if let Some(x) = f.words.get(w) { return *x; }
        let x = text::measure(w, &f.style); if f.words.len() > 50_000 { f.words.clear() } f.words.insert(w.into(), x); x
    }
}
pub fn normal_line_height(s: &ComputedStyle) -> f32 { M.with_borrow_mut(|m| { let f = m.font(s); (m.fonts[f].ascent + m.fonts[f].descent).round().max(1.0) }) }

// ---- inline content ----
enum Item { Text { node: NodeId, style: Arc<ComputedStyle>, text: String }, Open { node: NodeId, style: Arc<ComputedStyle> }, Close { node: NodeId, style: Arc<ComputedStyle> }, Atomic { sub: Box<Sub>, style: Arc<ComputedStyle> }, Break }
struct Sub { tree: TaffyTree<Ctx>, root: TId, size: [f32; 2], baseline: Option<f32>, margin: [f32; 4], measured: Vec<(u32, [f32; 2], Option<f32>)>, current: Option<u32> }
#[derive(Clone, Copy, PartialEq)] enum PK { Word, Space, Open, Close, Atomic, Break }
struct Piece { kind: PK, item: u32, start: u32, end: u32, w: f32, glue: bool }
struct Inline { items: Vec<Item>, style: Arc<ComputedStyle>, owner: NodeId, pieces: Vec<Piece>, ready: bool, cache: Vec<(u32, [f32; 2])> }
enum Ctx { Inline(Inline), Replaced { w: f32, h: f32, ratio: Option<f32> } }

fn is_cjk(c: char) -> bool { matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFF60 | 0x20000..=0x3FFFF) }
fn side(l: &Length, basis: f32) -> f32 { l.resolve(basis).unwrap_or(0.0) }
fn collapses(w: WhiteSpace) -> bool { matches!(w, WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine) }
fn wraps(w: WhiteSpace) -> bool { !matches!(w, WhiteSpace::Nowrap | WhiteSpace::Pre) }

/// Texts, atomic boxes and parts of inline boxes, each with the index of its item
struct LineOut { runs: Vec<(usize, TextRun)>, atoms: Vec<(usize, f32, f32)>, frags: Vec<(usize, [f32; 4])>, last_baseline: f32 }
impl Inline {
    fn prepare(&mut self) {
        if self.ready { return; } self.ready = true;
        M.with_borrow_mut(|m| for (i, it) in self.items.iter().enumerate() {
            let i = i as u32;
            match it {
                Item::Text { style, text, .. } => {
                    let f = m.font(style); let pre = !collapses(style.white_space); let mut st = 0; let b = text.as_bytes(); let base = m.width(f, " "); let space = base;
                    while st < text.len() {
                        let c = b[st];
                        if c == b'\n' { self.pieces.push(Piece { kind: PK::Break, item: i, start: st as u32, end: st as u32 + 1, w: 0.0, glue: false }); st += 1; continue; }
                        if c == b' ' || c == b'\t' { let e = if pre { st + 1 } else { st + 1 }; self.pieces.push(Piece { kind: PK::Space, item: i, start: st as u32, end: e as u32, w: if c == b'\t' { base * 8.0 } else { space }, glue: false }); st = e; continue; }
                        let mut e = text.len(); let mut prev = '\0'; let mut glue = false;
                        for (o, c) in text[st..].char_indices() {
                            if matches!(c, ' ' | '\n' | '\t') { e = st + o; break; }
                            if o > 0 && (is_cjk(c) && !matches!(c, '。' | '、' | '，' | '」' | '）' | '！' | '？') || is_cjk(prev) || matches!(prev, '\u{200b}' | '\u{ad}' | '\u{2014}') || (prev == '-' && c.is_alphabetic() && o > 1)) { e = st + o; glue = true; break; }
                            prev = c;
                        }
                        self.pieces.push(Piece { kind: PK::Word, item: i, start: st as u32, end: e as u32, w: m.width(f, &text[st..e]), glue: false }); let _ = glue; st = e;
                    }
                }
                Item::Open { style, .. } => self.pieces.push(Piece { kind: PK::Open, item: i, start: 0, end: 0, w: side(&style.margin[3], 0.0) + style.border_width[3] + side(&style.padding[3], 0.0), glue: true }),
                Item::Close { style, .. } => self.pieces.push(Piece { kind: PK::Close, item: i, start: 0, end: 0, w: side(&style.margin[1], 0.0) + style.border_width[1] + side(&style.padding[1], 0.0), glue: true }),
                Item::Atomic { .. } => self.pieces.push(Piece { kind: PK::Atomic, item: i, start: 0, end: 0, w: 0.0, glue: false }),
                Item::Break => self.pieces.push(Piece { kind: PK::Break, item: i, start: 0, end: 0, w: 0.0, glue: false }),
            }
        });
        // a word followed by a word in the next item without a space must not break there
        let mut last_text: Option<usize> = None;
        for i in 0..self.pieces.len() {
            match self.pieces[i].kind {
                PK::Word => { if let Some(j) = last_text { if self.pieces[j].item != self.pieces[i].item { let ends = |p: &Piece, last: bool| if let Item::Text { text, .. } = &self.items[p.item as usize] { let s = &text[p.start as usize..p.end as usize]; if last { s.chars().last() } else { s.chars().next() }.is_some_and(is_cjk) } else { false }; self.pieces[i].glue = !ends(&self.pieces[j], true) && !ends(&self.pieces[i], false); } } last_text = Some(i) }
                PK::Open | PK::Close => {} _ => last_text = None,
            }
        }
    }
    fn nowrap(&self, p: &Piece) -> bool { match &self.items[p.item as usize] { Item::Text { style, .. } => !wraps(style.white_space), _ => !wraps(self.style.white_space) } }
    fn atoms(&mut self, avail: AvailableSpace, force: bool) {
        for p in &mut self.pieces { if p.kind == PK::Atomic { if let Item::Atomic { sub, style } = &mut self.items[p.item as usize] { let s = sub.layout(avail, style, force); p.w = s[0]; } } }
    }
    /// Widest unbreakable piece group and widest line without soft wraps.
    fn intrinsic(&mut self, min: bool) -> f32 {
        self.prepare(); self.atoms(if min { AvailableSpace::MinContent } else { AvailableSpace::MaxContent }, false);
        let (mut best, mut cur, mut trail) = (0f32, side(&self.style.text_indent, 0.0).max(0.0), 0f32);
        for p in &self.pieces {
            let nw = self.nowrap(p);
            match p.kind { PK::Break => { best = best.max(cur - trail); cur = 0.0; trail = 0.0 } PK::Space => { if min && !nw { best = best.max(cur - trail); cur = 0.0; trail = 0.0 } else { cur += p.w; trail += p.w } }
                PK::Open | PK::Close => { cur += p.w; }
                _ => { if min && !nw && !p.glue { best = best.max(cur - trail); cur = 0.0; } cur += p.w; trail = 0.0; if min && p.kind == PK::Word && self.style.break_word { cur = cur.min(self.style.font_size) } } }
        }
        best.max(cur - trail).ceil()
    }
    fn size(&mut self, width: f32) -> [f32; 2] {
        if let Some((_, s)) = self.cache.iter().find(|c| c.0 == width.to_bits()) { return *s; }
        self.prepare(); self.atoms(AvailableSpace::Definite(width), false); let s = self.lines(width, None); self.cache.push((width.to_bits(), s)); s
    }
    fn lines(&self, width: f32, mut out: Option<&mut LineOut>) -> [f32; 2] {
        let n = self.pieces.len(); let (mut i, mut y, mut maxw) = (0usize, 0f32, 0f32); let mut first = true; let mut open: Vec<usize> = vec![];
        while i < n {
            // fill one line: [i, end)
            let indent = if first { side(&self.style.text_indent, width) } else { 0.0 }; let limit = width + 0.05;
            let (mut x, mut j, mut brk, mut fit) = (indent, i, None::<usize>, true); let mut hard = false; let mut split: Option<(usize, usize, f32)> = None; let mut seen = false; let mut vis = indent;
            while j < n {
                let p = &self.pieces[j];
                match p.kind {
                    PK::Break => { hard = true; break; }
                    PK::Space => { if !(self.collapsing(p) && !seen) { x += p.w; } if !self.nowrap(p) { brk = Some(j + 1); } if !self.collapsing(p) { vis = x; seen = true; } }
                    _ => {
                        if matches!(p.kind, PK::Word | PK::Atomic) {
                            if !p.glue && !self.nowrap(p) && seen && !matches!(self.pieces[j - 1].kind, PK::Open) { brk = Some(j); }
                            if x + p.w > limit && seen { if let Some(b) = brk { j = b; fit = false; break; } }
                            if x + p.w > limit && p.kind == PK::Word && self.style.break_word && !self.nowrap(p) { split = self.split(p, width - x).map(|(e, w)| (j, e, w)); if split.is_some() { break; } }
                            seen = true;
                        }
                        x += p.w; vis = x;
                    }
                }
                j += 1;
            }
            let end = j.max(if split.is_some() || hard { i } else { i + 1 }); let _ = fit;
            // vertical metrics
            let (sa, sd) = self.strut(&self.style); let (mut asc, mut desc) = (sa, sd); let mut tall = 0f32; let mut has = hard;
            for k in i..end { let p = &self.pieces[k]; match (&self.items[p.item as usize], p.kind) {
                (Item::Text { style, .. }, PK::Word | PK::Space) => { if p.kind == PK::Space && self.collapsing(p) { continue; } has = true; let (a, d) = self.strut(style); let v = shift(style); asc = asc.max(a + v); desc = desc.max(d - v) }
                (Item::Atomic { sub, style }, _) => { has = true; let h = sub.size[1]; match style.vertical_align { VerticalAlign::Top | VerticalAlign::Bottom => tall = tall.max(h), VerticalAlign::Middle => { let xh = self.style.font_size * 0.25; asc = asc.max(h / 2.0 + xh); desc = desc.max(h / 2.0 - xh) } _ => { let b = sub.baseline.unwrap_or(h); let v = shift(style); asc = asc.max(b + v); desc = desc.max(h - b - v) } } }
                (Item::Open { style, .. } | Item::Close { style, .. }, _) if p.w != 0.0 => { let _ = style; has = true } _ => {} } }
            if split.is_some() { has = true; }
            if !has && end >= n { self.emit_empty(i..end, y, out.as_deref_mut()); break; }
            let mut lh = asc + desc; if tall > lh { lh = tall; }
            let lw = split.map_or(vis, |s| x + s.2);
            maxw = maxw.max(lw);
            if let Some(o) = out.as_deref_mut() { self.emit(i, end, split, y, lh, asc, indent, lw, width, hard || end >= n, &mut open, o); }
            y += lh; first = false;
            if let Some((k, e, _)) = split { return self.rest(k, e, y, maxw, width, out, open); }
            i = end + hard as usize;
        }
        [maxw, y]
    }
    /// Continues after a word was cut at byte `at` of piece `k`.
    fn rest(&self, k: usize, at: usize, y: f32, maxw: f32, width: f32, out: Option<&mut LineOut>, open: Vec<usize>) -> [f32; 2] {
        let mut pieces: Vec<Piece> = self.pieces[k..].iter().map(|p| Piece { ..*p }).collect(); pieces[0].start = at as u32; pieces[0].glue = false;
        if let Item::Text { style, text, .. } = &self.items[pieces[0].item as usize] { pieces[0].w = M.with_borrow_mut(|m| { let f = m.font(style); m.width(f, &text[at..pieces[0].end as usize]) }); }
        let view = InlineView { base: self, pieces }; view.run(y, maxw, width, out, open)
    }
    fn split(&self, p: &Piece, room: f32) -> Option<(usize, f32)> {
        let Item::Text { style, text, .. } = &self.items[p.item as usize] else { return None }; let s = &text[p.start as usize..p.end as usize]; let mut last = None; let mut w = 0.0;
        M.with_borrow_mut(|m| { let f = m.font(style); let mut b = [0u8; 4]; for (o, c) in s.char_indices() { if o > 0 { last = Some((p.start as usize + o, w)); } w += m.width(f, c.encode_utf8(&mut b)); if w > room { break; } } });
        last.filter(|l| l.0 < p.end as usize)
    }
    fn collapsing(&self, p: &Piece) -> bool { matches!(&self.items[p.item as usize], Item::Text { style, .. } if collapses(style.white_space)) }
    fn strut(&self, s: &ComputedStyle) -> (f32, f32) { M.with_borrow_mut(|m| { let f = m.font(s); let (a, d) = (m.fonts[f].ascent, m.fonts[f].descent); let l = (s.line_height - a - d) / 2.0; (a + l, d + l) }) }
    fn emit_empty(&self, r: std::ops::Range<usize>, y: f32, out: Option<&mut LineOut>) { if let Some(o) = out { for p in &self.pieces[r] { if let Item::Open { .. } = &self.items[p.item as usize] { o.frags.push((p.item as usize, [0.0, y, 0.0, 0.0])) } } } }
    #[allow(clippy::too_many_arguments)]
    fn emit(&self, i: usize, end: usize, split: Option<(usize, usize, f32)>, y: f32, lh: f32, asc: f32, indent: f32, lw: f32, width: f32, last: bool, open: &mut Vec<usize>, o: &mut LineOut) {
        let s = &self.style; let free = (width - lw).max(0.0);
        let mut x = indent + match s.text_align { TextAlign::Center => free / 2.0, TextAlign::Right => free, TextAlign::End if !s.rtl => free, TextAlign::Start | TextAlign::Justify if s.rtl => free, _ => 0.0 };
        let mut e = end; if split.is_none() { while e > i && self.pieces[e - 1].kind == PK::Space && self.collapsing(&self.pieces[e - 1]) { e -= 1 } }
        let mut gap = 0.0;
        if s.text_align == TextAlign::Justify && !last { let n = self.pieces[i..e].iter().skip_while(|p| p.kind == PK::Space).filter(|p| p.kind == PK::Space).count(); if n > 0 { gap = free / n as f32 } }
        let base = y + asc; let mut starts: Vec<(usize, f32)> = open.iter().map(|k| (*k, x)).collect(); let mut seen = false;
        let frag = |k: usize, x0: f32, x1: f32, o: &mut LineOut| if let Item::Open { style, .. } = &self.items[k] { let (a, d) = M.with_borrow_mut(|m| { let f = m.font(style); (m.fonts[f].ascent, m.fonts[f].descent) }); let (pt, pb) = (side(&style.padding[0], width) + style.border_width[0], side(&style.padding[2], width) + style.border_width[2]); let v = shift(style); o.frags.push((k, [x0, base - v - a - pt, x1 - x0, a + d + pt + pb])) };
        let word = |p: &Piece, to: usize, x: f32, w: f32, o: &mut LineOut| if let Item::Text { node, style, text } = &self.items[p.item as usize] {
            let t = &text[p.start as usize..to]; let bl = base - shift(style);
            if gap == 0.0 { if let Some((_, r)) = o.runs.last_mut() { if r.node == *node && r.baseline == bl && Arc::ptr_eq(&r.style, style) && (r.x + r.width - x).abs() < 0.01 { r.text.push_str(t); r.width += w; return; } } }
            o.runs.push((p.item as usize, TextRun { node: *node, text: t.into(), x, y, width: w, baseline: bl, line_height: lh, style: style.clone() }))
        };
        for k in i..e {
            let p = &self.pieces[k];
            match p.kind {
                PK::Space => { if !seen && self.collapsing(p) { continue; } let w = p.w + gap; if gap == 0.0 { word(p, p.end as usize, x, w, o) } x += w }
                PK::Word => { seen = true; word(p, p.end as usize, x, p.w, o); x += p.w }
                PK::Atomic => { seen = true; if let Item::Atomic { sub, style } = &self.items[p.item as usize] { let h = sub.size[1]; let ay = match style.vertical_align { VerticalAlign::Top => y, VerticalAlign::Bottom => y + lh - h, VerticalAlign::Middle => base - self.style.font_size * 0.25 - h / 2.0, _ => base - shift(style) - sub.baseline.unwrap_or(h) }; o.atoms.push((p.item as usize, x, ay)); } x += p.w }
                PK::Open => { if let Item::Open { style, .. } = &self.items[p.item as usize] { let m = side(&style.margin[3], width); starts.push((p.item as usize, x + m)); } open.push(p.item as usize); x += p.w }
                PK::Close => { x += p.w; if let (Some(_), Some((k, x0))) = (open.pop(), starts.pop()) { let m = if let Item::Open { style, .. } = &self.items[k] { side(&style.margin[1], width) } else { 0.0 }; frag(k, x0, x - m, o) } }
                PK::Break => {}
            }
        }
        if let Some((k, at, w)) = split { word(&self.pieces[k], at, x, w, o); x += w }
        for (k, x0) in starts { frag(k, x0, x, o) }
        o.last_baseline = base;
    }
}
/// The tail of an inline run whose first word was cut.
struct InlineView<'a> { base: &'a Inline, pieces: Vec<Piece> }
impl InlineView<'_> {
    fn run(self, y: f32, maxw: f32, width: f32, out: Option<&mut LineOut>, open: Vec<usize>) -> [f32; 2] {
        // Borrow the items for a temporary Inline over the remaining pieces.
        let mut style = (*self.base.style).clone(); style.text_indent = Length::ZERO;
        let items: Vec<Item> = self.base.items.iter().map(|i| match i { Item::Text { node, style, text } => Item::Text { node: *node, style: style.clone(), text: text.clone() }, Item::Open { node, style } => Item::Open { node: *node, style: style.clone() }, Item::Close { node, style } => Item::Close { node: *node, style: style.clone() }, Item::Break => Item::Break,
            Item::Atomic { sub, style } => Item::Atomic { sub: Box::new(Sub { tree: TaffyTree::new(), root: sub.root, size: sub.size, baseline: sub.baseline, margin: sub.margin, measured: vec![], current: None }), style: style.clone() } }).collect();
        // reopened inline boxes start at the line's left edge
        let mut pieces: Vec<Piece> = open.iter().map(|k| Piece { kind: PK::Open, item: *k as u32, start: 0, end: 0, w: 0.0, glue: true }).collect(); pieces.extend(self.pieces);
        let tail = Inline { items, style: Arc::new(style), owner: self.base.owner, pieces, ready: true, cache: vec![] };
        let mut o = LineOut { runs: vec![], atoms: vec![], frags: vec![], last_baseline: 0.0 };
        let s = tail.lines(width, Some(&mut o));
        if let Some(out) = out { for mut r in o.runs { r.1.y += y; r.1.baseline += y; out.runs.push(r) } for a in o.atoms { out.atoms.push((a.0, a.1, a.2 + y)) } for mut f in o.frags { f.1[1] += y; out.frags.push(f) } out.last_baseline = o.last_baseline + y; }
        [maxw.max(s[0]), y + s[1]]
    }
}
fn shift(s: &ComputedStyle) -> f32 { match s.vertical_align { VerticalAlign::Sub => -s.font_size * 0.2, VerticalAlign::Super => s.font_size * 0.35, VerticalAlign::Px(p) => p, _ => 0.0 } }

fn measure(input: taffy::tree::LayoutInput, _: TId, ctx: Option<&mut Ctx>, style: &taffy::Style) -> taffy::tree::LayoutOutput {
    taffy::compute_leaf_layout(input, style, |_, _| 0.0, |known, avail| match ctx {
        None => taffy::Size::ZERO,
        Some(Ctx::Replaced { w, h, ratio }) => match (known.width, known.height, ratio) {
            (Some(a), Some(b), _) => taffy::Size { width: a, height: b }, (Some(a), None, Some(r)) => taffy::Size { width: a, height: a / *r }, (None, Some(b), Some(r)) => taffy::Size { width: b * *r, height: b },
            (a, b, _) => taffy::Size { width: a.unwrap_or(*w), height: b.unwrap_or(*h) } },
        Some(Ctx::Inline(i)) => {
            let w = known.width.unwrap_or_else(|| match avail.width { AvailableSpace::Definite(a) => i.intrinsic(false).min(a.max(i.intrinsic(true))), AvailableSpace::MinContent => i.intrinsic(true), AvailableSpace::MaxContent => i.intrinsic(false) });
            let s = i.size(w); taffy::Size { width: w, height: known.height.unwrap_or(s[1]) }
        }
    })
}
impl Sub {
    /// Margin-box size inside an inline line.
    fn layout(&mut self, avail: AvailableSpace, style: &ComputedStyle, force: bool) -> [f32; 2] {
        let key = match avail { AvailableSpace::Definite(w) => w.to_bits(), AvailableSpace::MinContent => u32::MAX, AvailableSpace::MaxContent => u32::MAX - 1 };
        let basis = if let AvailableSpace::Definite(w) = avail { w } else { 0.0 };
        self.margin = std::array::from_fn(|i| side(&style.margin[i], basis));
        if let Some(m) = self.measured.iter().find(|m| m.0 == key) { if !force || self.current == Some(key) { self.size = m.1; self.baseline = m.2; return self.size; } }
        let m = self.margin; let av = match avail { AvailableSpace::Definite(w) => AvailableSpace::Definite((w - m[1] - m[3]).max(0.0)), a => a };
        // percentages against an unknown width behave as auto
        let _ = self.tree.compute_layout_with_measure(self.root, taffy::Size { width: av, height: AvailableSpace::MaxContent }, measure);
        let l = self.tree.unrounded_layout(self.root); let (w, h) = (l.size.width, l.size.height);
        self.size = [w + m[1] + m[3], h + m[0] + m[2]];
        finalize(&mut self.tree, self.root);
        self.baseline = if style.overflow_y != Overflow::Visible { None } else { baseline(&self.tree, self.root).map(|b| b + m[0]) };
        self.current = Some(key); self.measured.retain(|m| m.0 != key); self.measured.push((key, self.size, self.baseline)); self.size
    }
}
/// Leaves every atomic inline laid out at the width its line really has.
fn finalize(tree: &mut TaffyTree<Ctx>, n: TId) {
    let w = tree.unrounded_layout(n).size.width;
    if let Some(Ctx::Inline(i)) = tree.get_node_context_mut(n) { i.prepare(); i.atoms(AvailableSpace::Definite(w), true); return; }
    for c in tree.children(n).unwrap_or_default() { finalize(tree, c) }
}
fn baseline(tree: &TaffyTree<Ctx>, n: TId) -> Option<f32> {
    if let Some(Ctx::Inline(i)) = tree.get_node_context(n) { let l = tree.unrounded_layout(n); let w = l.size.width; let mut o = LineOut { runs: vec![], atoms: vec![], frags: vec![], last_baseline: 0.0 }; let s = i.lines(w, Some(&mut o)); return if s[1] > 0.0 { Some(o.last_baseline) } else { None }; }
    let kids = tree.children(n).ok()?; let flex = matches!(tree.style(n).ok()?.display, taffy::Display::Flex | taffy::Display::Grid);
    let f = |c: &TId| { if tree.style(*c).is_ok_and(|s| s.position.is_out_of_flow()) { return None; } baseline(tree, *c).map(|b| b + tree.unrounded_layout(*c).location.y) };
    if flex { kids.iter().find_map(f) } else { kids.iter().rev().find_map(f) }
}

// ---- box building ----
#[derive(Clone)]
struct BoxInfo { node: NodeId, style: Arc<ComputedStyle>, kind: BK, marker: Option<String> }
#[derive(Clone, Copy, PartialEq)] enum BK { Normal, Anonymous, Replaced }
struct Builder<'a> { doc: &'a Document, st: Styler, info: FxHashMap<(usize, TId), BoxInfo>, order: usize, widths: FxHashMap<NodeId, [f32; 2]>, calc_used: bool, rows: Vec<(NodeId, Arc<ComputedStyle>, Vec<NodeId>)>, counters: FxHashMap<NodeId, i32>, quirk_h: f32 }
/// Children being gathered for one block container.
#[derive(Default)]
struct Flow { kids: Vec<TId>, run: Vec<Item>, space: bool, floats: bool, blocks: bool }
type Tr = TaffyTree<Ctx>;
#[derive(Clone, Copy)] struct Scope { root: NodeId, tree: usize, basis: f32, basis_h: Option<f32> }

fn new_tree() -> Tr { let mut t = TaffyTree::new(); t.disable_rounding(); t }
fn lpa(l: Length, b: f32) -> t::LengthPercentageAuto { match l { Length::Px(v) => t::LengthPercentageAuto::length(v), Length::Percent(p) => t::LengthPercentageAuto::percent(p), Length::Calc { px, pct } => t::LengthPercentageAuto::length(px + pct * b), _ => t::LengthPercentageAuto::auto() } }
fn lp(l: Length, b: f32) -> t::LengthPercentage { match l { Length::Px(v) => t::LengthPercentage::length(v), Length::Percent(p) => t::LengthPercentage::percent(p), Length::Calc { px, pct } => t::LengthPercentage::length(px + pct * b), _ => t::LengthPercentage::length(0.0) } }
fn dim(l: Length, b: Option<f32>) -> t::Dimension { match l { Length::Px(v) => t::Dimension::length(v.max(0.0)), Length::Percent(p) => t::Dimension::percent(p), Length::Calc { px, pct } => b.map_or(t::Dimension::auto(), |b| t::Dimension::length((px + pct * b).max(0.0))), Length::MinContent => t::Dimension::min_content(), Length::MaxContent => t::Dimension::max_content(), Length::FitContent => t::Dimension::fit_content(), Length::Auto => t::Dimension::auto() } }

impl<'a> Builder<'a> {
    fn taffy_style(&mut self, s: &ComputedStyle, sc: Scope) -> taffy::Style {
        let b = sc.basis; let mut o = taffy::Style::default();
        if [s.width, s.min_width, s.max_width, s.height, s.min_height, s.max_height].iter().chain(&s.margin).chain(&s.padding).chain(&s.inset).any(|l| matches!(l, Length::Calc { .. })) { self.calc_used = true; }
        o.display = match s.display { Display::None => taffy::Display::None, Display::Flex | Display::InlineFlex => taffy::Display::Flex, Display::Grid | Display::InlineGrid | Display::Table | Display::InlineTable => taffy::Display::Grid,
            Display::FlowRoot | Display::InlineBlock | Display::TableCell | Display::TableCaption => taffy::Display::FlowRoot, _ if s.float != Float::None || s.overflow_x != Overflow::Visible => taffy::Display::FlowRoot, _ => taffy::Display::Block };
        o.item_is_table = matches!(s.display, Display::Table | Display::InlineTable);
        o.box_sizing = if s.border_box { taffy::BoxSizing::BorderBox } else { taffy::BoxSizing::ContentBox };
        if s.rtl { o.direction = taffy::Direction::Rtl }
        let ov = |x| match x { Overflow::Visible => taffy::Overflow::Visible, Overflow::Clip => taffy::Overflow::Clip, Overflow::Hidden => taffy::Overflow::Hidden, _ => taffy::Overflow::Scroll };
        o.overflow = taffy::Point { x: ov(s.overflow_x), y: ov(s.overflow_y) }; o.scrollbar_width = 0.0;
        o.float = match s.float { Float::Left => taffy::Float::Left, Float::Right => taffy::Float::Right, _ => taffy::Float::None };
        o.clear = match s.clear { Clear::Left => taffy::Clear::Left, Clear::Right => taffy::Clear::Right, Clear::Both => taffy::Clear::Both, _ => taffy::Clear::None };
        o.position = match s.position { Position::Relative => taffy::Position::Relative, Position::Absolute => taffy::Position::Absolute, Position::Fixed => taffy::Position::Fixed, Position::Sticky => taffy::Position::Sticky, Position::Static if s.transform_present() => taffy::Position::Relative, _ => taffy::Position::Static };
        let r = |v: &[Length; 4]| taffy::Rect { top: lpa(v[0], b), right: lpa(v[1], b), bottom: lpa(v[2], b), left: lpa(v[3], b) };
        if s.position != Position::Static { o.inset = r(&s.inset) } o.margin = r(&s.margin);
        o.padding = taffy::Rect { top: lp(s.padding[0], b), right: lp(s.padding[1], b), bottom: lp(s.padding[2], b), left: lp(s.padding[3], b) };
        let bw = |i: usize| t::LengthPercentage::length(s.border_width[i]); o.border = taffy::Rect { top: bw(0), right: bw(1), bottom: bw(2), left: bw(3) };
        o.size = taffy::Size { width: dim(s.width, Some(b)), height: dim(s.height, sc.basis_h) };
        let mm = |l: Length, b: Option<f32>| match l { Length::Calc { px, pct } => b.map_or(t::LengthPercentageAuto::auto(), |b| t::LengthPercentageAuto::length((px + pct * b).max(0.0))), l => lpa(l, 0.0) };
        o.min_size = taffy::Size { width: mm(s.min_width, Some(b)), height: mm(s.min_height, sc.basis_h) }; o.max_size = taffy::Size { width: mm(s.max_width, Some(b)), height: mm(s.max_height, sc.basis_h) };
        o.aspect_ratio = s.aspect_ratio;
        if s.other.is_empty() { return o; }
        let c = self.st.ctx(s.font_size, s.line_height); let g = |k: &str| s.other.get(k).map(|v| v.trim());
        let len = |v: &str| css::parse_len(v, &c);
        let ai = |v: &str| { let v = v.trim_start_matches("safe ").trim_start_matches("unsafe "); Some(match v { "start" | "self-start" | "left" => t::AlignItems::START, "end" | "self-end" | "right" => t::AlignItems::END, "flex-start" => t::AlignItems::FLEX_START, "flex-end" => t::AlignItems::FLEX_END, "center" => t::AlignItems::CENTER, "baseline" | "first baseline" | "last baseline" => t::AlignItems::BASELINE, "stretch" => t::AlignItems::STRETCH, _ => return None }) };
        let ac = |v: &str| { let v = v.trim_start_matches("safe ").trim_start_matches("unsafe "); Some(match v { "start" | "left" => t::AlignContent::START, "end" | "right" => t::AlignContent::END, "flex-start" => t::AlignContent::FLEX_START, "flex-end" => t::AlignContent::FLEX_END, "center" => t::AlignContent::CENTER, "stretch" => t::AlignContent::STRETCH, "space-between" => t::AlignContent::SPACE_BETWEEN, "space-around" => t::AlignContent::SPACE_AROUND, "space-evenly" => t::AlignContent::SPACE_EVENLY, _ => return None }) };
        if let Some(v) = g("align-items").and_then(ai) { o.align_items = v } if let Some(v) = g("justify-items").and_then(ai) { o.justify_items = v }
        o.align_self = g("align-self").and_then(ai); o.justify_self = g("justify-self").and_then(ai);
        if let Some(v) = g("align-content").and_then(ac) { o.align_content = v } if let Some(v) = g("justify-content").and_then(ac) { o.justify_content = v }
        if let Some(v) = g("row-gap").and_then(len) { o.gap.height = lp(v, b) } if let Some(v) = g("column-gap").and_then(len) { o.gap.width = lp(v, b) }
        o.flex_direction = match g("flex-direction") { Some("column") => t::FlexDirection::Column, Some("row-reverse") => t::FlexDirection::RowReverse, Some("column-reverse") => t::FlexDirection::ColumnReverse, _ => t::FlexDirection::Row };
        o.flex_wrap = match g("flex-wrap") { Some("wrap") => t::FlexWrap::Wrap, Some("wrap-reverse") => t::FlexWrap::WrapReverse, _ => t::FlexWrap::NoWrap };
        if let Some(v) = g("flex-grow").and_then(css::parse_number) { o.flex_grow = v.max(0.0) } if let Some(v) = g("flex-shrink").and_then(css::parse_number) { o.flex_shrink = v.max(0.0) }
        if let Some(v) = g("flex-basis") { o.flex_basis = if v == "content" { t::Dimension::content() } else { len(v).map_or(t::Dimension::auto(), |l| dim(l, Some(b))) } }
        if o.display == taffy::Display::Grid && !o.item_is_table {
            let (cols, cn) = g("grid-template-columns").map(|v| tracks(v, &c, b)).unwrap_or_default(); let (rows, rn) = g("grid-template-rows").map(|v| tracks(v, &c, sc.basis_h.unwrap_or(0.0))).unwrap_or_default();
            o.grid_template_columns = cols; o.grid_template_column_names = cn; o.grid_template_rows = rows; o.grid_template_row_names = rn;
            if let Some(v) = g("grid-auto-columns") { o.grid_auto_columns = words(v).iter().filter_map(|w| track(w, &c, b)).collect() } if let Some(v) = g("grid-auto-rows") { o.grid_auto_rows = words(v).iter().filter_map(|w| track(w, &c, b)).collect() }
            if let Some(v) = g("grid-auto-flow") { let d = v.contains("dense"); o.grid_auto_flow = match (v.contains("column"), d) { (false, false) => t::GridAutoFlow::Row, (true, false) => t::GridAutoFlow::Column, (false, true) => t::GridAutoFlow::RowDense, (true, true) => t::GridAutoFlow::ColumnDense } }
            if let Some(v) = g("grid-template-areas") { o.grid_template_areas = areas(v) }
        }
        if let Some(v) = g("grid-row-start") { o.grid_row.start = place(v) } if let Some(v) = g("grid-row-end") { o.grid_row.end = place(v) }
        if let Some(v) = g("grid-column-start") { o.grid_column.start = place(v) } if let Some(v) = g("grid-column-end") { o.grid_column.end = place(v) }
        o
    }

    fn flat_children(&self, n: NodeId, sc: &mut Scope) -> Vec<NodeId> {
        let d = self.doc;
        if let NodeData::Element { shadow, .. } = &d.node(n).data { if *shadow != NIL { sc.root = *shadow; return d.children(*shadow).collect(); } }
        if d.tag(n) == "slot" { if let NodeData::ShadowRoot { host, .. } = &d.node(sc.root).data { let name = d.attr(n, "name").unwrap_or("");
            let v: Vec<NodeId> = d.children(*host).filter(|c| match &d.node(*c).data { NodeData::Element { .. } => d.attr(*c, "slot").unwrap_or("") == name, NodeData::Text(_) => name.is_empty(), _ => false }).collect();
            if !v.is_empty() { let mut r = *host; while d.node(r).parent != NIL { r = d.node(r).parent } sc.root = r; return v; } } }
        if d.tag(n) == "details" && d.attr(n, "open").is_none() { return d.children(n).filter(|c| d.tag(*c) == "summary").take(1).collect(); }
        d.children(n).collect()
    }

    fn text_item(&mut self, n: NodeId, raw: &str, st: &Styled, f: &mut Flow) {
        let s = &st.cs; if s.font_size <= 0.0 { return; }
        let mut out = String::with_capacity(raw.len());
        if collapses(s.white_space) {
            let keep_nl = s.white_space == WhiteSpace::PreLine;
            for c in raw.chars() { if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') { if keep_nl && c == '\n' { if out.ends_with(' ') { out.pop(); } out.push('\n'); f.space = true } else if !f.space { out.push(' '); f.space = true } } else { out.push(c); f.space = false } }
        } else { out.push_str(&raw.replace("\r\n", "\n")); f.space = false }
        if out.is_empty() { return; }
        match s.text_transform { TextTransform::Uppercase => out = out.to_uppercase(), TextTransform::Lowercase => out = out.to_lowercase(), TextTransform::Capitalize => { let mut p = ' '; out = out.chars().map(|c| { let r = if p.is_whitespace() || p == '-' { c.to_uppercase().next().unwrap_or(c) } else { c }; p = c; r }).collect() } TextTransform::None => {} }
        f.run.push(Item::Text { node: n, style: s.clone(), text: out });
    }
    /// Turns the pending inline run into an anonymous leaf.
    fn flush(&mut self, tr: &mut Tr, f: &mut Flow, owner: NodeId, style: &Arc<ComputedStyle>, sc: Scope) {
        let run = std::mem::take(&mut f.run); f.space = true;
        if !run.iter().any(|i| match i { Item::Text { text, style, .. } => !collapses(style.white_space) || !text.trim_matches(' ').is_empty(), Item::Open { .. } | Item::Close { .. } => false, _ => true }) && !run.iter().any(|i| matches!(i, Item::Open { style, .. } if style.border_width.iter().any(|w| *w > 0.0) || style.padding.iter().any(|p| side(p, 1.0) > 0.0))) { if run.is_empty() || !run.iter().any(|i| matches!(i, Item::Open { .. })) { return; } }
        let ts = taffy::Style { display: if f.floats { taffy::Display::FlowRoot } else { taffy::Display::Block }, ..Default::default() };
        let id = tr.new_leaf_with_context(ts, Ctx::Inline(Inline { items: run, style: style.clone(), owner, pieces: vec![], ready: false, cache: vec![] })).unwrap();
        self.info.insert((sc.tree, id), BoxInfo { node: owner, style: style.clone(), kind: BK::Anonymous, marker: None }); f.kids.push(id);
    }
    fn child(&mut self, tr: &mut Tr, n: NodeId, parent: &Styled, owner: (NodeId, &Arc<ComputedStyle>), f: &mut Flow, sc: Scope, items: bool, inl: &mut Vec<(NodeId, Arc<ComputedStyle>)>) {
        match &self.doc.node(n).data {
            NodeData::Text(s) => { if items && s.trim().is_empty() { return; } let s = s.clone(); self.text_item(n, &s, parent, f); if items { self.flush(tr, f, owner.0, owner.1, sc) } return; }
            NodeData::Element { .. } => {} _ => return,
        }
        if self.doc.tag(n) == "br" { let st = self.st.style(self.doc, n, parent, sc.root); if st.cs.display != Display::None { f.run.push(Item::Break); f.space = true; } return; }
        let st = self.st.style(self.doc, n, parent, sc.root); let s = st.cs.clone();
        if s.display == Display::None { return; }
        if s.display == Display::Contents { let mut sc = sc; for c in self.flat_children(n, &mut sc) { self.child(tr, c, &st, owner, f, sc, items, inl) } return; }
        let replaced = self.replaced(n, &s, sc);
        let oof = matches!(s.position, Position::Absolute | Position::Fixed);
        if !items && !oof && s.float == Float::None {
            if s.display == Display::Inline && replaced.is_none() {
                f.run.push(Item::Open { node: n, style: s.clone() }); inl.push((n, s.clone()));
                self.pseudo(tr, n, false, owner, f, sc, false, inl);
                let mut sc2 = sc; for c in self.flat_children(n, &mut sc2) { self.child(tr, c, &st, owner, f, sc2, false, inl) }
                self.pseudo(tr, n, true, owner, f, sc, false, inl);
                inl.pop(); f.run.push(Item::Close { node: n, style: s }); return;
            }
            if matches!(s.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable) {
                self.order += 1; let mut sub = new_tree(); let sc2 = Scope { tree: self.order, ..sc };
                let mut own = (*s).clone(); own.margin = [Length::ZERO; 4]; if own.position == Position::Static { own.position = Position::Relative }
                if let Some(id) = self.element(&mut sub, n, &st, Arc::new(own), sc2, replaced) {
                    self.info.insert((sc2.tree, id), BoxInfo { node: n, style: s.clone(), ..self.info[&(sc2.tree, id)].clone() });
                    f.run.push(Item::Atomic { sub: Box::new(Sub { tree: sub, root: id, size: [0.0; 2], baseline: None, margin: [0.0; 4], measured: vec![], current: None }), style: s }); self.subs_note(f, sc2.tree); f.space = false;
                } return;
            }
        }
        if oof || (s.float != Float::None && !items) {
            if s.float != Float::None && !oof { f.floats = true; }
            if let Some(id) = self.element(tr, n, &st, s.clone(), sc, replaced) {
                // floats go before the text they appear in; positioned boxes stay behind the line so far
                f.kids.push(id);
            } return;
        }
        // a block inside inline boxes splits them
        for (k, st) in inl.iter().rev() { f.run.push(Item::Close { node: *k, style: st.clone() }) }
        self.flush(tr, f, owner.0, owner.1, sc); f.blocks = true;
        if let Some(id) = self.element(tr, n, &st, s.clone(), sc, replaced) {
            if f.floats && !items && s.clear == Clear::None { let mut z = tr.style(id).unwrap().clone(); if z.display == taffy::Display::Block { z.display = taffy::Display::FlowRoot; let _ = tr.set_style(id, z); } }
            if s.clear == Clear::Both { f.floats = false }
            f.kids.push(id);
        }
        for (k, st) in inl.iter() { f.run.push(Item::Open { node: *k, style: st.clone() }) }
    }
    fn subs_note(&mut self, f: &mut Flow, tree: usize) { if let Some(Item::Atomic { sub, .. }) = f.run.last_mut() { sub.measured.clear(); sub.margin[0] = 0.0; SUB_IDS.with_borrow_mut(|m| m.insert(&**sub as *const Sub as usize, tree)); } }
    fn pseudo(&mut self, tr: &mut Tr, n: NodeId, after: bool, owner: (NodeId, &Arc<ComputedStyle>), f: &mut Flow, sc: Scope, items: bool, inl: &mut Vec<(NodeId, Arc<ComputedStyle>)>) {
        let Some(PseudoStyle { style, content: Some(text) }) = self.st.pseudo.get(&(n, after)).cloned() else { return }; let s = style.cs.clone(); if s.display == Display::None { return; }
        if s.display == Display::Inline && !items && s.float == Float::None && !matches!(s.position, Position::Absolute | Position::Fixed) {
            if text.is_empty() { return }
            // a box of its own only when there is more to it than its text; NIL: it is no element
            let boxed = s.background_color.a > 0.0 || !s.background.is_empty() || s.border_width.iter().any(|w| *w > 0.0) || s.padding.iter().chain(&s.margin).any(|p| side(p, 1.0) != 0.0);
            if boxed { f.run.push(Item::Open { node: NIL, style: s.clone() }) }
            self.text_item(n, &text, &style, f);
            if boxed { f.run.push(Item::Close { node: NIL, style: s }) }
            return;
        }
        let mut g = Flow { space: true, ..Default::default() }; if !text.is_empty() { self.text_item(n, &text, &style, &mut g) }
        let inline = matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::Inline) && !items && s.float == Float::None && !matches!(s.position, Position::Absolute | Position::Fixed);
        let mut sub = new_tree(); let sc2 = if inline { self.order += 1; Scope { tree: self.order, ..sc } } else { sc };
        let mut ts = self.taffy_style(&s, sc2); if inline { ts.margin = taffy::Rect { left: t::LengthPercentageAuto::length(0.0), right: t::LengthPercentageAuto::length(0.0), top: t::LengthPercentageAuto::length(0.0), bottom: t::LengthPercentageAuto::length(0.0) } }
        let tree: &mut Tr = if inline { &mut sub } else { tr };
        self.flush(tree, &mut g, n, &s, sc2); let id = tree.new_with_children(ts, &g.kids).unwrap();
        self.info.insert((sc2.tree, id), BoxInfo { node: n, style: s.clone(), kind: BK::Anonymous, marker: None });
        if inline { f.run.push(Item::Atomic { sub: Box::new(Sub { tree: sub, root: id, size: [0.0; 2], baseline: None, margin: [0.0; 4], measured: vec![], current: None }), style: s }); self.subs_note(f, sc2.tree); f.space = false }
        else { if !items && !matches!(s.position, Position::Absolute | Position::Fixed) && s.float == Float::None { for (k, st) in inl.iter().rev() { f.run.push(Item::Close { node: *k, style: st.clone() }) } self.flush(tr, f, owner.0, owner.1, sc); } f.kids.push(id) }
    }
    /// Intrinsic size of replaced elements and form controls.
    fn replaced(&self, n: NodeId, s: &ComputedStyle, _sc: Scope) -> Option<Ctx> {
        let d = self.doc; let num = |a: &str| d.attr(n, a).and_then(|v| css::split_num(v.trim())).filter(|x| !x.1.starts_with('%')).map(|x| x.0);
        let r = |w: f32, h: f32, ratio: bool| Some(Ctx::Replaced { w, h, ratio: if ratio && w > 0.0 && h > 0.0 { Some(w / h) } else { None } });
        match d.tag(n) {
            "img" => { let (w, h) = (num("width"), num("height")); r(w.or(h).unwrap_or(0.0), h.or(w).unwrap_or(0.0), w.is_some() && h.is_some()) }
            "canvas" => r(num("width").unwrap_or(300.0), num("height").unwrap_or(150.0), true),
            "video" => r(num("width").unwrap_or(300.0), num("height").unwrap_or(150.0), true),
            "iframe" | "embed" | "object" => r(num("width").unwrap_or(300.0), num("height").unwrap_or(150.0), false),
            "svg" => { let vb: Option<Vec<f32>> = d.attr(n, "viewBox").or_else(|| d.attr(n, "viewbox")).map(|v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect()); let ratio = vb.filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0).map(|v| v[2] / v[3]);
                let (w, h) = (num("width"), num("height")); let (w, h) = match (w, h, ratio) { (Some(w), Some(h), _) => (w, h), (Some(w), None, Some(q)) => (w, w / q), (None, Some(h), Some(q)) => (h * q, h), (None, None, Some(q)) => (300.0, 300.0 / q), (w, h, _) => (w.unwrap_or(300.0), h.unwrap_or(150.0)) }; r(w, h, ratio.is_some() || (num("width").is_some() && num("height").is_some())) }
            "progress" | "meter" | "audio" => r(160.0, 16.0, false),
            "textarea" => { let cols = num("cols").unwrap_or(20.0); let rows = num("rows").unwrap_or(2.0); r(cols * s.font_size * 0.6 + 15.0, rows * s.line_height, false) }
            "select" => { let mut w = 0f32; M.with_borrow_mut(|m| { let f = m.font(s); for o in d.descendants(n) { if d.tag(o) == "option" { w = w.max(m.width(f, d.text_content(o).trim())) } } }); let rows = if d.attr(n, "multiple").is_some() { num("size").unwrap_or(4.0) } else { num("size").unwrap_or(1.0).max(1.0) }; r(w + 22.0, rows * s.line_height + 2.0, false) }
            "input" => match d.attr(n, "type").unwrap_or("text").to_ascii_lowercase().as_str() {
                "checkbox" | "radio" => r(13.0, 13.0, false), "range" => r(129.0, 16.0, false), "color" => r(50.0, 27.0, false), "file" => r(253.0, 21.0, false), "image" => r(num("width").unwrap_or(0.0), num("height").unwrap_or(0.0), false),
                k @ ("submit" | "button" | "reset") => { let v = d.attr(n, "value").unwrap_or(match k { "submit" => "Submit", "reset" => "Reset", _ => "" }); let w = M.with_borrow_mut(|m| { let f = m.font(s); m.width(f, v) }); r(w, s.line_height, false) }
                _ => r(num("size").unwrap_or(20.0) * s.font_size * 0.55, s.line_height, false),
            },
            _ => None,
        }
    }
    fn element(&mut self, tr: &mut Tr, n: NodeId, st: &Styled, s: Arc<ComputedStyle>, sc: Scope, replaced: Option<Ctx>) -> Option<TId> {
        if s.display == Display::TableColumn { return None; }
        let mut ts = self.taffy_style(&s, sc);
        if let Some(ctx) = replaced {
            ts.item_is_replaced = true; if ts.display != taffy::Display::None { ts.display = taffy::Display::Block }
            if let Ctx::Replaced { ratio, w, h } = &ctx { let form = matches!(self.doc.tag(n), "input" | "select" | "textarea" | "progress" | "meter" | "audio" | "iframe"); if ts.aspect_ratio.is_none() && !form { ts.aspect_ratio = *ratio }
                // block-level replaced boxes keep their own width instead of filling the line
                if s.width == Length::Auto { ts.size.width = if s.height == Length::Auto || ratio.is_none() { if s.border_box { t::Dimension::length(*w + s.border_width[1] + s.border_width[3] + side(&s.padding[1], sc.basis) + side(&s.padding[3], sc.basis)) } else { t::Dimension::length(*w) } } else { t::Dimension::auto() } }
                if s.height == Length::Auto && (ratio.is_none() || form) { ts.size.height = if s.border_box { t::Dimension::length(*h + if form { 0.0 } else { s.border_width[0] + s.border_width[2] }) } else { t::Dimension::length(*h) } } }
            let id = tr.new_leaf_with_context(ts, ctx).unwrap(); self.info.insert((sc.tree, id), BoxInfo { node: n, style: s, kind: BK::Replaced, marker: None }); return Some(id);
        }
        if matches!(s.display, Display::Table | Display::InlineTable) { return Some(self.table(tr, n, st, s, sc, ts)); }
        // estimate of the content box for calc(); replaced by real sizes in the second pass
        let mut inner = sc;
        if let Some([w, h]) = self.widths.get(&n) { inner.basis = *w; inner.basis_h = s.height.resolve(0.0).filter(|_| s.height != Length::Auto).map(|_| *h) } else {
            let edges = s.border_width[1] + s.border_width[3] + side(&s.padding[1], sc.basis) + side(&s.padding[3], sc.basis);
            inner.basis = match s.width.resolve(sc.basis) { Some(w) => if s.border_box { w - edges } else { w }, None => sc.basis - edges - side(&s.margin[1], sc.basis) - side(&s.margin[3], sc.basis) }.max(0.0); if let Some(m) = s.max_width.resolve(sc.basis) { inner.basis = inner.basis.min(m) }
            inner.basis_h = match s.height { Length::Px(h) => Some(h), Length::Percent(p) => sc.basis_h.map(|h| h * p), _ => None };
        }
        let items = matches!(s.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid);
        let mut f = Flow { space: true, ..Default::default() }; let mut inl = vec![];
        self.pseudo(tr, n, false, (n, &s), &mut f, inner, items, &mut inl);
        let mut csc = inner; let mut kids = self.flat_children(n, &mut csc);
        if items { let mut keyed: Vec<(i32, NodeId)> = vec![]; let mut any = false; for k in kids { let o = if self.doc.is_element(k) { self.st.style(self.doc, k, st, csc.root).cs.other.get("order").and_then(|v| v.trim().parse().ok()).unwrap_or(0) } else { 0 }; any |= o != 0; keyed.push((o, k)) } if any { keyed.sort_by_key(|k| k.0) } kids = keyed.into_iter().map(|k| k.1).collect() }
        for c in kids { self.child(tr, c, st, (n, &s), &mut f, csc, items, &mut inl) }
        self.pseudo(tr, n, true, (n, &s), &mut f, inner, items, &mut inl);
        self.flush(tr, &mut f, n, &s, inner);
        let marker = if s.display == Display::ListItem && s.list_style != ListStyle::None && self.doc.tag(n) != "summary" { Some(self.marker(n, &s)) } else { None };
        let id = tr.new_with_children(ts, &f.kids).unwrap(); self.info.insert((sc.tree, id), BoxInfo { node: n, style: s, kind: BK::Normal, marker }); Some(id)
    }
    fn marker(&mut self, n: NodeId, s: &ComputedStyle) -> String {
        let p = self.doc.node(n).parent; let start = self.doc.attr(p, "start").and_then(|v| v.parse().ok()).unwrap_or(1); let c = self.counters.entry(p).or_insert(start - 1); *c += 1; if let Some(v) = self.doc.attr(n, "value").and_then(|v| v.parse().ok()) { *c = v } let k = *c;
        let alpha = |mut k: i32, a: u8| { let mut o = vec![]; while k > 0 { k -= 1; o.push(a + (k % 26) as u8); k /= 26 } o.reverse(); String::from_utf8(o).unwrap() };
        let roman = |mut k: i32| { let mut o = String::new(); for (v, r) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] { while k >= v { o.push_str(r); k -= v } } o };
        match s.list_style { ListStyle::None => String::new(), ListStyle::Disc => "\u{2022}".into(), ListStyle::Circle => "\u{25e6}".into(), ListStyle::Square => "\u{25aa}".into(), ListStyle::Decimal => format!("{k}."), ListStyle::DecimalLeadingZero => format!("{k:02}."),
            ListStyle::LowerAlpha => alpha(k, b'a') + ".", ListStyle::UpperAlpha => alpha(k, b'A') + ".", ListStyle::LowerRoman => roman(k) + ".", ListStyle::UpperRoman => roman(k).to_uppercase() + "." }
    }
    /// A table is a grid: one auto track per column, cells placed by row and column with spans.
    fn table(&mut self, tr: &mut Tr, n: NodeId, st: &Styled, s: Arc<ComputedStyle>, sc: Scope, mut ts: taffy::Style) -> TId {
        let c = self.st.ctx(s.font_size, s.line_height); let collapse = s.other.get("border-collapse").is_some_and(|v| &**v == "collapse");
        let sp: Vec<f32> = s.other.get("border-spacing").map(|v| words(v).iter().filter_map(|w| css::parse_len(w, &c)?.resolve(0.0)).collect()).unwrap_or_default(); let (sx, sy) = if collapse { (0.0, 0.0) } else { let x = sp.first().copied().unwrap_or(0.0); (x, sp.get(1).copied().unwrap_or(x)) };
        let mut rows: Vec<(NodeId, Styled, Vec<(NodeId, Styled)>)> = vec![]; let mut groups: Vec<(NodeId, Styled, Vec<NodeId>)> = vec![]; let mut captions = vec![]; let mut colw: Vec<Length> = vec![];
        fn walk(b: &mut Builder, n: NodeId, st: &Styled, sc: Scope, rows: &mut Vec<(NodeId, Styled, Vec<(NodeId, Styled)>)>, groups: &mut Vec<(NodeId, Styled, Vec<NodeId>)>, captions: &mut Vec<(NodeId, Styled)>, colw: &mut Vec<Length>, depth: u8) {
            let mut sc = sc; let mut anon = false;
            for k in b.flat_children(n, &mut sc) {
                if !b.doc.is_element(k) { continue; }
                let ks = b.st.style(b.doc, k, st, sc.root);
                match ks.cs.display {
                    Display::None => {}
                    Display::TableRow => { anon = false; let mut cells = vec![]; let mut sc2 = sc; for c in b.flat_children(k, &mut sc2) { if b.doc.is_element(c) { let cs = b.st.style(b.doc, c, &ks, sc2.root); if cs.cs.display != Display::None { cells.push((c, cs)) } } } if let Some(g) = groups.last_mut() { if g.0 == n { g.2.push(k) } } rows.push((k, ks, cells)) }
                    Display::TableRowGroup if depth < 3 => { anon = false; groups.push((k, ks.clone(), vec![])); walk(b, k, &ks, sc, rows, groups, captions, colw, depth + 1) }
                    Display::TableCaption => captions.push((k, ks)),
                    Display::TableColumn => { if b.doc.first_element(k).is_some() { walk(b, k, &ks, sc, rows, groups, captions, colw, depth + 1) } else { for _ in 0..b.doc.attr(k, "span").and_then(|v| v.parse().ok()).unwrap_or(1usize).min(1000) { colw.push(ks.cs.width) } } }
                    _ => { if !anon { rows.push((NIL, st.clone(), vec![])); anon = true } rows.last_mut().unwrap().2.push((k, ks)) }
                }
            }
        }
        walk(self, n, st, sc, &mut rows, &mut groups, &mut captions, &mut colw, 0);
        let mut taken: Vec<Vec<bool>> = vec![vec![]; rows.len()]; let mut kids = vec![]; let mut heights: Vec<f32> = vec![0.0; rows.len()]; let cap = captions.len() as i16;
        let inner = Scope { basis: s.width.resolve(sc.basis).unwrap_or(sc.basis), basis_h: None, ..sc };
        for (i, (k, ks)) in captions.into_iter().enumerate() { let rp = self.replaced(k, &ks.cs, sc); if let Some(id) = self.element(tr, k, &ks, ks.cs.clone(), inner, rp) { let mut z = tr.style(id).unwrap().clone(); z.grid_row = taffy::Line { start: t::line(i as i16 + 1), end: t::auto() }; z.grid_column = taffy::Line { start: t::line(1), end: t::line(-1) }; let _ = tr.set_style(id, z); kids.push(id) } }
        for r in 0..rows.len() {
            let (rn, rs, cells) = rows[r].clone(); if let Length::Px(h) = rs.cs.height { heights[r] = h }
            let mut col = 0usize; let mut members = vec![];
            for (cn, cs) in cells {
                while taken[r].get(col) == Some(&true) { col += 1 }
                let span = |a: &str| self.doc.attr(cn, a).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1); let (cspan, rspan) = (span("colspan").clamp(1, 1000), match span("rowspan") { 0 => rows.len() - r, x => x.min(rows.len() - r) });
                for row in taken.iter_mut().skip(r).take(rspan) { if row.len() < col + cspan { row.resize(col + cspan, false) } row[col..col + cspan].fill(true) }
                if colw.len() < col + cspan { colw.resize(col + cspan, Length::Auto) }
                let mut own = (*cs.cs).clone(); if cspan == 1 && own.width != Length::Auto { let e = own.border_width[1] + own.border_width[3] + side(&own.padding[1], 0.0) + side(&own.padding[3], 0.0); let w = match own.width { Length::Px(p) if !own.border_box => Length::Px(p + e), w => w }; match (colw[col], w) { (Length::Px(a), Length::Px(b)) => colw[col] = Length::Px(a.max(b)), (Length::Auto, w) => colw[col] = w, _ => {} } }
                own.width = Length::Auto; own.margin = [Length::ZERO; 4]; let minh = own.height; own.height = Length::Auto; if let Length::Px(h) = minh { if rspan == 1 { heights[r] = heights[r].max(h) } }
                own.display = Display::TableCell; if own.position == Position::Static && false { own.position = Position::Relative }
                if collapse { let half = |x: f32| (x / 2.0).max(if x > 0.0 { 0.5 } else { 0.0 }); for i in 0..4 { own.border_width[i] = half(own.border_width[i]) } }
                let va = own.vertical_align; let rp = self.replaced(cn, &cs.cs, sc);
                if let Some(id) = self.element(tr, cn, &cs, Arc::new(own), inner, rp) {
                    let mut z = tr.style(id).unwrap().clone(); z.grid_row = taffy::Line { start: t::line(r as i16 + 1 + cap), end: t::span(rspan as u16) }; z.grid_column = taffy::Line { start: t::line(col as i16 + 1), end: t::span(cspan as u16) };
                    z.align_content = match va { VerticalAlign::Middle => t::AlignContent::CENTER, VerticalAlign::Bottom => t::AlignContent::END, _ => t::AlignContent::START }; let _ = tr.set_style(id, z); kids.push(id); members.push(cn);
                }
                col += cspan;
            }
            if rn != NIL { self.rows.push((rn, rs.cs.clone(), members)) }
        }
        for (g, gs, m) in groups { self.rows.push((g, gs.cs.clone(), m)) }
        let fixed = s.width != Length::Auto && s.other.get("table-layout").is_some_and(|v| &**v == "fixed");
        ts.grid_template_columns = colw.iter().map(|w| t::GridTemplateComponent::Single(match *w { Length::Px(p) => t::minmax(if fixed { t::MinTrackSizingFunction::length(p) } else { t::MinTrackSizingFunction::length(p) }, t::MaxTrackSizingFunction::length(p)), Length::Percent(p) => t::minmax(t::MinTrackSizingFunction::percent(p), t::MaxTrackSizingFunction::percent(p)), _ if fixed => t::minmax(t::MinTrackSizingFunction::length(0.0), t::MaxTrackSizingFunction::fr(1.0)), _ => t::minmax(t::MinTrackSizingFunction::auto(), t::MaxTrackSizingFunction::auto()) })).collect();
        ts.grid_template_rows = (0..cap).map(|_| 0.0).chain(heights).map(|h| t::GridTemplateComponent::Single(if h > 0.0 { t::minmax(t::MinTrackSizingFunction::length(h), t::MaxTrackSizingFunction::auto()) } else { t::minmax(t::MinTrackSizingFunction::auto(), t::MaxTrackSizingFunction::auto()) })).collect();
        ts.gap = taffy::Size { width: t::LengthPercentage::length(sx), height: t::LengthPercentage::length(sy) };
        let pad = |l: Length, e: f32| t::LengthPercentage::length(if collapse { 0.0 } else { side(&l, sc.basis) } + e); ts.padding = taffy::Rect { top: pad(s.padding[0], sy), right: pad(s.padding[1], sx), bottom: pad(s.padding[2], sy), left: pad(s.padding[3], sx) };
        if s.width == Length::Auto { ts.size.width = t::Dimension::fit_content() }
        let id = tr.new_with_children(ts, &kids).unwrap(); self.info.insert((sc.tree, id), BoxInfo { node: n, style: s, kind: BK::Normal, marker: None }); id
    }
}
thread_local! { static SUB_IDS: RefCell<FxHashMap<usize, usize>> = RefCell::default(); }
trait Extra { fn transform_present(&self) -> bool; }
impl Extra for ComputedStyle { fn transform_present(&self) -> bool { self.other.get("transform").is_some_and(|t| &**t != "none") } }
trait FirstEl { fn first_element(&self, n: NodeId) -> Option<NodeId>; }
impl FirstEl for Document { fn first_element(&self, n: NodeId) -> Option<NodeId> { self.children(n).find(|c| self.is_element(*c)) } }

// ---- grid values ----
type Track = t::TrackSizingFunction;
fn track(w: &str, c: &css::Ctx, b: f32) -> Option<Track> {
    if let Some(i) = w.strip_prefix("minmax(") { let a = split_top(i.strip_suffix(')')?, b','); if a.len() != 2 { return None; } return Some(t::minmax(tmin(a[0], c, b)?, tmax(a[1], c, b)?)); }
    if let Some(i) = w.strip_prefix("fit-content(") { let l = css::parse_len(i.strip_suffix(')')?, c)?; return Some(t::minmax(t::MinTrackSizingFunction::auto(), match l { Length::Percent(p) => t::MaxTrackSizingFunction::fit_content_percent(p), l => t::MaxTrackSizingFunction::fit_content_px(l.resolve(b)?) })); }
    if w.ends_with("fr") { return Some(t::minmax(t::MinTrackSizingFunction::auto(), tmax(w, c, b)?)); }
    Some(t::minmax(tmin(w, c, b)?, tmax(w, c, b)?))
}
fn tmin(w: &str, c: &css::Ctx, b: f32) -> Option<t::MinTrackSizingFunction> { Some(match css::parse_len(w, c)? { Length::Auto | Length::FitContent => t::MinTrackSizingFunction::auto(), Length::MinContent => t::MinTrackSizingFunction::min_content(), Length::MaxContent => t::MinTrackSizingFunction::max_content(), Length::Percent(p) => t::MinTrackSizingFunction::percent(p), l => t::MinTrackSizingFunction::length(l.resolve(b)?) }) }
fn tmax(w: &str, c: &css::Ctx, b: f32) -> Option<t::MaxTrackSizingFunction> { if let Some(f) = w.strip_suffix("fr") { return Some(t::MaxTrackSizingFunction::fr(f.parse().ok()?)); } Some(match css::parse_len(w, c)? { Length::Auto | Length::FitContent => t::MaxTrackSizingFunction::auto(), Length::MinContent => t::MaxTrackSizingFunction::min_content(), Length::MaxContent => t::MaxTrackSizingFunction::max_content(), Length::Percent(p) => t::MaxTrackSizingFunction::percent(p), l => t::MaxTrackSizingFunction::length(l.resolve(b)?) }) }
type Comp = t::GridTemplateComponent<String>;
fn names_of(w: &str) -> Vec<String> { w.trim_matches(['[', ']']).split_whitespace().map(String::from).collect() }
fn tracks(v: &str, c: &css::Ctx, b: f32) -> (Vec<Comp>, Vec<Vec<String>>) {
    let (mut out, mut names, mut cur) = (vec![], vec![], vec![]);
    for w in words(v) {
        if w.starts_with('[') { cur.extend(names_of(w)); continue; }
        if let Some(i) = w.strip_prefix("repeat(").and_then(|i| i.strip_suffix(')')) {
            let Some((n, l)) = i.split_once(',') else { continue }; let count = match n.trim() { "auto-fill" => taffy::style::RepetitionCount::AutoFill, "auto-fit" => taffy::style::RepetitionCount::AutoFit, n => taffy::style::RepetitionCount::Count(n.parse().unwrap_or(1).clamp(1, 1000)) };
            let (mut ts, mut ln, mut lc) = (vec![], vec![], vec![]); for x in words(l) { if x.starts_with('[') { lc.extend(names_of(x)) } else if let Some(tk) = track(x, c, b) { ln.push(std::mem::take(&mut lc)); ts.push(tk) } } ln.push(lc);
            if ts.is_empty() { continue; } names.push(std::mem::take(&mut cur)); out.push(t::GridTemplateComponent::Repeat(taffy::style::GridTemplateRepetition { count, tracks: ts, line_names: ln }));
        } else if let Some(tk) = track(w, c, b) { names.push(std::mem::take(&mut cur)); out.push(t::GridTemplateComponent::Single(tk)) }
    }
    names.push(cur); if out.is_empty() { names.clear() } (out, names)
}
fn areas(v: &str) -> Option<taffy::style::GridTemplateAreas<String>> {
    let rows: Vec<Vec<&str>> = v.split(['"', '\'']).skip(1).step_by(2).map(|r| r.split_whitespace().collect()).collect(); if rows.is_empty() { return None; }
    let mut m: Vec<taffy::style::GridTemplateArea<String>> = vec![];
    for (r, row) in rows.iter().enumerate() { for (c, n) in row.iter().enumerate() { if n.starts_with('.') { continue; } let (r, c) = (r as u16 + 1, c as u16 + 1); match m.iter_mut().find(|a| a.name == *n) { Some(a) => { a.row_end = a.row_end.max(r + 1); a.column_end = a.column_end.max(c + 1) } None => m.push(taffy::style::GridTemplateArea { name: n.to_string(), row_start: r, row_end: r + 1, column_start: c, column_end: c + 1 }) } } }
    Some(taffy::style::GridTemplateAreas { areas: m, row_count: rows.len() as u16, column_count: rows.iter().map(|r| r.len()).max().unwrap_or(0) as u16 })
}
fn place(v: &str) -> t::GridPlacement<String> {
    let w = words(v); let num = w.iter().find_map(|x| x.parse::<i16>().ok()); let name = w.iter().find(|x| x.parse::<i16>().is_err() && **x != "span");
    if v == "auto" || w.is_empty() { return t::GridPlacement::Auto; }
    if w.contains(&"span") { let n = num.unwrap_or(1).max(1) as u16; return match name { Some(x) => t::GridPlacement::NamedSpan(x.to_string(), n), None => t::GridPlacement::Span(n) }; }
    match (name, num) { (Some(x), n) => t::GridPlacement::NamedLine(x.to_string(), n.unwrap_or(0)), (None, Some(0)) => t::GridPlacement::Auto, (None, Some(n)) => t::line(n), _ => t::GridPlacement::Auto }
}

// ---- output ----
struct Out<'b> { b: &'b Builder<'b>, boxes: Vec<LayoutBox>, by: FxHashMap<NodeId, usize>, margins: FxHashMap<usize, [f32; 4]>, w: f32, h: f32 }
impl Out<'_> {
    fn push(&mut self, parent: Option<usize>, bx: LayoutBox) -> usize { let i = self.boxes.len(); if !bx.anonymous { self.by.entry(bx.node).or_insert(i); } self.w = self.w.max(bx.rect[0] + bx.rect[2]); self.h = self.h.max(bx.rect[1] + bx.rect[3]); self.boxes.push(bx); if let Some(p) = parent { self.boxes[p].children.push(i) } i }
    fn walk(&mut self, tr: &Tr, tree: usize, n: TId, at: [f32; 2], parent: Option<usize>, abs: &mut FxHashMap<TId, [f32; 2]>) {
        let l = tr.unrounded_layout(n); let info = &self.b.info[&(tree, n)]; let s = info.style.clone();
        let hoisted = abs.remove(&n); let p = hoisted.map_or([at[0] + l.location.x, at[1] + l.location.y], |a| [a[0] + l.location.x, a[1] + l.location.y]);
        let rect = [p[0], p[1], l.size.width, l.size.height]; let bo = l.border; let pa = l.padding; let border = [bo.top, bo.right, bo.bottom, bo.left];
        for h in tr.hoisted_children(n).unwrap_or(&[]) { abs.insert(*h, p); }
        let content = [p[0] + bo.left + pa.left, p[1] + bo.top + pa.top, (l.size.width - bo.left - bo.right - pa.left - pa.right).max(0.0), (l.size.height - bo.top - bo.bottom - pa.top - pa.bottom).max(0.0)];
        let anon = info.kind == BK::Anonymous; let leaf = matches!(tr.get_node_context(n), Some(Ctx::Inline(_)));
        let mut style = s.clone(); if leaf { style = Arc::new(ComputedStyle { color: s.color, visibility: s.visibility, ..Default::default() }) }
        if !leaf { if let Some(t) = s.other.get("transform") { let c = self.b.st.ctx(s.font_size, s.line_height); if let Some(m) = css::parse_transform(t, &c, rect[2], rect[3]) { let mut q = (*s).clone(); q.transform = Some(m); style = Arc::new(q) } } }
        let clip = if !leaf && (s.overflow_x != Overflow::Visible || s.overflow_y != Overflow::Visible) { Some([p[0] + bo.left, p[1] + bo.top, (rect[2] - bo.left - bo.right).max(0.0), (rect[3] - bo.top - bo.bottom).max(0.0)]) } else { None };
        let stacking = !leaf && (s.position != Position::Static || s.opacity < 1.0 || style.transform.is_some());
        let mut text = vec![];
        if let Some(m) = &info.marker { let w = M.with_borrow_mut(|q| { let f = q.font(&s); q.width(f, m) }); let (a, d) = M.with_borrow_mut(|q| { let f = q.font(&s); (q.fonts[f].ascent, q.fonts[f].descent) }); let first = rect[1] + bo.top + pa.top;
            text.push(TextRun { node: info.node, text: m.clone(), x: if s.list_inside { content[0] } else { content[0] - w - 7.0 }, y: first, width: w, baseline: first + (s.line_height - a - d) / 2.0 + a, line_height: s.line_height, style: s.clone() }) }
        let before_box = [self.w, self.h];
        let me = self.push(parent, LayoutBox { node: info.node, anonymous: anon, rect, content, border, style, text, z: if stacking { s.z_index.unwrap_or(0) } else { 0 }, stacking, clip, replaced: info.kind == BK::Replaced, fragments: vec![], children: vec![] });
        let after_box = [self.w, self.h];
        self.margins.insert(me, [l.margin.top, l.margin.right, l.margin.bottom, l.margin.left]);
        if let Some(Ctx::Inline(i)) = tr.get_node_context(n) {
            let mut o = LineOut { runs: vec![], atoms: vec![], frags: vec![], last_baseline: 0.0 }; i.lines(l.size.width, Some(&mut o));
            // Inline boxes hold what stands in them, as in the document: the inner ones are on top. The parts of a box on its lines come one after another.
            o.frags.sort_by_key(|f| f.0); let (mut frags, mut atoms) = (o.frags.into_iter().peekable(), o.atoms.into_iter().peekable());
            // the box around the items, and the box that takes the text: an inline box painted as one, or the block
            let mut around = vec![(me, me)]; let mut takes = vec![me; i.items.len()];
            for (k, it) in i.items.iter().enumerate() {
                let (up, text) = around[around.len() - 1];
                match it {
                    Item::Open { node, style } => {
                        let mut to = (up, text); let mut own = None; // the box of a ::before or ::after
                        while let Some((_, mut r)) = frags.next_if(|f| f.0 == k) {
                            r[0] += p[0]; r[1] += p[1]; let stacking = style.position != Position::Static || style.opacity < 1.0;
                            let b = if let Some(b) = if *node == NIL { own } else { self.by.get(node).copied() } { let x = &mut self.boxes[b]; x.fragments.push(r); x.rect = union(x.rect, r); x.content = x.rect; b }
                                else { self.push(Some(up), LayoutBox { node: *node, anonymous: *node == NIL, rect: r, content: r, border: style.border_width, z: if stacking { style.z_index.unwrap_or(0) } else { 0 }, stacking, style: style.clone(), text: vec![], clip: None, replaced: false, fragments: vec![r], children: vec![] }) };
                            own = Some(b); to = (b, if stacking { b } else { text })
                        }
                        around.push(to)
                    }
                    Item::Close { .. } => if around.len() > 1 { around.pop(); },
                    Item::Text { .. } => takes[k] = text,
                    Item::Atomic { sub, .. } => while let Some((_, x, y)) = atoms.next_if(|a| a.0 == k) { let id = SUB_IDS.with_borrow(|m| m[&(&**sub as *const Sub as usize)]); self.walk(&sub.tree, id, sub.root, [p[0] + x + sub.margin[3], p[1] + y + sub.margin[0]], Some(up), &mut FxHashMap::default()) }
                    Item::Break => {}
                }
            }
            for (k, mut r) in o.runs { r.x += p[0]; r.y += p[1]; r.baseline += p[1]; self.w = self.w.max(r.x + r.width); self.boxes[takes[k]].text.push(r) }
        }
        for c in tr.children(n).unwrap_or_default() { self.walk(tr, tree, c, p, Some(me), abs) }
        // Overflow inside a scrolling or clipped container belongs to that container, and that of <html> and <body> to the window.
        // Fixed overlays do not enlarge the document.
        if s.position == Position::Fixed { [self.w, self.h] = before_box }
        else { if s.overflow_x != Overflow::Visible { self.w = after_box[0] } if s.overflow_y != Overflow::Visible && !matches!(self.b.doc.tag(info.node), "html" | "body") { self.h = after_box[1] } }
    }
}
fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] { let (x, y) = (a[0].min(b[0]), a[1].min(b[1])); [x, y, (a[0] + a[2]).max(b[0] + b[2]) - x, (a[1] + a[3]).max(b[1] + b[3]) - y] }

#[derive(Default)]
pub struct Built {
    pub tree: LayoutTree, pub styles: FxHashMap<NodeId, Styled>,
    /// Of ::before (false) and ::after (true)
    pub pseudo: FxHashMap<(NodeId, bool), PseudoStyle>,
    /// By box index: bounding boxes changed by transforms, and used margins
    pub visual: FxHashMap<usize, [f32; 4]>, pub margins: FxHashMap<usize, [f32; 4]>,
    /// Styles asked for elements without a box
    pub late: std::cell::RefCell<Option<Styler>>,
    /// By box index: the box around it. Made on first use.
    pub parents: std::cell::OnceCell<Vec<usize>>,
    /// Every box moves with the window: none is fixed or sticky
    pub as_one: bool,
    /// Made when asked for, see geometry.rs: the boxes for one state of the scroll positions, and scroll sizes by box index
    pub(crate) geo: std::cell::RefCell<Option<(u64, std::sync::Arc<crate::geometry::Geo>)>>, pub(crate) extents: std::cell::RefCell<FxHashMap<usize, [f32; 2]>>,
}
/// Elements below this level get no box: layout recurses, and a page must not be able to overflow the stack.
/// Chrome allows 512 levels.
const MAX_DEPTH: usize = 10_000;
pub fn build(view: &PageView) -> Built {
    // layout recurses over the tree, so deep pages get a thread with a large stack
    let d: &Document = view.doc; let (mut depth, mut max, mut n) = (0usize, 0usize, rl_dom::DOC); let mut cut = vec![];
    loop {
        if depth == MAX_DEPTH && d.children(n).any(|c| !d.is_text(c)) { cut.push(n) }
        if d.node(n).first != NIL { n = d.node(n).first; depth += 1; max = max.max(depth); continue; }
        while n != rl_dom::DOC && d.node(n).next == NIL { n = d.node(n).parent; depth = depth.saturating_sub(1); if n == NIL { break; } }
        if n == rl_dom::DOC || n == NIL { break; } n = d.node(n).next;
    }
    if max < 60 { return build_here(view); }
    if !cut.is_empty() {
        let mut doc = d.clone();
        for n in cut {
            // Keep a text run in the last box so deeply nested content still
            // contributes to the height of its ancestors. Leave the DOM intact.
            let text = rl_dom::output::to_text(d, n);
            while doc.node(n).first != NIL { let k = doc.node(n).first; doc.detach(k) }
            if !text.is_empty() { let leaf = doc.create_text(text); doc.append(n, leaf); }
        }
        return build(&PageView { doc: &mut doc, url: view.url.clone(), viewport: view.viewport.clone(), scroll: view.scroll, media: view.media.clone(), stylesheets: view.stylesheets.clone() });
    }
    let size = (max * 48 * 1024).clamp(16 << 20, 1 << 30);
    struct Lent<'a, 'b>(&'a PageView<'b>);
    // SAFETY: this thread waits in `scope` until the other one ends, so the view is never used by two threads at once.
    unsafe impl Send for Lent<'_, '_> {}
    impl Lent<'_, '_> { fn build(self) -> Built { build_here(self.0) } }
    let lent = Lent(view);
    std::thread::scope(|s| std::thread::Builder::new().stack_size(size).spawn_scoped(s, move || lent.build()).ok().and_then(|h| h.join().ok())).unwrap_or_default()
}
fn build_here(view: &PageView) -> Built {
    let doc: &Document = view.doc; let root = doc.document_element(); let (vw, vh) = (view.viewport.width as f32, view.viewport.height as f32); let mut widths = FxHashMap::default();
    for pass in 0..2 {
        SUB_IDS.with_borrow_mut(|m| m.clear());
        let mut b = Builder { doc, st: Styler::new(view), info: Default::default(), order: 0, widths: std::mem::take(&mut widths), calc_used: false, rows: vec![], counters: Default::default(), quirk_h: vh };
        if root == NIL { break; }
        let base = b.st.root(); let st = b.st.style(doc, root, &base, rl_dom::DOC); let _ = b.quirk_h;
        if st.cs.display == Display::None { return Built { tree: LayoutTree { background: Color::WHITE, width: vw, height: vh, ..Default::default() }, styles: b.st.styles, pseudo: b.st.pseudo, ..Default::default() }; }
        let mut tr = new_tree(); let sc = Scope { root: rl_dom::DOC, tree: 0, basis: vw, basis_h: Some(vh) };
        let Some(id) = b.element(&mut tr, root, &st, st.cs.clone(), sc, None) else { break };
        // margins do not leave the root element: they are part of the page's height
        if let Ok(s) = tr.style(id) { if s.display == taffy::Display::Block { let s = taffy::Style { display: taffy::Display::FlowRoot, ..s.clone() }; let _ = tr.set_style(id, s); } }
        // the initial containing block has the viewport's size
        let icb = tr.new_with_children(taffy::Style { display: taffy::Display::FlowRoot, position: taffy::Position::Relative, size: taffy::Size { width: t::Dimension::length(vw), height: t::Dimension::length(vh) }, ..Default::default() }, &[id]).unwrap();
        let _ = tr.compute_layout_with_measure(icb, taffy::Size { width: AvailableSpace::Definite(vw), height: AvailableSpace::Definite(vh) }, measure);
        finalize(&mut tr, icb);
        let mut out = Out { b: &b, boxes: vec![], by: Default::default(), margins: Default::default(), w: vw, h: vh }; let mut abs = FxHashMap::default();
        for h in tr.hoisted_children(icb).unwrap_or(&[]) { abs.insert(*h, [0.0, 0.0]); }
        out.walk(&tr, 0, id, [0.0, 0.0], None, &mut abs);
        if pass == 0 && b.calc_used { for x in &out.boxes { if !x.anonymous { widths.insert(x.node, [x.content[2], x.content[3]]); } } continue; }
        // an inline box split by blocks covers those blocks too
        let mut split: Vec<(NodeId, usize)> = out.boxes.iter().enumerate().filter(|(_, x)| !x.anonymous && !x.replaced && x.style.display == Display::Inline).map(|(i, x)| (x.node, i)).collect(); split.sort_unstable_by(|a, b| b.cmp(a));
        for (n, i) in split { for c in doc.children(n) { if let Some(j) = out.by.get(&c) { let k = &out.boxes[*j]; if matches!(k.style.position, Position::Absolute | Position::Fixed) || (k.rect[2] == 0.0 && k.rect[3] == 0.0) { continue; }
            let (r, block) = (k.rect, !matches!(k.style.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable)); if !block && k.style.display != Display::Inline { continue; }
            let me = &mut out.boxes[i]; me.rect = if me.rect[2] == 0.0 { r } else { union(me.rect, r) }; } } }
        if doc.children(root).any(|c| doc.tag(c) == "frameset") { crate::frameset::place(doc, root, [vw, vh], |n, r| if let Some(i) = out.by.get(&n) { let b = &mut out.boxes[*i]; (b.rect, b.content, b.border, b.replaced) = (r, r, [0.0; 4], doc.tag(n) == "frame") }) }
        // rows and row groups are the union of their cells
        for (n, s, m) in &b.rows { let Some(r) = m.iter().filter_map(|c| out.by.get(c).map(|i| out.boxes[*i].rect)).reduce(union) else { continue }; let i = out.boxes.len(); out.boxes.push(LayoutBox { node: *n, anonymous: false, rect: r, content: r, border: [0.0; 4], style: s.clone(), text: vec![], z: 0, stacking: false, clip: None, replaced: false, fragments: vec![], children: vec![] }); out.by.insert(*n, i);
            // painted before the cells: first child of the table box
            let cell = out.by[&m[0]]; if let Some(p) = out.boxes.iter().position(|b| b.children.contains(&cell)) { let at = out.boxes[p].children.iter().position(|c| *c == cell).unwrap(); out.boxes[p].children.insert(at.min(0), i) } }
        let mut visual = FxHashMap::default(); if out.boxes.iter().any(|b| b.style.transform.is_some()) { transforms(&out.boxes, &mut visual, 0, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], false); }
        let (boxes, by, w, h, margins) = (out.boxes, out.by, out.w, out.h, out.margins);
        // hidden overflow of <html> or <body> belongs to the window: nothing can be reached outside it
        let w = if doc.children(root).filter(|c| doc.tag(*c) == "body").chain([root]).any(|n| b.st.styles.get(&n).is_some_and(|s| matches!(s.cs.overflow_x, Overflow::Hidden | Overflow::Clip))) { w.min(vw) } else { w };
        let bg = |n: NodeId| b.st.styles.get(&n).map(|s| s.cs.background_color).filter(|c| c.a > 0.0); let body = doc.children(root).find(|c| doc.tag(*c) == "body").unwrap_or(NIL);
        let background = bg(root).or_else(|| bg(body)).unwrap_or(Color::WHITE);
        let as_one = !boxes.iter().any(|b| matches!(b.style.position, Position::Fixed | Position::Sticky));
        return Built { tree: LayoutTree { boxes, width: w, height: h, background, by_node: by }, styles: b.st.styles, pseudo: b.st.pseudo, visual, margins, as_one, ..Default::default() };
    }
    Built { tree: LayoutTree { background: Color::WHITE, width: vw, height: vh, ..Default::default() }, ..Default::default() }
}
fn transforms(b: &[LayoutBox], vis: &mut FxHashMap<usize, [f32; 4]>, i: usize, m: [f32; 6], mut on: bool) {
    let mut m = m; let r = b[i].rect;
    if let Some(n) = b[i].style.transform {
        on = true; let (ox, oy) = (r[0] + b[i].style.transform_origin.0.resolve(r[2]).unwrap_or(0.0), r[1] + b[i].style.transform_origin.1.resolve(r[3]).unwrap_or(0.0));
        let n = [n[0], n[1], n[2], n[3], ox + n[4] - n[0] * ox - n[2] * oy, oy + n[5] - n[1] * ox - n[3] * oy];
        m = [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];
    }
    if on {
        let q = [(r[0], r[1]), (r[0] + r[2], r[1]), (r[0], r[1] + r[3]), (r[0] + r[2], r[1] + r[3])].map(|(x, y)| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
        let f = |g: fn(f32, f32) -> f32, k: usize| q.iter().map(|p| if k == 0 { p.0 } else { p.1 }).reduce(g).unwrap(); let (x, y) = (f(f32::min, 0), f(f32::min, 1)); vis.insert(i, [x, y, f(f32::max, 0) - x, f(f32::max, 1) - y]);
    }
    for c in &b[i].children { transforms(b, vis, *c, m, on) }
}
