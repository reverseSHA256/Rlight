//! Screenshots: collects what the page shows, fetches images, lays out and paints.
use crate::images::{self, Images, resolve_url};
use crate::paint::{Content, PaintArea, Scene, paint};
use crate::*;
use anyhow::{Result, bail};
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use rl_engine::{Browser, FieldState, LayoutProvider, Page, PageView, Viewport};
use std::fmt::Write;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat { Png, Jpeg { quality: u8 } }
/// Page area in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip { pub x: f32, pub y: f32, pub width: f32, pub height: f32 }
#[derive(Clone, Debug)]
pub struct ScreenshotOptions {
    /// Only the box of this element (needs layout, so it must be visible)
    pub node: Option<NodeId>,
    /// Leaves these parts out before layout (names of `rl_dom::output::strip`); with `node` only inside it
    pub strip: Vec<String>,
    /// Whole page instead of the visible viewport
    pub full_page: bool,
    pub clip: Option<Clip>,
    pub format: ImageFormat,
    /// Transparent instead of white where the page has no background (PNG only)
    pub omit_background: bool,
    /// Output pixels per CSS pixel; None = the page's device scale factor
    pub scale: Option<f32>,
    /// Render only the readable text of the page in a plain style
    pub reader_mode: bool,
}
impl Default for ScreenshotOptions {
    fn default() -> Self { Self { full_page: false, clip: None, node: None, strip: vec![], format: ImageFormat::Png, omit_background: false, scale: None, reader_mode: false } }
}

fn tag_attr<'a>(d: &'a Document, n: NodeId, a: &str) -> &'a str { d.attr(n, a).unwrap_or("") }
fn esc(s: &str, out: &mut String) {
    for c in s.chars() {
        match c { '<' => out.push_str("&lt;"), '>' => out.push_str("&gt;"), '&' => out.push_str("&amp;"), '"' => out.push_str("&quot;"),
            c if (c as u32) < 32 && !matches!(c, '\n' | '\t' | '\r') => {}, c => out.push(c) }
    }
}
fn write_xml(d: &Document, n: NodeId, extra: &str, out: &mut String, depth: u32) {
    if depth > 200 || out.len() > 8 << 20 { return; }
    match &d.node(n).data {
        NodeData::Text(t) => esc(t, out),
        NodeData::Element { name, attrs, .. } => {
            if matches!(&*name.local, "script" | "foreignObject") { return; }
            let _ = write!(out, "<{}", name.local);
            out.push_str(extra);
            for a in attrs {
                let l = &*a.name.local;
                if l == "xmlns" || l.starts_with("xmlns:") || l.contains([' ', '"', '<', '@']) || (l.contains(':') && l != "xlink:href") || (!extra.is_empty() && matches!(l, "width" | "height" | "color")) { continue; }
                let l = if l == "xlink:href" { "href" } else { l };
                let _ = write!(out, " {l}=\"");
                esc(&a.value, out);
                out.push('"');
            }
            out.push('>');
            for c in d.children(n) { write_xml(d, c, "", out, depth + 1); }
            let _ = write!(out, "</{}>", name.local);
        }
        _ => {}
    }
}
/// Inline SVG as a standalone file, with the symbols it uses from elsewhere in the page.
fn svg_xml(d: &Document, n: NodeId, b: &LayoutBox) -> String {
    let mut extra = format!(" xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" color=\"{}\"", b.content[2].max(1.0), b.content[3].max(1.0),
        format_args!("#{:02x}{:02x}{:02x}", b.style.color.r, b.style.color.g, b.style.color.b));
    for p in ["fill", "stroke", "stroke-width"] {
        if let Some(v) = b.style.other.get(p) && !v.contains("var(") && d.attr(n, p).is_none() { let _ = write!(extra, " {p}=\""); esc(v, &mut extra); extra.push('"'); }
    }
    let mut out = String::new();
    write_xml(d, n, &extra, &mut out, 0);
    let mut defs = String::new();
    for u in d.descendants(n).filter(|&u| d.tag(u) == "use") {
        let href = d.attr(u, "href").or_else(|| d.attrs(u).iter().find(|a| a.name.local.ends_with("href")).map(|a| &*a.value)).unwrap_or("");
        let Some(id) = href.strip_prefix('#') else { continue };
        if let Some(t) = d.descendants(DOC).find(|&t| d.attr(t, "id") == Some(id)) && !d.contains(n, t) { write_xml(d, t, "", &mut defs, 0); }
    }
    if !defs.is_empty() && out.ends_with("</svg>") { out.truncate(out.len() - 6); let _ = write!(out, "<defs>{defs}</defs></svg>"); }
    out
}
fn srcset(s: &str) -> Option<&str> { s.split(", ").next()?.split_ascii_whitespace().next().map(|u| u.trim_end_matches(',')) }

