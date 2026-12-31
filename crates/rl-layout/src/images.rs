//! Image decoding, image URLs and parallel fetching.
use resvg::usvg;
use rl_engine::Page;
use rustc_hash::FxHashMap;
use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;
use tiny_skia::{Pixmap, Transform};

const MAX_IMAGES: usize = 400;
const MAX_PARALLEL: usize = 24;
const MAX_BYTES: usize = 32 << 20;
const MAX_PIXELS: u64 = 64_000_000;
const DEADLINE: Duration = Duration::from_secs(12);

pub enum Img { Raster(Arc<Pixmap>), Svg(usvg::Tree) }
impl std::fmt::Debug for Img { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "Img{:?}", self.size()) } }
impl Img {
    /// Natural size in CSS pixels
    pub fn size(&self) -> (f32, f32) {
        match self { Img::Raster(p) => (p.width() as f32, p.height() as f32), Img::Svg(t) => (t.size().width(), t.size().height()) }
    }
    /// The picture at exactly w x h device pixels.
    pub fn at_size(&self, w: u32, h: u32) -> Option<Arc<Pixmap>> {
        if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS { return None; }
        match self {
            Img::Raster(p) if p.width() == w && p.height() == h => Some(p.clone()),
            Img::Raster(p) => {
                let src = image::RgbaImage::from_raw(p.width(), p.height(), p.data().to_vec())?;
                let filter = if w < p.width() || h < p.height() { image::imageops::FilterType::Triangle } else { image::imageops::FilterType::CatmullRom };
                let mut out = image::imageops::resize(&src, w, h, filter).into_raw();
                for px in out.chunks_exact_mut(4) { let a = px[3]; for c in &mut px[..3] { *c = (*c).min(a); } }
                Pixmap::from_vec(out, tiny_skia::IntSize::from_wh(w, h)?).map(Arc::new)
            }
            Img::Svg(t) => {
                let mut p = Pixmap::new(w, h)?;
                resvg::render(t, Transform::from_scale(w as f32 / t.size().width(), h as f32 / t.size().height()), &mut p.as_mut());
                Some(Arc::new(p))
            }
        }
    }
}

static SVG_FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(|| usvg::FontdbResolver::new(crate::text::svg_fonts));

/// Parses SVG text. Links to files and other hosts inside the SVG are not followed.
pub fn decode_svg(data: &[u8]) -> Option<Img> {
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver { resolve_data: usvg::ImageHrefResolver::default_data_resolver(), resolve_string: Box::new(|_, _, _| None) },
        font: &*SVG_FONTS,
    };
    usvg::Tree::from_data(data, &usvg::Options::default(), &resolvers).ok().map(Img::Svg)
}

/// png, jpeg, gif (first frame), webp or svg, recognised by content.
pub fn decode(data: &[u8]) -> Option<Img> {
    if let Ok(format) = image::guess_format(data) {
        let mut r = image::ImageReader::with_format(std::io::Cursor::new(data), format);
        let mut l = image::Limits::default();
        l.max_alloc = Some(MAX_PIXELS * 4);
        l.max_image_width = Some(32_000);
        l.max_image_height = Some(32_000);
        r.limits(l);
        let mut dec = r.into_decoder().ok()?;
        let orient = image::ImageDecoder::orientation(&mut dec).unwrap_or(image::metadata::Orientation::NoTransforms);
        let mut im = image::DynamicImage::from_decoder(dec).ok()?;
        im.apply_orientation(orient);
        let im = im.into_rgba8();
        let (w, h) = im.dimensions();
        let mut v = im.into_raw();
        for p in v.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a < 255 { for c in &mut p[..3] { *c = ((*c as u32 * a + 127) / 255) as u8; } }
        }
        return Some(Img::Raster(Arc::new(Pixmap::from_vec(v, tiny_skia::IntSize::from_wh(w, h)?)?)));
    }
    let head = &data[..data.len().min(4096)];
    if data.starts_with(&[0x1f, 0x8b]) || head.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) { return decode_svg(data); }
    None
}

