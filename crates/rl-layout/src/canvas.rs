//! Canvas 2D: runs the drawing commands collected by page JS (`12-html.js`) on the pixels of a canvas.
//! A command is a JSON object: `o` = path | img | clear, `p` = path in canvas pixels as a flat list
//! (0 x y = move, 1 x y = line, 2 = quadratic, 3 = cubic, 4 = close), `m` = matrix, `c` = colour [r,g,b,a],
//! `g` = gradient, `i` = image number, `a` = alpha, `b` = composite mode, `k` = clip paths, `w` = line width.
use crate::text::{self, TextStyle};
use cosmic_text::Command;
use serde_json::Value;
use std::sync::Arc;
use tiny_skia::*;

fn f(v: &Value) -> f32 { v.as_f64().unwrap_or(0.0) as f32 }
fn nums(v: &Value) -> Vec<f32> { v.as_array().map(|a| a.iter().map(f).collect()).unwrap_or_default() }
fn matrix(v: &Value) -> Transform { let m = nums(v); if m.len() == 6 { Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]) } else { Transform::identity() } }
fn color(c: &[f32]) -> Color { let g = |i: usize| (c.get(i).copied().unwrap_or(0.0) / 255.0).clamp(0.0, 1.0); Color::from_rgba(g(0), g(1), g(2), c.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0)).unwrap_or(Color::BLACK) }
fn path(v: &Value) -> Option<Path> {
    let p = nums(v); let mut b = PathBuilder::new(); let mut i = 0;
    while i < p.len() {
        let n = [2, 2, 4, 6, 0][(p[i] as usize).min(4)]; let Some(a) = p.get(i + 1..i + 1 + n) else { break };
        match p[i] as u32 { 0 => b.move_to(a[0], a[1]), 1 => b.line_to(a[0], a[1]), 2 => b.quad_to(a[0], a[1], a[2], a[3]), 3 => b.cubic_to(a[0], a[1], a[2], a[3], a[4], a[5]), _ => b.close() }
        i += n + 1;
    }
    b.finish()
}
fn blend(s: &str) -> BlendMode {
    use BlendMode::*;
    match s { "source-in" => SourceIn, "source-out" => SourceOut, "source-atop" => SourceAtop, "destination-over" => DestinationOver, "destination-in" => DestinationIn, "destination-out" => DestinationOut, "destination-atop" => DestinationAtop,
        "lighter" => Plus, "copy" => Source, "xor" => Xor, "multiply" => Multiply, "screen" => Screen, "overlay" => Overlay, "darken" => Darken, "lighten" => Lighten, "color-dodge" => ColorDodge, "color-burn" => ColorBurn, "hard-light" => HardLight,
        "soft-light" => SoftLight, "difference" => Difference, "exclusion" => Exclusion, "hue" => Hue, "saturation" => Saturation, "color" => BlendMode::Color, "luminosity" => Luminosity, _ => SourceOver }
}
fn load(px: &[u8], w: u32, h: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(w, h)?; if px.len() != pm.data().len() { return None; }
    for (o, s) in pm.data_mut().chunks_exact_mut(4).zip(px.chunks_exact(4)) { if s[3] == 255 { o.copy_from_slice(s) } else if s[3] > 0 { let a = s[3] as u32; for k in 0..3 { o[k] = ((s[k] as u32 * a + 127) / 255) as u8 } o[3] = s[3] } }
    Some(pm)
}
fn store(pm: &Pixmap, px: &mut [u8]) {
    for (o, s) in px.chunks_exact_mut(4).zip(pm.data().chunks_exact(4)) { if s[3] == 255 { o.copy_from_slice(s) } else if s[3] == 0 { o.fill(0) } else { let a = s[3] as u32; for k in 0..3 { o[k] = ((s[k] as u32 * 255 + a / 2) / a).min(255) as u8 } o[3] = s[3] } }
}