/// Live state of form controls, which exists only on the script side.
fn apply_forms(d: &Document, s: &mut Scene, forms: &[FieldState]) {
    for FieldState { node, value, checked, label, .. } in forms {
        let n = *node;
        match s.contents.get_mut(&n) {
            Some(Content::Check { on, .. }) => *on = *checked,
            Some(Content::Text { text, dim, center: false, .. }) if !tag_attr(d, n, "type").eq_ignore_ascii_case("file") => {
                *dim = value.is_empty();
                *text = if *dim { tag_attr(d, n, "placeholder").to_string() } else { value.clone() };
            }
            Some(Content::Arrow(t)) if !label.is_empty() => *t = label.split_whitespace().collect::<Vec<_>>().join(" "),
            _ => {}
        }
    }
}

/// Pictures of the canvases that scripts have drawn on, in document order; empty for the others.
async fn read_canvases(page: &Page, owner: NodeId) -> Vec<(NodeId, images::Img)> {
    if !page.with_node(owner, |v, _| v.doc.descendants(DOC).any(|n| v.doc.tag(n) == "canvas")).await.unwrap_or(false) { return vec![]; }
    let Ok(v) = page.eval_for(owner, "[...document.querySelectorAll('canvas')].map(c=>{try{return c.width*c.height<2e7?c.toDataURL():''}catch{return ''}})").await else { return vec![] };
    let ids = page.with_node(owner, |v, _| v.doc.descendants(DOC).filter(|&n| v.doc.tag(n) == "canvas").collect::<Vec<_>>()).await.unwrap_or_default();
    let l = v.as_array().cloned().unwrap_or_default(); if l.len() != ids.len() { return vec![]; }
    ids.into_iter().zip(l).filter_map(|(n, u)| Some((n, images::decode(&images::data_url(u.as_str()?)?)?))).collect()
}

