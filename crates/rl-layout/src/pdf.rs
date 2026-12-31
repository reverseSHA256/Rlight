//! PDF output: every page is a picture plus an invisible text layer (selectable, searchable) and link areas.
use crate::images::{Images, blocking};
use crate::paint::{Content, PaintArea, Scene, paint};
use crate::*;
use anyhow::{Result, bail};
use flate2::{Compression, write::ZlibEncoder};
use rl_engine::{Browser, Page};
use rustc_hash::FxHashMap;
use std::fmt::Write as _;
use std::io::Write as _;

/// Sizes and margins in inches; margins are top, right, bottom, left.
#[derive(Clone, Debug)]
pub struct PdfOptions {
    /// Only the box of this element
    pub node: Option<rl_dom::NodeId>,
    /// Parts to leave out before layout, see `ScreenshotOptions::strip`
    pub strip: Vec<String>,
    pub paper_width: f32,
    pub paper_height: f32,
    pub margins: [f32; 4],
    pub landscape: bool,
    pub scale: f32,
    pub print_background: bool,
    /// Only the readable text of the page in a plain style, no pictures
    pub reader_mode: bool,
    /// Pages to write, first and last of each range, from 1; empty = all
    pub ranges: Vec<(usize, usize)>,
}
/// "1-3", "5", "-2", "4-"
pub fn page_range(s: &str) -> Option<(usize, usize)> {
    let n = |s: &str, none: usize| if s.trim().is_empty() { Some(none) } else { s.trim().parse::<usize>().ok().filter(|n| *n > 0) };
    let (a, b) = match s.split_once('-') { Some((a, b)) if !(a.trim().is_empty() && b.trim().is_empty()) => (n(a, 1)?, n(b, usize::MAX)?), Some(_) => return None, None => { let x = n(s, 0)?; (x, x) } };
    (a > 0 && a <= b).then_some((a, b))
}
impl Default for PdfOptions {
    fn default() -> Self { Self { ranges: vec![], reader_mode: false, node: None, strip: vec![], paper_width: 8.5, paper_height: 11.0, margins: [0.4; 4], landscape: false, scale: 1.0, print_background: false } }
}
/// Picture pixels per CSS pixel (2 = 192 dpi)
const RASTER: f32 = 2.0;
const MAX_PAGES: usize = 2000;

struct Sheet { w: f32, h: f32, cw: f32, ch: f32, left: f32, top: f32, scale: f32 }
fn sheet(o: &PdfOptions) -> Result<Sheet> {
    let (w, h) = if o.landscape { (o.paper_height, o.paper_width) } else { (o.paper_width, o.paper_height) };
    let m = o.margins;
    if ![w, h, m[0], m[1], m[2], m[3], o.scale].iter().all(|v| v.is_finite()) || m.iter().any(|v| *v < 0.0) || w > 200.0 || h > 200.0 { bail!("invalid paper size or margins"); }
    if !(0.1..=10.0).contains(&o.scale) { bail!("scale must be between 0.1 and 10"); }
    let (cw, ch) = ((w - m[1] - m[3]) * 96.0 / o.scale, (h - m[0] - m[2]) * 96.0 / o.scale);
    if cw < 8.0 || ch < 8.0 { bail!("margins leave no room for content"); }
    Ok(Sheet { w: w * 72.0, h: h * 72.0, cw, ch, left: m[3] * 72.0, top: m[0] * 72.0, scale: o.scale * 0.75 })
}

pub async fn pdf(page: &Page, browser: &Browser, mut o: PdfOptions) -> Result<Vec<u8>> {
    let sh = sheet(&o)?;
    let l = crate::png::load(page, browser, Some((sh.cw.floor() as u32, sh.ch.floor() as u32)), o.reader_mode, o.strip.clone(), o.node).await?;
    o.node = l.local;
    blocking(move || render(&l.scene, &l.images, &o)).await?
}

/// Texts as they are read. An inline box painted as one (position: relative, opacity) has its text for itself: it goes back between the texts of its lines.
pub(crate) fn in_order(boxes: &[LayoutBox]) -> Vec<&TextRun> {
    let mut o: Vec<&TextRun> = vec![]; let mut from = 0; let mut mixed = false;
    let sort = |l: &mut [&TextRun]| l.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    for b in boxes {
        if b.fragments.is_empty() { if mixed { sort(&mut o[from..]) } from = o.len(); mixed = false } else if !b.text.is_empty() { mixed = true }
        o.extend(&b.text)
    }
    if mixed { sort(&mut o[from..]) } o
}