fn unpercent(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() && let (Some(x), Some(y)) = (hex(b[i + 1]), hex(b[i + 2])) { out.push((x * 16 + y) as u8); i += 3; }
        else { out.push(b[i]); i += 1; }
    }
    out
}
fn unbase64(s: &[u8]) -> Vec<u8> {
    let (mut out, mut acc, mut n) = (Vec::with_capacity(s.len() * 3 / 4), 0u32, 0);
    for &c in s {
        let v = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' | b'-' => 62, b'/' | b'_' => 63, _ => continue };
        acc = acc << 6 | v as u32;
        n += 6;
        if n >= 8 { n -= 8; out.push((acc >> n) as u8); }
    }
    out
}
pub fn data_url(url: &str) -> Option<Vec<u8>> {
    let rest = url.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).map(|_| &url[5..])?;
    let (meta, body) = rest.split_once(',')?;
    let body = unpercent(body);
    Some(if meta.trim_end().to_ascii_lowercase().ends_with(";base64") { unbase64(&body) } else { body })
}

/// Joins a relative reference to a base URL.
pub fn resolve_url(base: &str, href: &str) -> String {
    let href = href.trim();
    let scheme_len = |s: &str| s.find(':').filter(|&i| i > 0 && s[..i].bytes().enumerate().all(|(k, c)| c.is_ascii_alphabetic() || (k > 0 && (c.is_ascii_digit() || b"+-.".contains(&c)))));
    if scheme_len(href).is_some() { return href.to_string(); }
    let base = base.split('#').next().unwrap_or("");
    let Some(sl) = scheme_len(base) else { return href.to_string() };
    if let Some(r) = href.strip_prefix("//") { return format!("{}://{r}", &base[..sl]); }
    let Some(after) = base[sl + 1..].strip_prefix("//") else { return href.to_string() };
    let host_end = after.find(['/', '?']).unwrap_or(after.len());
    let origin = &base[..sl + 3 + host_end];
    let rest = &after[host_end..];
    let (path, _) = rest.split_once('?').unwrap_or((rest, ""));
    if href.is_empty() || href.starts_with('#') { return base.to_string(); }
    if href.starts_with('?') { return format!("{origin}{}{href}", if path.is_empty() { "/" } else { path }); }
    let (hp, tail) = href.split_at(href.find(['?', '#']).unwrap_or(href.len()));
    let full = if hp.starts_with('/') { hp.to_string() } else { format!("{}{hp}", path.rfind('/').map(|i| &path[..=i]).unwrap_or("/")) };
    let mut segs: Vec<&str> = vec![];
    let parts: Vec<&str> = full.split('/').skip(1).collect();
    for (i, s) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        match *s { "." => if last { segs.push("") }, ".." => { segs.pop(); if last { segs.push("") } } s => segs.push(s) }
    }
    format!("{origin}/{}{tail}", segs.join("/"))
}

/// Runs a closure on its own thread with a large stack; a panic becomes an error.
pub(crate) async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> anyhow::Result<R> {
    type Slot<R> = Mutex<(Option<std::thread::Result<R>>, Option<Waker>)>;
    let slot: Arc<Slot<R>> = Arc::new(Mutex::new((None, None)));
    let s2 = slot.clone();
    std::thread::Builder::new().name("rl-paint".into()).stack_size(64 << 20).spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let mut g = s2.lock().unwrap_or_else(|e| e.into_inner());
        g.0 = Some(r);
        if let Some(w) = g.1.take() { w.wake(); }
    })?;
    let r = poll_fn(move |cx| {
        let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
        match g.0.take() { Some(r) => Poll::Ready(r), None => { g.1 = Some(cx.waker().clone()); Poll::Pending } }
    }).await;
    r.map_err(|p| anyhow::anyhow!("painting failed: {}", p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()))
}

pub type Images = FxHashMap<String, Arc<Img>>;