/// Collects the content of replaced elements and links for an already laid out page.
pub fn build_scene(view: &PageView, tree: LayoutTree) -> Scene {
    let d = &*view.doc;
    let base = d.find_tag("base");
    let base_url = if base != NIL && d.attr(base, "href").is_some() { resolve_url(&view.url, tag_attr(d, base, "href")) } else { view.url.clone() };
    let mut s = Scene { base_url, title: d.title(), ..Default::default() };
    for b in &tree.boxes {
        if b.anonymous { continue; }
        let n = b.node;
        let val = |a: &str| tag_attr(d, n, a).to_string();
        let c = match d.tag(n) {
            "img" => image_url(d, n).map(|u| Content::Image { url: resolve_url(&s.base_url, u), alt: val("alt") }),
            "video" if d.attr(n, "poster").is_some() => Some(Content::Image { url: resolve_url(&s.base_url, tag_attr(d, n, "poster")), alt: String::new() }),
            "svg" => Some(Content::Svg(svg_xml(d, n, b))),
            "input" => match tag_attr(d, n, "type").to_ascii_lowercase().as_str() {
                "hidden" => None,
                t @ ("checkbox" | "radio") => Some(Content::Check { on: d.attr(n, "checked").is_some(), radio: t == "radio" }),
                "image" => Some(Content::Image { url: resolve_url(&s.base_url, tag_attr(d, n, "src")), alt: val("alt") }),
                "range" => { let g = |a: &str, x: f32| tag_attr(d, n, a).parse().unwrap_or(x); let (lo, hi) = (g("min", 0.0), g("max", 100.0)); Some(Content::Range((g("value", (lo + hi) / 2.0) - lo) / (hi - lo).max(1e-6))) }
                t @ ("submit" | "reset" | "button") => Some(Content::Text { text: d.attr(n, "value").unwrap_or(match t { "submit" => "Submit", "reset" => "Reset", _ => "" }).into(), dim: false, multiline: false, center: true }),
                "file" => Some(Content::Text { text: "Choose File  No file chosen".into(), dim: false, multiline: false, center: false }),
                "color" => None,
                t => Some(match d.attr(n, "value").filter(|v| !v.is_empty()) {
                    Some(v) => Content::Text { text: if t == "password" { "\u{2022}".repeat(v.chars().count()) } else { v.into() }, dim: false, multiline: false, center: false },
                    None => Content::Text { text: val("placeholder"), dim: true, multiline: false, center: false },
                }),
            },
            "textarea" => { let t = d.text_content(n); let dim = t.is_empty(); Some(Content::Text { text: if dim { val("placeholder") } else { t }, dim, multiline: true, center: false }) }
            "select" => {
                let mut o = d.descendants(n).filter(|&o| d.tag(o) == "option");
                let first = o.next();
                let sel = d.descendants(n).find(|&o| d.tag(o) == "option" && d.attr(o, "selected").is_some()).or(first);
                Some(Content::Arrow(sel.map(|o| d.text_content(o).split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()))
            }
            _ => None,
        };
        if let Some(c) = c { s.contents.insert(n, c); }
        if d.tag(n) == "a" && let Some(h) = d.attr(n, "href") {
            let u = resolve_url(&s.base_url, h);
            if u.starts_with("http") || u.starts_with("mailto:") {
                if b.fragments.is_empty() { s.links.push((b.rect, u)); } else { for f in &b.fragments { s.links.push((*f, u.clone())); } }
            }
        }
    }
    s.tree = tree;
    // the canvas is only painted when the page asks for it, so that screenshots can stay transparent
    if !s.tree.boxes.iter().any(|b| !b.anonymous && matches!(d.tag(b.node), "html" | "body") && b.style.background_color.a > 0.0) { s.tree.background = Color::TRANSPARENT; }
    s
}
fn image_url(d: &Document, n: NodeId) -> Option<&str> {
    d.attr(n, "src").filter(|s| !s.trim().is_empty()).or_else(|| d.attr(n, "srcset").and_then(srcset)).or_else(|| {
        let p = d.node(n).parent;
        if p == NIL || d.tag(p) != "picture" { return None; }
        d.children(p).find_map(|c| d.attr(c, "srcset").and_then(srcset))
    })
}
fn scene_urls(s: &Scene) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    for b in &s.tree.boxes {
        if let Some(Content::Image { url, .. }) = s.contents.get(&b.node) { v.push(url.clone()); }
        for l in b.style.background.iter().chain(&b.style.mask) { if let BgImage::Url(u) = &l.image { v.push(resolve_url(&s.base_url, u)); } }
    }
    v
}