/// A text of the text layer, at its place on the page.
struct Run<'a> { text: &'a str, size: f32, x: f32, baseline: f32, width: f32 }
/// All texts that the picture shows, in reading order. Those of a child window stand where the window stands, cut at its edges.
fn runs(s: &Scene) -> Vec<Run<'_>> {
    let mut o = vec![];
    // scene, box to go on with, how far the scene is moved, the area that shows: left, top, right, bottom
    let mut open: Vec<(&Scene, usize, [f32; 2], [f32; 4])> = vec![(s, 0, [0.0; 2], [f32::MIN, f32::MIN, f32::MAX, f32::MAX])];
    while let Some((s, from, [dx, dy], a)) = open.pop() {
        let boxes = &s.tree.boxes;
        let window = (from..boxes.len()).find_map(|i| match s.contents.get(&boxes[i].node) { Some(Content::Page { scene, scroll, .. }) if boxes[i].replaced && boxes[i].style.visibility == Visibility::Visible => Some((i, &**scene, scroll)), _ => None });
        let end = window.map_or(boxes.len(), |w| w.0);
        o.extend(in_order(&boxes[from..end]).into_iter().filter(|t| t.style.visibility == Visibility::Visible && t.width > 0.0 && !t.text.trim().is_empty())
            .map(|t| Run { text: &t.text, size: t.style.font_size, x: t.x + dx, baseline: t.baseline + dy, width: t.width })
            .filter(|t| t.baseline > a[1] && t.baseline <= a[3] && t.x + t.width > a[0] && t.x < a[2]));
        let Some((i, inner, scroll)) = window else { continue };
        let c = boxes[i].content; let (x, y) = (c[0] + dx, c[1] + dy);
        open.push((s, i + 1, [dx, dy], a));
        open.push((inner, 0, [x - scroll.0, y - scroll.1], [a[0].max(x), a[1].max(y), a[2].min(x + c[2]), a[3].min(y + c[3])]));
    }
    o
}

/// Page breaks (y positions) that do not cut through lines of text or small images.
fn breaks(s: &Scene, page_h: f32, from: f32, total: f32) -> Vec<f32> {
    let mut spans: Vec<(f32, f32)> = vec![];
    for b in &s.tree.boxes {
        for t in &b.text { spans.push((t.y.min(t.baseline - t.style.font_size), (t.y + t.line_height).max(t.baseline + t.style.font_size * 0.3))); }
        if b.replaced && b.rect[3] < page_h * 0.8 { spans.push((b.rect[1], b.rect[1] + b.rect[3])); }
    }
    spans.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut out = vec![from];
    let mut y = from;
    while y + page_h < total - 0.5 && out.len() < MAX_PAGES {
        let end = y + page_h;
        let mut cut = end;
        // spans are sorted by their lower edge, so one pass finds every overlap as the cut moves up
        for &(a, b) in &spans { if b <= y { break; } if a < cut - 0.5 && b > cut + 0.5 && a > y + page_h * 0.3 { cut = a; } }
        y = cut;
        out.push(y);
    }
    out
}

/// PDF text is stored left to right as seen, so right-to-left words are reversed.
fn visual_order(s: &str) -> Vec<char> {
    let mut v: Vec<char> = s.chars().collect();
    let rtl = |c: char| matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF);
    let mut i = 0;
    while i < v.len() {
        if !rtl(v[i]) { i += 1; continue; }
        let end = (i..v.len()).take_while(|&k| rtl(v[k]) || v[k] == ' ').filter(|&k| rtl(v[k])).last().unwrap_or(i);
        v[i..=end].reverse();
        i = end + 1;
    }
    v
}

