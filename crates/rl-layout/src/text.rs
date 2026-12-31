//! Fonts and text shaping. One FontSystem for the whole process behind a lock; shaped runs are cached.
//! Layout measures with `measure`/`metrics`; paint draws the same `Shaped` runs.
use cosmic_text::{fontdb, Attrs, Buffer, Fallback, Family, FontSystem, LayoutGlyph, Metrics, PlatformFallback, Shaping, Style, SwashCache, Weight, Wrap};
use rustc_hash::FxHashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// What a run of text looks like. `TextStyle::of(&computed_style)` makes one.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub family: Arc<[String]>,
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
    pub letter_spacing: f32,
    pub word_spacing: f32,
}
impl Default for TextStyle {
    fn default() -> Self { Self::of(&crate::ComputedStyle::default()) }
}

impl TextStyle {
    pub fn of(s: &crate::ComputedStyle) -> Self {
        Self { family: s.font_family.clone(), size: s.font_size, weight: s.font_weight, italic: s.font_style != crate::FontStyle::Normal,
            letter_spacing: s.letter_spacing, word_spacing: s.word_spacing }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics { pub ascent: f32, pub descent: f32 }

#[derive(Debug)]
pub struct Shaped {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    /// Glyph x positions start at 0; y is relative to the baseline.
    pub glyphs: Vec<LayoutGlyph>,
}

type Key = (Arc<[String]>, u32, u16, bool, u32, u32);
fn key(s: &TextStyle) -> Key { (s.family.clone(), s.size.to_bits(), s.weight, s.italic, s.letter_spacing.to_bits(), s.word_spacing.to_bits()) }

pub struct Fonts {
    pub system: FontSystem,
    pub swash: SwashCache,
    names: FxHashMap<String, String>, // lower-case -> real family name
    resolved: FxHashMap<Arc<[String]>, String>,
    shaped: FxHashMap<Key, FxHashMap<Box<str>, Arc<Shaped>>>,
    shaped_len: usize,
    metrics: FxHashMap<Key, FontMetrics>,
}

static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();
static EXTRA: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Adds a folder with fonts or one font file (`--font-dir`). Works before and after the first use.
pub fn add_fonts(path: impl Into<PathBuf>) -> std::io::Result<()> {
    let path = path.into();
    if path.is_dir() { std::fs::read_dir(&path)?; } else { std::fs::File::open(&path)?; }
    if !has_font(&path) { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "there is no font in it")) }
    EXTRA.lock().unwrap_or_else(|e| e.into_inner()).push(path);
    if let Some(f) = FONTS.get() { *lock(f) = Fonts::new(); }
    Ok(())
}
/// The families of the extra fonts are asked first for letters the wanted font lacks.
struct ExtraFirst(Vec<&'static str>);
impl Fallback for ExtraFirst {
    fn common_fallback(&self) -> &[&'static str] { &self.0 }
    fn forbidden_fallback(&self) -> &[&'static str] { PlatformFallback.forbidden_fallback() }
    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] { PlatformFallback.script_fallback(script, locale) }
}
fn has_font(path: &std::path::Path) -> bool {
    let mut db = cosmic_text::fontdb::Database::new();
    if path.is_dir() { db.load_fonts_dir(path) } else { let _ = db.load_font_file(path); }
    db.len() > 0
}
/// A font of 1 KB where every letter is an empty box, made for this program. Small servers have no fonts at all, and
/// without one there is no layout: no clicks, no positions, no pictures.
fn only_boxes(system: FontSystem) -> FontSystem {
    let (locale, mut db) = system.into_locale_and_db();
    db.load_font_data(include_bytes!("boxes.ttf").to_vec());
    FontSystem::new_with_locale_and_db(locale, db)
}
fn font_system() -> FontSystem {
    let system = FontSystem::new();
    let extra = EXTRA.lock().unwrap_or_else(|e| e.into_inner());
    if extra.is_empty() {
        if system.db().len() > 0 { return system; }
        eprintln!("rlight: there are no fonts on this computer. Pages work, but text in pictures and PDF files is drawn as boxes: install a font or use --font-dir");
        return only_boxes(system);
    }
    let (locale, mut db) = system.into_locale_and_db();
    let known = db.len();
    for p in extra.iter() { if p.is_dir() { db.load_fonts_dir(p) } else { let _ = db.load_font_file(p); } }
    let mut names: Vec<&'static str> = vec![];
    for (n, _) in db.faces().skip(known).flat_map(|f| f.families.first()) { if !names.contains(&n.as_str()) { names.push(n.clone().leak()) } }
    names.extend(PlatformFallback.common_fallback());
    FontSystem::new_with_locale_and_db_and_fallback(locale, db, ExtraFirst(names))
}

fn lock(m: &Mutex<Fonts>) -> MutexGuard<'_, Fonts> { m.lock().unwrap_or_else(|e| e.into_inner()) }
/// Did anybody need a font so far?
pub fn fonts_loaded() -> bool { FONTS.get().is_some() }
pub fn fonts() -> MutexGuard<'static, Fonts> {
    lock(FONTS.get_or_init(|| Mutex::new(Fonts::new())))
}

const SANS: &[&str] = &["Arial", "Helvetica Neue", "Helvetica", "Liberation Sans", "DejaVu Sans", "Noto Sans", "Open Sans", "Segoe UI"];
const SERIF: &[&str] = &["Times New Roman", "Times", "Liberation Serif", "DejaVu Serif", "Noto Serif", "Georgia"];
const MONO: &[&str] = &["Courier New", "Menlo", "Liberation Mono", "DejaVu Sans Mono", "Noto Sans Mono", "Consolas"];
const UI: &[&str] = &["Helvetica Neue", "Segoe UI", "Ubuntu", "Cantarell", "Roboto", "Arial", "DejaVu Sans"];

impl Fonts {
    fn new() -> Self { Self::of(font_system()) }
    fn of(system: FontSystem) -> Self {
        let mut f = Fonts { system, swash: SwashCache::new(), names: Default::default(), resolved: Default::default(),
            shaped: Default::default(), shaped_len: 0, metrics: Default::default() };
        f.set_up();
        f
    }
    fn set_up(&mut self) {
        self.names = self.system.db().faces().flat_map(|f| f.families.iter().map(|(n, _)| (n.to_lowercase(), n.clone()))).collect();
        for (list, set) in [(SANS, 0), (SERIF, 1), (MONO, 2)] {
            if let Some(n) = list.iter().find_map(|n| self.names.get(&n.to_lowercase())).cloned() {
                let db = self.system.db_mut();
                match set { 0 => db.set_sans_serif_family(n), 1 => db.set_serif_family(n), _ => db.set_monospace_family(n) }
            }
        }
    }
    /// First installed family of a CSS font-family list.
    pub fn resolve(&mut self, list: &Arc<[String]>) -> String {
        if let Some(r) = self.resolved.get(list) { return r.clone(); }
        let mut found = None;
        for part in list.iter().flat_map(|l| l.split(',')) {
            let n = part.trim().trim_matches(|c| c == '"' || c == '\'').to_lowercase();
            let group: &[&str] = match n.as_str() {
                "sans-serif" | "ui-sans-serif" | "arial" | "helvetica" => SANS,
                "serif" | "ui-serif" | "times" | "times new roman" => SERIF,
                "monospace" | "ui-monospace" | "courier" | "courier new" => MONO,
                "system-ui" | "-apple-system" | "blinkmacsystemfont" | "ui-rounded" => UI,
                _ => { if let Some(r) = self.names.get(&n) { found = Some(r.clone()); break; } continue; }
            };
            found = self.names.get(&n).or_else(|| group.iter().find_map(|g| self.names.get(&g.to_lowercase()))).cloned();
            if found.is_some() { break; }
        }
        let r = found.or_else(|| SERIF.iter().chain(SANS).find_map(|g| self.names.get(&g.to_lowercase())).cloned())
            .or_else(|| self.names.values().next().cloned()).unwrap_or_default();
        if self.resolved.len() > 4096 { self.resolved.clear(); }
        self.resolved.insert(list.clone(), r.clone());
        r
    }
    fn shape_raw(&mut self, text: &str, st: &TextStyle) -> Shaped {
        let size = st.size.clamp(0.1, 2000.0);
        let family = self.resolve(&st.family);
        let mut attrs = Attrs::new().family(Family::Name(&family)).weight(Weight(st.weight.clamp(1, 1000)))
            .style(if st.italic { Style::Italic } else { Style::Normal });
        if st.letter_spacing != 0.0 { attrs = attrs.letter_spacing(st.letter_spacing / size); }
        let clean;
        let text = if text.contains(['\n', '\r', '\u{2028}', '\u{2029}', '\u{85}']) { clean = text.replace(['\n', '\r', '\u{2028}', '\u{2029}', '\u{85}'], " "); &clean } else { text };
        let mut b = Buffer::new_empty(Metrics::new(size, size * 1.2));
        b.set_wrap(Wrap::None);
        b.set_size(None, None);
        b.set_text(text, &attrs, Shaping::Advanced, Some(cosmic_text::Align::Left));
        match b.line_layout(&mut self.system, 0).and_then(|l| l.first()) {
            Some(l) => {
                let mut s = Shaped { width: l.w, ascent: l.max_ascent, descent: l.max_descent, glyphs: l.glyphs.clone() };
                if st.word_spacing != 0.0 {
                    let mut add = 0.0;
                    for g in &mut s.glyphs {
                        g.x += add;
                        if text.as_bytes().get(g.start) == Some(&b' ') { add += st.word_spacing; }
                    }
                    s.width += add;
                }
                s
            }
            None => Shaped { width: 0.0, ascent: size * 0.9, descent: size * 0.22, glyphs: vec![] },
        }
    }
    pub fn shape(&mut self, text: &str, st: &TextStyle) -> Arc<Shaped> {
        if st.size <= 0.0 || text.is_empty() { return Arc::new(Shaped { width: 0.0, ascent: 0.0, descent: 0.0, glyphs: vec![] }); }
        let k = key(st);
        if let Some(s) = self.shaped.get(&k).and_then(|m| m.get(text)) { return s.clone(); }
        let s = Arc::new(self.shape_raw(text, st));
        if self.shaped_len > 100_000 { self.shaped.clear(); self.shaped_len = 0; }
        if text.len() < 512 {
            self.shaped.entry(k).or_default().insert(text.into(), s.clone());
            self.shaped_len += 1;
        }
        s
    }
    pub fn metrics(&mut self, st: &TextStyle) -> FontMetrics {
        if st.size <= 0.0 { return FontMetrics { ascent: 0.0, descent: 0.0 }; }
        let k = key(st);
        if let Some(m) = self.metrics.get(&k) { return *m; }
        let s = self.shape_raw("x", st);
        let mut m = FontMetrics { ascent: s.ascent, descent: s.descent };
        // Icon fonts have no "x", so another font drew it: the line is still as high as the first font says.
        let family = self.resolve(&st.family);
        let own = s.glyphs.first().and_then(|g| self.system.db().face(g.font_id)).is_some_and(|f| f.families.iter().any(|(n, _)| *n == family));
        if !own {
            let weight = Weight(st.weight.clamp(1, 1000));
            let q = fontdb::Query { families: &[Family::Name(&family)], weight, stretch: fontdb::Stretch::Normal, style: if st.italic { Style::Italic } else { Style::Normal } };
            if let Some(f) = self.system.db().query(&q).and_then(|id| self.system.get_font(id, weight)) {
                let (x, size) = (f.metrics(), st.size.clamp(0.1, 2000.0)); let em = size / f32::from(x.units_per_em).max(1.0);
                m = FontMetrics { ascent: x.ascent * em, descent: -x.descent * em };
            }
        }
        if self.metrics.len() > 10_000 { self.metrics.clear(); }
        self.metrics.insert(k, m);
        m
    }
}

/// Shapes one line of text (no wrapping; line breaks count as spaces).
pub fn shape(text: &str, st: &TextStyle) -> Arc<Shaped> { fonts().shape(text, st) }
/// Width of one line of text in CSS pixels.
pub fn measure(text: &str, st: &TextStyle) -> f32 { shape(text, st).width }
/// Ascent and descent of the first available font, for `line-height: normal` and baselines.
pub fn metrics(st: &TextStyle) -> FontMetrics { fonts().metrics(st) }

/// The same fonts for SVG images, whose library has its own font database type.
pub(crate) fn svg_fonts() -> resvg::usvg::fontdb::Database {
    let mut db = resvg::usvg::fontdb::Database::new();
    db.load_system_fonts();
    for p in EXTRA.lock().unwrap_or_else(|e| e.into_inner()).iter() { if p.is_dir() { db.load_fonts_dir(p) } else { let _ = db.load_font_file(p); } }
    let mut f = fonts();
    let mut one = |n: &str| f.resolve(&Arc::from(vec![n.to_string()]));
    db.set_sans_serif_family(one("sans-serif"));
    db.set_serif_family(one("serif"));
    db.set_monospace_family(one("monospace"));
    db
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_computer_without_fonts() {
        let mut f = Fonts::of(only_boxes(FontSystem::new_with_locale_and_db("en".into(), fontdb::Database::new())));
        for (family, weight, italic) in [("serif", 400, false), ("Arial", 700, false), ("monospace", 400, true)] {
            let st = TextStyle { family: Arc::from(vec![family.to_string()]), size: 20.0, weight, italic, ..Default::default() };
            let m = f.metrics(&st); assert!(m.ascent > 15.0 && m.descent > 3.0 && m.ascent + m.descent < 25.0, "{} {}", m.ascent, m.descent);
            assert!((f.shape("Go", &st).width - 22.0).abs() < 0.5); assert!(f.shape("é日本 😀", &st).width > 30.0);
        }
    }
    #[test]
    fn measures_text() {
        let st = TextStyle { family: Arc::from(vec!["NoSuchFont".to_string(), "sans-serif".into()]), ..Default::default() };
        let (a, b) = (measure("i", &st), measure("iiiiiiiiii", &st));
        assert!(a > 1.0 && b > a * 9.0 && b < a * 11.0, "{a} {b}");
        let m = metrics(&st);
        assert!(m.ascent > 10.0 && m.descent > 1.0, "{m:?}");
        let bold = TextStyle { weight: 700, ..st.clone() };
        assert!(measure("Hello world", &bold) > measure("Hello world", &st));
        let sp = TextStyle { letter_spacing: 2.0, ..st.clone() };
        assert!((measure("abcd", &sp) - measure("abcd", &st) - 8.0).abs() < 0.6);
    }
}