/// Lays out with the natural sizes of loaded images. A width attribute and an aspect-ratio stand in for
/// them during layout and are taken away again before anything else can look at the document.
fn layout_with_images(view: &mut PageView, first: &Scene, imgs: &Images) -> Result<Scene> {
    let mut old: Vec<(NodeId, &str, Option<String>)> = vec![];
    for b in &first.tree.boxes {
        let Some(Content::Image { url, .. }) = first.contents.get(&b.node) else { continue };
        let (aw, ah) = (b.style.width == Length::Auto, b.style.height == Length::Auto);
        if !(aw || ah) || (b.node as usize) >= view.doc.nodes.len() || !view.doc.is_element(b.node) { continue; }
        let Some((w, h)) = imgs.get(url).map(|i| i.size()).filter(|(w, h)| *w > 0.0 && *h > 0.0) else { continue };
        // layout takes the natural size and ratio from both attributes; inline `auto` keeps them from acting as fixed sizes
        let num = |a: &str| view.doc.attr(b.node, a).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok()).filter(|v| *v > 0.0);
        let (nw, nh) = match (num("width").filter(|_| !aw), num("height").filter(|_| !ah)) { (Some(x), _) => (x, x * h / w), (None, Some(y)) => (y * w / h, y), _ => (w, h) };
        let mut st = String::new();
        if b.style.aspect_ratio.is_none() { let _ = write!(st, "aspect-ratio:{w}/{h};"); }
        if aw { st.push_str("width:auto;"); }
        if ah { st.push_str("height:auto;"); }
        st.push_str(tag_attr(view.doc, b.node, "style"));
        for (a, v) in [("width", nw.to_string()), ("height", nh.to_string()), ("style", st)] {
            old.push((b.node, a, view.doc.attr(b.node, a).map(str::to_string)));
            view.doc.set_attr(b.node, a, &v);
        }
    }
    let tree = run_layout(view);
    for (n, a, v) in old.into_iter().rev() { match v { Some(v) => view.doc.set_attr(n, a, &v), None => view.doc.remove_attr(n, a) } }
    Ok(build_scene(view, tree?))
}

fn run_layout(view: &PageView) -> Result<LayoutTree> { Ok(crate::layout::build(view).tree) }

pub(crate) struct Loaded { pub local: Option<NodeId>, pub scene: Scene, pub images: Images, pub viewport: Viewport, pub scroll: (f64, f64) }