#[derive(Default)]
struct Writer { buf: Vec<u8>, at: Vec<usize> }
impl Writer {
    fn id(&mut self) -> usize { self.at.push(0); self.at.len() }
    fn obj(&mut self, id: usize, body: &str) { self.at[id - 1] = self.buf.len(); let _ = write!(self.buf, "{id} 0 obj\n{body}\nendobj\n"); }
    fn stream(&mut self, id: usize, dict: &str, data: &[u8]) {
        self.at[id - 1] = self.buf.len();
        let _ = write!(self.buf, "{id} 0 obj\n<<{dict}/Length {}>>\nstream\n", data.len());
        self.buf.extend_from_slice(data);
        self.buf.extend_from_slice(b"\nendstream\nendobj\n");
    }
}
fn deflate(d: &[u8], level: u32) -> Vec<u8> { let mut e = ZlibEncoder::new(vec![], Compression::new(level)); let _ = e.write_all(d); e.finish().unwrap_or_default() }
fn utf16(s: &str) -> String { let mut o = String::from("<FEFF"); for u in s.encode_utf16() { let _ = write!(o, "{u:04X}"); } o.push('>'); o }

/// Builds the file from a scene laid out for the sheet width.
pub fn render(s: &Scene, images: &Images, o: &PdfOptions) -> Result<Vec<u8>> {
    let sh = sheet(o)?;
    let mut w = Writer::default();
    w.buf.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    let (catalog, pages, font, cid, uni, desc, info) = (w.id(), w.id(), w.id(), w.id(), w.id(), w.id(), w.id());
    let part = match o.node { Some(n) => Some(s.tree.by_node.get(&n).map(|i| s.tree.boxes[*i].rect).filter(|r| r[2] > 0.0 && r[3] > 0.0).ok_or_else(|| anyhow::anyhow!("the element is not visible, so there is nothing to draw"))?), None => None };
    // the area to show: left edge, width, lower edge
    let (x0, aw, end) = part.map_or((0.0, sh.cw, s.tree.height), |r| (r[0], r[2].min(sh.cw), r[1] + r[3]));
    let ys = breaks(s, sh.ch, part.map_or(0.0, |r| r[1]), end);
    let wanted = |i: usize| o.ranges.is_empty() || o.ranges.iter().any(|r| (r.0..=r.1).contains(&(i + 1)));
    let count = (0..ys.len()).filter(|i| wanted(*i)).count();
    if count == 0 { anyhow::bail!("page range exceeds page count, the document has {}", ys.len()); }
    let mut cids: FxHashMap<char, u16> = FxHashMap::default();
    let mut kids = String::new();
    let runs = runs(s);
    for (i, &y) in ys.iter().enumerate().filter(|(i, _)| wanted(*i)) {
        let h = ys.get(i + 1).map_or(end.min(y + sh.ch), |n| *n) - y;
        let h = if h > 0.0 { h } else { sh.ch };
        let pm = paint(s, images, PaintArea { x: x0, y, w: aw, h, scale: RASTER, base: Some(Color::WHITE), backgrounds: o.print_background })?;
        let (pw, ph) = (pm.width(), pm.height());
        let rgb = crate::png::rgb(&pm);
        drop(pm);
        let mut data = deflate(&rgb, 6);
        let mut filter = "FlateDecode";
        if data.len() > 400_000 { let j = crate::png::jpeg(&rgb, pw, ph, 88)?; if j.len() * 2 < data.len() { data = j; filter = "DCTDecode"; } }
        drop(rgb);
        let img = w.id();
        w.stream(img, &format!("/Type/XObject/Subtype/Image/Width {pw}/Height {ph}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/{filter}"), &data);

        let (iw, ih) = (aw * sh.scale, h * sh.scale);
        let top = sh.h - sh.top;
        let mut c = format!("q {iw:.3} 0 0 {ih:.3} {:.3} {:.3} cm /I Do Q\nBT 3 Tr\n", sh.left, top - ih);
        for t in runs.iter().filter(|t| t.baseline > y && t.baseline <= y + h && (part.is_none() || (t.x + t.width > x0 && t.x < x0 + aw))) {
            let n = t.text.chars().count() as f32;
            let size = t.size * sh.scale;
            if size <= 0.0 { continue; }
            // every glyph is half an em wide; Tz stretches the run to its painted width
            let _ = write!(c, "/F {size:.2} Tf {:.2} Tz 1 0 0 1 {:.2} {:.2} Tm <", t.width * sh.scale * 100.0 / (n * size * 0.5), sh.left + (t.x - x0) * sh.scale, top - (t.baseline - y) * sh.scale);
            for ch in visual_order(t.text) {
                let next = cids.len() as u16 + 1;
                let id = if cids.len() < 60_000 { *cids.entry(ch).or_insert(next) } else { cids.get(&ch).copied().unwrap_or(1) };
                let _ = write!(c, "{id:04X}");
            }
            c.push_str("> Tj\n");
        }
        c.push_str("ET");
        let cont = w.id();
        w.stream(cont, "/Filter/FlateDecode", &deflate(c.as_bytes(), 6));
        let mut annots = String::new();
        for (r, u) in s.links.iter().filter(|(r, _)| r[1] + r[3] > y && r[1] < y + h && r[2] > 0.0 && r[3] > 0.0 && (part.is_none() || (r[0] + r[2] > x0 && r[0] < x0 + aw))) {
            let a = w.id();
            let (t, b) = ((r[1] - y).max(0.0), (r[1] + r[3] - y).min(h));
            let uri: String = u.bytes().map(|b| if (33..127).contains(&b) && !b"()\\<>".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
            w.obj(a, &format!("<</Type/Annot/Subtype/Link/Border[0 0 0]/Rect[{:.2} {:.2} {:.2} {:.2}]/A<</S/URI/URI({uri})>>>>", sh.left + (r[0] - x0) * sh.scale, top - b * sh.scale, sh.left + (r[0] - x0 + r[2]) * sh.scale, top - t * sh.scale));
            let _ = write!(annots, "{a} 0 R ");
        }
        let p = w.id();
        w.obj(p, &format!("<</Type/Page/Parent {pages} 0 R/MediaBox[0 0 {:.2} {:.2}]/Resources<</XObject<</I {img} 0 R>>/Font<</F {font} 0 R>>>>/Contents {cont} 0 R/Annots[{annots}]>>", sh.w, sh.h));
        let _ = write!(kids, "{p} 0 R ");
    }
    w.obj(catalog, &format!("<</Type/Catalog/Pages {pages} 0 R/ViewerPreferences<</DisplayDocTitle true>>>>"));
    w.obj(pages, &format!("<</Type/Pages/Count {}/Kids[{kids}]>>", count));
    w.obj(font, &format!("<</Type/Font/Subtype/Type0/BaseFont/Helvetica/Encoding/Identity-H/DescendantFonts[{cid} 0 R]/ToUnicode {uni} 0 R>>"));
    w.obj(cid, &format!("<</Type/Font/Subtype/CIDFontType2/BaseFont/Helvetica/CIDSystemInfo<</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/FontDescriptor {desc} 0 R/DW 500/CIDToGIDMap/Identity>>"));
    w.obj(desc, "<</Type/FontDescriptor/FontName/Helvetica/Flags 4/FontBBox[0 -200 1000 900]/ItalicAngle 0/Ascent 900/Descent -200/CapHeight 700/StemV 80>>");
    let mut map: Vec<(u16, char)> = cids.into_iter().map(|(c, i)| (i, c)).collect();
    map.sort_unstable();
    let mut cm = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo <</Registry (Adobe) /Ordering (UCS) /Supplement 0>> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    for part in map.chunks(100) {
        let _ = writeln!(cm, "{} beginbfchar", part.len());
        for (i, c) in part { let _ = write!(cm, "<{i:04X}> <"); for u in c.encode_utf16(&mut [0; 2]) { let _ = write!(cm, "{u:04X}"); } cm.push_str(">\n"); }
        cm.push_str("endbfchar\n");
    }
    cm.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend");
    w.stream(uni, "/Filter/FlateDecode", &deflate(cm.as_bytes(), 6));
    w.obj(info, &format!("<</Title {}/Producer(Rlight)>>", utf16(&s.title)));
    let xref = w.buf.len();
    let _ = write!(w.buf, "xref\n0 {}\n0000000000 65535 f \n", w.at.len() + 1);
    for a in &w.at { let _ = write!(w.buf, "{a:010} 00000 n \n"); }
    let _ = write!(w.buf, "trailer\n<</Size {}/Root {catalog} 0 R/Info {info} 0 R>>\nstartxref\n{xref}\n%%EOF\n", w.at.len() + 1);
    Ok(w.buf)
}