/// CSS `font` shorthand
fn font(s: &str) -> TextStyle {
    let mut t = TextStyle { size: 10.0, family: Arc::from(vec!["sans-serif".to_string()]), ..Default::default() }; let mut rest = s.trim();
    while let Some((w, r)) = rest.split_once(char::is_whitespace) {
        let l = w.to_ascii_lowercase(); let size = l.split('/').next().unwrap_or(""); let n = size.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(size.len());
        match l.as_str() { "bold" | "bolder" => t.weight = 700, "lighter" => t.weight = 300, "italic" | "oblique" => t.italic = true,
            _ if n > 0 && n < size.len() => { t.size = size[..n].parse().unwrap_or(10.0) * match &size[n..] { "pt" => 4.0 / 3.0, "em" | "rem" => 16.0, "%" => 0.16, _ => 1.0 };
                let r = r.trim_start(); let r = if let Some(x) = r.strip_prefix('/') { x.trim_start().split_once(char::is_whitespace).map_or("", |x| x.1) } else { r };
                t.family = r.split(',').map(|x| x.trim().trim_matches(['"', '\'']).to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>().into(); return t }
            _ => if let Ok(w) = l.parse() { t.weight = w } }
        rest = r.trim_start();
    }
    t
}
pub fn measure(css: &str, s: &str) -> [f32; 3] { let st = font(css); let m = text::metrics(&st); [text::measure(s, &st), m.ascent, m.descent] }

/// Outline of a line of text at its anchor, in user space.
fn text_path(c: &Value) -> Option<Path> {
    let st = font(c["f"].as_str().unwrap_or("")); let s = c["t"].as_str()?; let sh = text::shape(s, &st); let m = text::metrics(&st);
    let max = c["x"].as_f64().map_or(f32::INFINITY, |v| v as f32); if max <= 0.0 { return None; } let k = if sh.width > max { max / sh.width } else { 1.0 };
    let x = f(&c["at"][0]) - k * match c["l"].as_str().unwrap_or("") { "center" => sh.width / 2.0, "right" | "end" => sh.width, _ => 0.0 };
    let y = f(&c["at"][1]) + match c["v"].as_str().unwrap_or("") { "top" => m.ascent, "hanging" => m.ascent * 0.8, "middle" => (m.ascent - m.descent) / 2.0, "bottom" | "ideographic" => -m.descent, _ => 0.0 };
    let mut b = PathBuilder::new(); let mut fonts = text::fonts(); let fonts = &mut *fonts;
    for g in &sh.glyphs {
        let key = g.physical((0.0, 0.0), 1.0).cache_key; let (gx, gy) = (g.x + g.font_size * g.x_offset, g.y - g.font_size * g.y_offset);
        let Some(cmds) = fonts.swash.get_outline_commands(&mut fonts.system, key) else { continue }; let (px, py) = (|v: f32| x + k * (gx + v), |v: f32| y + gy - v);
        for c in cmds { match c { Command::MoveTo(p) => b.move_to(px(p.x), py(p.y)), Command::LineTo(p) => b.line_to(px(p.x), py(p.y)), Command::QuadTo(a, p) => b.quad_to(px(a.x), py(a.y), px(p.x), py(p.y)), Command::CurveTo(a, d, p) => b.cubic_to(px(a.x), py(a.y), px(d.x), py(d.y), px(p.x), py(p.y)), Command::Close => b.close() } }
    }
    b.finish()
}

pub fn draw(w: u32, h: u32, px: &mut [u8], cmds: &str, images: &[Vec<u8>]) -> Result<(), String> {
    let list: Vec<Value> = serde_json::from_str(cmds).map_err(|e| e.to_string())?;
    let mut pm = load(px, w, h).ok_or("the canvas is too large")?;
    let mut masks: (Value, Option<Mask>) = (Value::Null, None); let mut imgs: Vec<Option<Pixmap>> = vec![None; images.len()];
    for c in &list {
        if masks.0 != c["k"] { masks = (c["k"].clone(), c["k"].as_array().map(|l| { let mut m = Mask::new(w, h).unwrap(); for (i, k) in l.iter().enumerate() { let r = if k["e"] == true { FillRule::EvenOdd } else { FillRule::Winding }; match path(&k["p"]) { Some(p) if i == 0 => m.fill_path(&p, r, true, Transform::identity()), Some(p) => m.intersect_path(&p, r, true, Transform::identity()), None => m.clear() } } m })) }
        let mask = masks.1.as_ref(); let m = matrix(&c["m"]); let alpha = c["a"].as_f64().unwrap_or(1.0) as f32;
        if let Some(i) = c["i"].as_u64().map(|i| i as usize) { if let (Some(None), Some(d)) = (imgs.get(i), images.get(i)) { imgs[i] = load(d, f(&c["iw"]) as u32, f(&c["ih"]) as u32) } }
        let img = c["i"].as_u64().and_then(|i| imgs.get(i as usize)).and_then(|p| p.as_ref());
        // gradients and patterns live in user space; the path is already in canvas pixels
        let shader = if let Some(p) = img {
            let (s, d) = (nums(&c["s"]), nums(&c["d"])); let ts = if s.len() == 4 && d.len() == 4 { m.pre_translate(d[0], d[1]).pre_scale(d[2] / s[2], d[3] / s[3]).pre_translate(-s[0], -s[1]) } else { m };
            Pattern::new(p.as_ref(), if d.is_empty() { SpreadMode::Repeat } else { SpreadMode::Pad }, if c["q"] == false { FilterQuality::Nearest } else { FilterQuality::Bilinear }, alpha.clamp(0.0, 1.0), ts)
        } else if c["i"].is_u64() { continue } else if let Some(g) = c["g"].as_array() {
            let l = nums(&g[0]); let mut st: Vec<Vec<f32>> = g[1].as_array().map(|a| a.iter().map(nums).collect()).unwrap_or_default(); if st.is_empty() { continue } st.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let last = color(&st[st.len() - 1][1..]); let st = st.iter().map(|s| { let mut c = color(&s[1..]); c.apply_opacity(alpha.clamp(0.0, 1.0)); GradientStop::new(s[0], c) }).collect();
            let sh = if l.len() == 4 { LinearGradient::new(Point::from_xy(l[0], l[1]), Point::from_xy(l[2], l[3]), st, SpreadMode::Pad, m) } else if l.len() == 6 { RadialGradient::new(Point::from_xy(l[0], l[1]), l[2], Point::from_xy(l[3], l[4]), l[5], st, SpreadMode::Pad, m) } else { None };
            sh.unwrap_or(Shader::SolidColor(last))
        } else { let mut k = color(&nums(&c["c"])); k.apply_opacity(alpha.clamp(0.0, 1.0)); Shader::SolidColor(k) };
        let clear = c["o"] == "clear"; let mode = if clear { BlendMode::Clear } else { blend(c["b"].as_str().unwrap_or("")) };
        let Some(inv) = m.invert() else { continue };
        let (shape, dev) = match c["t"].as_str() { Some(_) => match text_path(c) { Some(p) => (p, m), None => continue }, None => match path(&c["p"]) { Some(p) => (p, Transform::identity()), None => continue } };
        // lines are widened in user space, so a skewed matrix gives skewed lines
        let shape = if let Some(lw) = c["w"].as_f64() {
            let d = nums(&c["ld"]); let s = Stroke { width: lw as f32, miter_limit: c["ml"].as_f64().unwrap_or(10.0) as f32, line_cap: match c["lc"].as_str() { Some("round") => LineCap::Round, Some("square") => LineCap::Square, _ => LineCap::Butt }, line_join: match c["lj"].as_str() { Some("round") => LineJoin::Round, Some("bevel") => LineJoin::Bevel, _ => LineJoin::Miter }, dash: None };
            let user = if c["t"].is_string() { Some(shape) } else { shape.transform(inv) }; let Some(mut p) = user else { continue }; let scale = PathStroker::compute_resolution_scale(&m);
            if d.len() > 1 { if let Some(q) = StrokeDash::new(d, f(&c["do"])).and_then(|d| p.dash(&d, scale)) { p = q } } let Some(p) = p.stroke(&s, scale).and_then(|p| p.transform(m)) else { continue }; p
        } else { match shape.transform(dev) { Some(p) => p, None => continue } };
        let rule = if c["e"] == true { FillRule::EvenOdd } else { FillRule::Winding };
        if let Some(sh) = c["sh"].as_array() {
            // [r,g,b,a] , blur, dx, dy
            if let Some(mut l) = Pixmap::new(w, h) {
                let mut k = color(&nums(&sh[0])); k.apply_opacity(alpha.clamp(0.0, 1.0)); l.fill_path(&shape, &Paint { shader: Shader::SolidColor(k), anti_alias: true, ..Default::default() }, rule, Transform::from_translate(f(&sh[2]), f(&sh[3])), None);
                crate::paint::blur_pixmap(&mut l, f(&sh[1]) / 2.0); pm.draw_pixmap(0, 0, l.as_ref(), &PixmapPaint::default(), Transform::identity(), mask);
            }
        }
        pm.fill_path(&shape, &Paint { shader, blend_mode: mode, anti_alias: true, ..Default::default() }, rule, Transform::identity(), mask);
    }
    store(&pm, px); Ok(())
}

/// Straight RGBA pixels of an encoded image.
pub fn decode(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let i = crate::images::decode(data)?; let (w, h) = i.size(); let p = i.at_size(w.ceil() as u32, h.ceil() as u32)?;
    let mut o = vec![0; p.data().len()]; store(&p, &mut o); Some((p.width(), p.height(), o))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(cmds: &str) -> impl Fn(u32, u32) -> [u8; 4] { let mut px = vec![0; 40 * 40 * 4]; draw(40, 40, &mut px, cmds, &[]).unwrap(); move |x, y| { let i = ((y * 40 + x) * 4) as usize; px[i..i + 4].try_into().unwrap() } }
    #[test]
    fn fills_with_alpha_and_clip() {
        let p = run(r#"[{"p":[0,0,0,1,40,0,1,40,40,1,0,40,4],"c":[255,0,0,0.5],"k":[{"p":[0,0,0,1,20,0,1,20,40,1,0,40,4]}]}]"#);
        assert_eq!(p(30, 10), [0; 4]); let c = p(10, 10); assert!(c[0] > 250 && (126..=129).contains(&c[3]), "{c:?}");
    }
    #[test]
    fn strokes_in_user_space() {
        let p = run(r#"[{"p":[0,0,20,1,40,20],"c":[0,0,255,1],"w":2,"m":[1,0,0,5,0,0]}]"#);
        assert_eq!(p(20, 24), [0, 0, 255, 255]); assert_eq!(p(20, 27), [0; 4]);
    }
    #[test]
    fn reads_fonts() {
        let t = font("italic bold 12pt/1.5 \"Open Sans\", Arial"); assert!(t.italic && t.weight == 700 && t.size == 16.0); assert_eq!(&*t.family, ["Open Sans".to_string(), "Arial".into()]);
        assert!(measure("20px Arial", "Hello")[0] > 40.0);
    }
}