/// Runs `f` on the page, or on a copy of it without the parts named in `strip`.
fn without<R>(v: &mut PageView, strip: &[String], node: Option<NodeId>, f: impl FnOnce(&mut PageView) -> R) -> R {
    if strip.is_empty() { return f(v); }
    let mut doc = v.doc.clone();
    let root = node.filter(|&n| (n as usize) < doc.nodes.len()).unwrap_or(DOC);
    rl_dom::output::strip_in(&mut doc, root, strip);
    let css = strip.iter().any(|m| m == "css" || m == "ui");
    let stylesheets = v.stylesheets.iter().filter(|(n, _)| !css && doc.contains(DOC, *n)).cloned().collect();
    f(&mut PageView { doc: &mut doc, url: v.url.clone(), viewport: v.viewport, scroll: v.scroll, media: v.media, stylesheets })
}
pub(crate) async fn load(page: &Page, browser: &Browser, viewport: Option<(u32, u32)>, reader: bool, strip: Vec<String>, node: Option<NodeId>) -> Result<Loaded> {
    if reader {
        return page.with_view(move |v| without(v, &strip, None, |v| {
            let html = { let v: &PageView = v; let seen = Provider.veil(v, true).and_then(|w| rl_dom::output::unveil(v.doc, DOC, &w)); reader_html(seen.as_ref().unwrap_or(v.doc)) };
            let mut doc = rl_dom::parse_document(&html, false);
            let (w, h) = viewport.unwrap_or((v.viewport.width, v.viewport.height));
            let vp = Viewport { width: w, height: h, ..v.viewport };
            let style = doc.find_tag("style");
            let css: Arc<str> = doc.text_content(style).into();
            let view = PageView { doc: &mut doc, url: v.url.clone(), viewport: vp, scroll: (0.0, 0.0), media: v.media, stylesheets: vec![(style, css)] };
            let tree = run_layout(&view)?;
            Ok(Loaded { local: None, scene: build_scene(&view, tree), images: Images::default(), viewport: vp, scroll: (0.0, 0.0) })
        })).await?;
    }
    let owner = node.unwrap_or(DOC);
    let forms = page.fields(owner).await.unwrap_or_default();
    let size = move |v: &mut PageView| { let old = v.viewport; if let Some((w, h)) = viewport { v.viewport.width = w; v.viewport.height = h; } old };
    let (again, inner) = (strip.clone(), strip.clone());
    let (mut scene, vp, scroll, local) = page.with_node(owner, move |v, n| without(v, &strip, node.map(|_| n), |v| {
        let old = size(v);
        let tree = run_layout(v);
        let r = tree.map(|t| (build_scene(v, t), v.viewport, v.scroll, node.map(|_| n)));
        v.viewport = old;
        r
    })).await??;
    let mut urls = scene_urls(&scene);
    if page.skips_images().await? { urls.retain(|u| u.starts_with("data:")) }
    let mut images = images::fetch_all(page, urls).await;
    if !images.is_empty() {
        let first = scene;
        (scene, images) = page.with_node(owner, move |v, n| without(v, &again, node.map(|_| n), |v| {
            let old = size(v);
            let s = layout_with_images(v, &first, &images);
            v.viewport = old;
            s.map(|s| (s, images))
        })).await??;
    }
    let canvases = read_canvases(page, owner).await;
    let mut scene = if forms.is_empty() { scene } else { page.with_node(owner, move |v, _| { apply_forms(v.doc, &mut scene, &forms); scene }).await? };
    for (n, i) in canvases { let url = format!("canvas:{n}"); images.insert(url.clone(), Arc::new(i)); scene.contents.insert(n, Content::Image { url, alt: String::new() }); }
    for (n, c) in Box::pin(read_frames(page, browser, owner, &scene, inner)).await? { scene.contents.insert(n, c); }
    Ok(Loaded { local, scene, images, viewport: vp, scroll })
}
/// The child windows that the document of `owner` shows, each laid out at the size of its box.
async fn read_frames(page: &Page, browser: &Browser, owner: NodeId, s: &Scene, strip: Vec<String>) -> Result<Vec<(NodeId, Content)>> {
    let all = page.frames().await?; let mut out = vec![];
    let Some(me) = all.iter().find(|f| f.base == owner & 0xff00_0000) else { return Ok(out) };
    for f in all.iter().filter(|f| f.parent == Some(me.id)) {
        let Some(n) = f.node else { continue }; let Some(b) = s.tree.by_node.get(&n).map(|i| &s.tree.boxes[*i]) else { continue };
        let (w, h) = (b.content[2], b.content[3]); if w < 1.0 || h < 1.0 || b.style.visibility != Visibility::Visible { continue; }
        // a frame that goes away meanwhile leaves its box empty
        let Ok(l) = load(page, browser, Some((w.round() as u32, h.round() as u32)), false, strip.clone(), Some(f.base)).await else { continue };
        let at = page.eval_for(f.base, "[scrollX,scrollY]").await.unwrap_or_default(); let at = |i: usize| at[i].as_f64().unwrap_or(0.0) as f32;
        out.push((n, Content::Page { scene: Arc::new(l.scene), images: Arc::new(l.images), scroll: (at(0), at(1)) }));
    }
    Ok(out)
}

pub async fn screenshot(page: &Page, browser: &Browser, o: ScreenshotOptions) -> Result<Vec<u8>> {
    if let Some(s) = o.scale && !(s > 0.0 && s <= 10.0) { bail!("scale must be between 0 and 10"); }
    if let Some(c) = o.clip && !(c.width > 0.0 && c.height > 0.0 && c.x.is_finite() && c.y.is_finite()) { bail!("clip needs a positive width and height"); }
    let l = load(page, browser, None, o.reader_mode, o.strip.clone(), o.node).await?;
    let (vw, vh) = (l.viewport.width as f32, l.viewport.height as f32);
    let t = &l.scene.tree;
    let part = match l.local { Some(n) => Some(t.by_node.get(&n).map(|i| t.boxes[*i].rect).filter(|r| r[2] > 0.0 && r[3] > 0.0).ok_or_else(|| anyhow::anyhow!("the element is not visible, so there is nothing to draw"))?), None => None };
    let (x, y, w, h) = match (&o.clip, o.full_page || o.reader_mode) {
        _ if part.is_some() => part.unwrap_or_default().into(),
        (Some(c), _) => (c.x, c.y, c.width, c.height),
        (None, true) => (0.0, 0.0, t.width.max(vw), t.height.max(vh)),
        _ => (l.scroll.0 as f32, l.scroll.1 as f32, vw, vh),
    };
    let jpeg = o.format != ImageFormat::Png;
    let a = PaintArea { x, y, w: w.ceil(), h: h.ceil(), scale: o.scale.unwrap_or(l.viewport.device_scale_factor).max(0.01), base: (jpeg || !o.omit_background).then_some(Color::WHITE), backgrounds: true };
    images::blocking(move || { let pm = paint(&l.scene, &l.images, a)?; encode(pm, o.format) }).await?
}