/// Fetches and decodes absolute URLs (and data: URLs). Broken or late images are simply missing from the result.
pub async fn fetch_all(page: &Page, urls: Vec<String>) -> Images {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut raw: Vec<(String, Vec<u8>)> = vec![];
    let mut queue: Vec<String> = vec![];
    for u in urls {
        if !seen.insert(u.clone()) || seen.len() > MAX_IMAGES { continue; }
        if let Some(d) = data_url(&u) { raw.push((u, d)); }
        else if u.starts_with("http://") || u.starts_with("https://") { queue.push(u); }
    }
    queue.reverse();
    if !queue.is_empty() {
        type Job<'a> = Pin<Box<dyn Future<Output = (String, Option<Vec<u8>>)> + Send + 'a>>;
        let mut running: Vec<Job> = vec![];
        let waker: Arc<Mutex<Option<Waker>>> = Default::default();
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (w2, end) = (waker.clone(), std::time::Instant::now() + DEADLINE);
        let _ = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
            if stopped.recv_timeout(DEADLINE) == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                && let Some(w) = w2.lock().unwrap_or_else(|e| e.into_inner()).take() { w.wake(); }
        });
        poll_fn(|cx| {
            *waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(cx.waker().clone());
            loop {
                while running.len() < MAX_PARALLEL && let Some(u) = queue.pop() {
                    running.push(Box::pin(async move {
                        let r = page.fetch_image(&u).await.ok().filter(|r| (200..300).contains(&r.status) && r.body.len() <= MAX_BYTES).map(|r| r.body.to_vec());
                        (u, r)
                    }));
                }
                let mut done = false;
                running.retain_mut(|f| match f.as_mut().poll(cx) {
                    Poll::Ready((u, r)) => { done = true; if let Some(b) = r { raw.push((u, b)); } false }
                    Poll::Pending => true,
                });
                if running.is_empty() && queue.is_empty() || std::time::Instant::now() >= end { return Poll::Ready(()); }
                if !done { return Poll::Pending; }
            }
        }).await;
        let _ = stop.send(());
    }
    if raw.is_empty() { return Images::default(); }
    blocking(move || {
        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(raw.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let out = Mutex::new(Images::default());
        std::thread::scope(|s| {
            for _ in 0..n {
                let _ = std::thread::Builder::new().stack_size(16 << 20).spawn_scoped(s, || loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((u, b)) = raw.get(i) else { break };
                    let im = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(b))).ok().flatten();
                    if let Some(im) = im { out.lock().unwrap_or_else(|e| e.into_inner()).insert(u.clone(), Arc::new(im)); }
                });
            }
        });
        out.into_inner().unwrap_or_else(|e| e.into_inner())
    }).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        let b = "https://a.com/x/y/z.html?q=1#f";
        for (h, w) in [("i.png", "https://a.com/x/y/i.png"), ("../i.png?a=../b", "https://a.com/x/i.png?a=../b"), ("/i.png", "https://a.com/i.png"), ("//b.com/i", "https://b.com/i"),
            ("data:x", "data:x"), ("?z", "https://a.com/x/y/z.html?z"), ("./", "https://a.com/x/y/"), ("../../../i", "https://a.com/i")] { assert_eq!(resolve_url(b, h), w); }
        assert_eq!(resolve_url("https://a.com", "i.png"), "https://a.com/i.png");
        assert_eq!(data_url("data:text/plain;base64,aGVsbG8=").unwrap(), b"hello");
        assert_eq!(data_url("data:,a%20b").unwrap(), b"a b");
    }
    #[test]
    fn svg_does_not_read_files() {
        let Some(Img::Svg(t)) = decode(br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><image href="/etc/hosts" width="5" height="5"/><rect width="20" height="10" fill="red"/></svg>"#) else { panic!() };
        let p = Img::Svg(t).at_size(40, 20).unwrap();
        assert_eq!(p.pixel(20, 10).unwrap().red(), 255);
    }
}