/// Encodes a finished pixmap.
pub fn encode(pm: tiny_skia::Pixmap, f: ImageFormat) -> Result<Vec<u8>> {
    let (w, h) = (pm.width(), pm.height());
    match f {
        ImageFormat::Png => {
            use image::ImageEncoder;
            let mut out = vec![];
            let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Adaptive);
            if pm.data().chunks_exact(4).all(|p| p[3] == 255) { enc.write_image(&rgb(&pm), w, h, image::ExtendedColorType::Rgb8)?; }
            else { enc.write_image(&pm.take_demultiplied(), w, h, image::ExtendedColorType::Rgba8)?; }
            Ok(out)
        }
        ImageFormat::Jpeg { quality } => jpeg(&rgb(&pm), w, h, quality),
    }
}
pub(crate) fn rgb(pm: &tiny_skia::Pixmap) -> Vec<u8> { pm.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect() }
pub(crate) fn jpeg(rgb: &[u8], w: u32, h: u32, q: u8) -> Result<Vec<u8>> {
    if w > 65_535 || h > 65_535 { bail!("JPEG images cannot be larger than 65535 pixels"); }
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q.clamp(1, 100)).encode(rgb, w, h, image::ExtendedColorType::Rgb8)?;
    Ok(out)
}

const READER_CSS: &str = "body{margin:40px auto;max-width:720px;padding:0 24px;font:18px/1.6 Georgia,serif;color:#222;background:#fff}\
h1,h2,h3,h4,h5,h6{font-family:sans-serif;line-height:1.25;margin:1.2em 0 .5em}h1{font-size:32px}h2{font-size:26px}h3{font-size:21px}h4,h5,h6{font-size:18px}\
p,ul,ol,pre,blockquote,table,dl{margin:0 0 1em}ul,ol{padding-left:28px}a{color:#0b57d0;text-decoration:underline}\
pre,code{font-family:monospace;font-size:15px}pre{background:#f4f4f4;padding:12px;white-space:pre-wrap}blockquote{border-left:3px solid #ccc;padding-left:16px;color:#555}\
table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:4px 8px;text-align:left}";
/// The readable part of a page as plain HTML: headings, paragraphs, lists, tables, code and links.
pub fn reader_html(d: &Document) -> String {
    let root = ["main", "article", "body"].iter().map(|t| {
        let len = |n: NodeId| d.text_content(n).split_whitespace().map(str::len).sum::<usize>();
        d.descendants(DOC).filter(|&n| d.tag(n) == *t).max_by_key(|&n| len(n)).filter(|&n| *t == "body" || len(n) > 200).unwrap_or(NIL)
    }).find(|&n| n != NIL);
    let mut out = format!("<!DOCTYPE html><html><head><style>{READER_CSS}</style></head><body>");
    if let Some(r) = root {
        if !d.descendants(r).any(|n| d.tag(n) == "h1") && !d.title().is_empty() { out.push_str("<h1>"); esc(&d.title(), &mut out); out.push_str("</h1>"); }
        reader_node(d, r, true, &mut out, 0);
    }
    out.push_str("</body></html>");
    out
}
fn reader_node(d: &Document, n: NodeId, root: bool, out: &mut String, depth: u32) {
    if depth > 400 { return; }
    match &d.node(n).data {
        NodeData::Text(t) => return esc(t, out),
        NodeData::Element { .. } => {}
        _ => return,
    }
    let t = d.tag(n);
    if !root && (d.attr(n, "hidden").is_some() || d.attr(n, "aria-hidden") == Some("true") || tag_attr(d, n, "style").replace(' ', "").contains("display:none")
        || matches!(t, "script" | "style" | "noscript" | "template" | "nav" | "footer" | "aside" | "form" | "button" | "input" | "select" | "textarea" | "svg" | "canvas" | "video" | "audio" | "iframe" | "object" | "head" | "dialog")) { return; }
    let keep = matches!(t, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "ul" | "ol" | "li" | "dl" | "dt" | "dd" | "pre" | "code" | "blockquote" | "table" | "thead" | "tbody" | "tr" | "td" | "th" | "a" | "em" | "strong" | "b" | "i" | "br" | "hr" | "sub" | "sup");
    let name = if keep { t } else if matches!(t, "div" | "section" | "article" | "main" | "header" | "figure" | "figcaption" | "body" | "address" | "details" | "summary") { "div" } else { "" };
    if !name.is_empty() {
        let _ = write!(out, "<{name}");
        if t == "a" && let Some(h) = d.attr(n, "href") { out.push_str(" href=\""); esc(h, out); out.push('"'); }
        out.push('>');
    }
    if matches!(t, "br" | "hr") { return; }
    for c in d.children(n) { reader_node(d, c, false, out, depth + 1); }
    if !name.is_empty() { let _ = write!(out, "</{name}>"); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(html: &str, w: u32, f: impl FnOnce(&mut PageView)) {
        let mut doc = rl_dom::parse_document(html, false);
        let sheets = doc.descendants(DOC).filter(|&n| doc.tag(n) == "style").map(|n| (n, Arc::from(doc.text_content(n)))).collect();
        f(&mut PageView { doc: &mut doc, url: "https://example.com/a/".into(), viewport: Viewport { width: w, ..Default::default() }, scroll: (0.0, 0.0), media: Default::default(), stylesheets: sheets });
    }
    fn full(s: &Scene, i: &Images, scale: f32) -> tiny_skia::Pixmap {
        paint(s, i, PaintArea { x: 0.0, y: 0.0, w: s.tree.width.max(1.0), h: s.tree.height.max(1.0), scale, base: Some(Color::WHITE), backgrounds: true }).unwrap()
    }
    /// RL_HTML=file RL_OUT=dir cargo test -p rl-layout render_file -- --nocapture
    #[test]
    fn render_file() {
        let (Ok(html), Ok(out)) = (std::env::var("RL_HTML"), std::env::var("RL_OUT")) else { return };
        let html = std::fs::read_to_string(html).unwrap();
        view(&html, 1000, |v| {
            let t = std::time::Instant::now();
            let first = build_scene(v, run_layout(v).unwrap());
            let images: Images = scene_urls(&first).into_iter().filter_map(|u| { let d = images::data_url(&u)?; Some((u, Arc::new(images::decode(&d)?))) }).collect();
            let s = layout_with_images(v, &first, &images).unwrap();
            let t1 = t.elapsed();
            let pm = full(&s, &images, 1.0);
            println!("layout {t1:?} total {:?} boxes {}", t.elapsed(), s.tree.boxes.len());
            std::fs::write(format!("{out}/page.png"), encode(pm, ImageFormat::Png).unwrap()).unwrap();
            std::fs::write(format!("{out}/page.pdf"), crate::pdf::render(&s, &images, &crate::PdfOptions { print_background: true, ..Default::default() }).unwrap()).unwrap();
        });
        view(&reader_html(&rl_dom::parse_document(&html, false)), 1000, |v| {
            let s = build_scene(v, run_layout(v).unwrap());
            std::fs::write(format!("{out}/reader.png"), encode(full(&s, &Images::default(), 1.0), ImageFormat::Png).unwrap()).unwrap();
        });
    }
    #[test]
    fn full_page_width_respects_scroll_containers() {
        for overflow in ["hidden", "clip", "auto", "scroll", "visible"] {
            let html = format!("<body style='margin:0'><div style='width:180px;overflow-x:{overflow}'><div style='width:3000px'>wide</div></div>");
            view(&html, 800, |v| {
                assert_eq!(build(v).width, if overflow == "visible" { 3000.0 } else { 800.0 }, "{overflow}");
            });
        }
        view("<aside style='position:fixed;left:2400px;width:500px'>menu</aside>", 800, |v| assert_eq!(build(v).width, 800.0));
    }
    #[test]
    fn reader_keeps_text_only() {
        let d = rl_dom::parse_document("<title>T</title><body><nav>menu</nav><p onclick=x>Hi <a href='/x'>there</a><script>bad()</script></p><img src=x><div hidden>no</div>", false);
        let h = reader_html(&d);
        assert!(h.contains("<h1>T</h1>") && h.contains("<p>Hi <a href=\"/x\">there</a></p>"), "{h}");
        assert!(!h.contains("menu") && !h.contains("bad") && !h.contains("onclick") && !h.contains("img") && !h.contains(">no<"), "{h}");
    }
    #[test]
    fn inline_svg_with_shared_symbols() {
        let d = rl_dom::parse_document("<svg style='display:none'><symbol id=s viewBox='0 0 1 1'><path d='M0 0h1v1H0z'/></symbol></svg><svg id=b viewBox='0 0 1 1'><use href='#s'/></svg>", false);
        let n = d.descendants(DOC).find(|&n| d.attr(n, "id") == Some("b")).unwrap();
        let st = ComputedStyle { color: Color { r: 255, g: 0, b: 0, a: 1.0 }, ..Default::default() };
        let b = LayoutBox { node: n, anonymous: false, rect: [0.0; 4], content: [0.0, 0.0, 8.0, 8.0], border: [0.0; 4], style: Arc::new(st), text: vec![], z: 0, stacking: false, clip: None, replaced: true, fragments: vec![], children: vec![] };
        let x = svg_xml(&d, n, &b);
        let p = images::decode_svg(x.as_bytes()).expect(&x).at_size(8, 8).unwrap();
        assert_eq!(p.pixel(4, 4).unwrap().alpha(), 255, "{x}");
    }
    #[test]
    fn natural_image_sizes() {
        let img = |a: &str| format!("<img {a} src=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='200' height='100'/%3E\">");
        for (a, w, h) in [("", 200.0, 100.0), ("style='width:80px'", 80.0, 40.0), ("width=50", 50.0, 25.0), ("height=50", 100.0, 50.0), ("width=30 height=30", 30.0, 30.0), ("style='height:20px'", 40.0, 20.0), ("style='max-width:100px'", 100.0, 50.0)] {
            view(&img(a), 1000, |v| {
                let before = v.doc.attrs(v.doc.find_tag("img")).len();
                let first = build_scene(v, run_layout(v).unwrap());
                let images: Images = scene_urls(&first).into_iter().map(|u| { let i = images::decode(&images::data_url(&u).unwrap()).unwrap(); (u, Arc::new(i)) }).collect();
                let s = layout_with_images(v, &first, &images).unwrap();
                let r = s.tree.boxes.iter().find(|b| b.replaced).unwrap().rect;
                assert!((r[2] - w).abs() < 0.5 && (r[3] - h).abs() < 0.5, "{a}: {r:?}");
                assert_eq!(v.doc.attrs(v.doc.find_tag("img")).len(), before);
            });
        }
    }
    #[test]
    fn encodes() {
        let mut p = tiny_skia::Pixmap::new(3, 2).unwrap();
        assert_eq!(&encode(p.clone(), ImageFormat::Png).unwrap()[..4], b"\x89PNG");
        p.fill(tiny_skia::Color::WHITE);
        let j = encode(p, ImageFormat::Jpeg { quality: 80 }).unwrap();
        assert_eq!(images::decode(&j).unwrap().size(), (3.0, 2.0));
    }
}
