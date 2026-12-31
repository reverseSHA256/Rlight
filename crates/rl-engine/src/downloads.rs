//! Files that a page hands to the user: attachments, links with a `download` attribute, blobs made by script.
//! Off until somebody sets a sink with `Page::set_downloads`; then such an answer goes there and does not become the document.
use crate::{ops::Cur, page::{self, NetResp, PageInner}};
use bytes::Bytes;
use rl_net::{Request, ResourceKind};
use std::rc::Rc;
use tokio::sync::mpsc;
use url::Url;

#[derive(Clone, Debug)]
pub struct Download { pub id: u64, pub url: String, /// A plain file name, never a path
    pub name: String, /// Content-Type as sent
    pub mime: String, pub size: Option<u64> }
/// Begin, any number of Data, End with the reason when the download failed. The number is `Download::id`.
#[derive(Clone, Debug)]
pub enum DownloadEvent { Begin(Download), Data(u64, Bytes), End(u64, Option<String>) }
pub type DownloadSink = mpsc::Sender<DownloadEvent>;
/// Largest download when the browser has no response limit of its own.
pub const MAX_DOWNLOAD: usize = 256 << 20;
const CHUNK: usize = 256 << 10;

/// Why a navigation ended without a new document.
#[derive(Debug)]
pub struct Aborted;
impl std::fmt::Display for Aborted { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("net::ERR_ABORTED (the response is a download)") } }
impl std::error::Error for Aborted {}

fn sink(page: &PageInner) -> Option<DownloadSink> { page.downloads.borrow().clone().filter(|s| !s.is_closed()) }
fn limit(page: &PageInner) -> usize { match page.shared.cfg.net.max_response_bytes { 0 => MAX_DOWNLOAD, n => n } }

/// Is this answer to a navigation a file to save?
pub fn wanted(page: &PageInner, r: &NetResp) -> bool {
    sink(page).is_some() && (200..300).contains(&r.status) && (disposition(r.header("content-disposition").unwrap_or("")).0 || !shown(&r.mime()))
}
/// Can a browser show this type itself?
fn shown(mime: &str) -> bool {
    const FILES: &[&str] = &["text/csv", "text/x-csv", "text/comma-separated-values", "text/tab-separated-values", "text/tsv", "text/calendar", "text/x-vcalendar", "text/vcard", "text/x-vcard", "text/directory", "text/rtf"];
    let app = mime.strip_prefix("application/");
    match app {
        Some(a) => a == "pdf" || a == "json" || a == "xml" || a.ends_with("+json") || a.ends_with("+xml") || a.ends_with("javascript") || a.ends_with("ecmascript"),
        None => !FILES.contains(&mime),
    }
}
/// Content-Disposition -> (save it?, file name)
fn disposition(v: &str) -> (bool, Option<String>) {
    let mut parts = vec![String::new()];
    let (mut quoted, mut esc) = (false, false);
    for c in v.chars() {
        if esc { esc = false } else if quoted && c == '\\' { esc = true; continue } else if c == '"' { quoted = !quoted; continue } else if c == ';' && !quoted { parts.push(String::new()); continue }
        parts.last_mut().unwrap().push(c);
    }
    let kind = parts[0].trim().to_ascii_lowercase();
    let save = !kind.is_empty() && kind != "inline" && !kind.contains('=');
    let (mut plain, mut coded) = (None, None);
    for (k, v) in parts.iter().filter_map(|p| p.split_once('=')) {
        match k.trim().to_ascii_lowercase().as_str() {
            "filename" => plain = plain.or(Some(v.trim().to_string())),
            "filename*" => coded = coded.or_else(|| { let mut i = v.trim().splitn(3, '\''); let (set, _, text) = (i.next()?, i.next()?, i.next()?); let e = encoding_rs::Encoding::for_label(set.as_bytes())?; Some(e.decode(&page::pct(text)).0.into_owned()) }),
            _ => {}
        }
    }
    (save, coded.or(plain).filter(|n| !n.is_empty()))
}
/// The last part of a path, without characters that file systems treat specially.
fn clean(name: &str) -> String {
    let n: String = name.rsplit(['/', '\\']).next().unwrap_or("").chars().map(|c| if c.is_control() || ":*?\"<>|".contains(c) { '_' } else { c }).collect();
    let n = n.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    let mut end = n.len().min(200);
    while !n.is_char_boundary(end) { end -= 1 }
    if end == 0 { "download".into() } else { n[..end].to_string() }
}
fn from_url(u: &Url) -> String {
    if !matches!(u.scheme(), "http" | "https") { return String::new() }
    String::from_utf8_lossy(&page::pct(u.path().rsplit('/').next().unwrap_or(""))).into_owned()
}
fn name_for(header: &str, hint: Option<&str>, u: &Url) -> String {
    clean(&disposition(header).1.or_else(|| hint.filter(|h| !h.is_empty()).map(String::from)).unwrap_or_else(|| from_url(u)))
}

async fn closed(p: &PageInner) { loop { let n = p.notify.notified(); tokio::pin!(n); n.as_mut().enable(); if p.closed.get() { return } n.await } }

/// Sends the body to the sink. It goes on when the page navigates, and stops when the page is closed.
pub fn save(page: &Rc<PageInner>, mut r: NetResp, hint: Option<&str>) {
    let Some(out) = sink(page) else { return };
    let id = page.shared.next_id();
    let size = r.header("content-length").filter(|_| r.header("content-encoding").is_none()).and_then(|n| n.parse().ok());
    let d = Download { id, url: r.url.to_string(), name: name_for(r.header("content-disposition").unwrap_or(""), hint, &r.url), mime: r.header("content-type").unwrap_or("").into(), size };
    r.keep_nothing();
    let page = page.clone();
    tokio::task::spawn_local(async move {
        if out.send(DownloadEvent::Begin(d)).await.is_err() { return }
        let (max, mut got, request) = (limit(&page), 0, r.id);
        let stop = |e: String| { page.emit(|| crate::PageEvent::RequestFailed { id: request, error: e.clone(), canceled: true }); Some(e) };
        let error = loop {
            let c = tokio::select! { biased; _ = closed(&page) => break stop("the page was closed".into()), c = r.chunk() => c };
            match c {
                Ok(Some(b)) => { got += b.len(); if got > max { break stop(format!("the file is larger than {max} bytes")) } if !send(&out, id, b).await { return } }
                Ok(None) => break None,
                Err(e) => break Some(e),
            }
        };
        let _ = out.send(DownloadEvent::End(id, error)).await;
    });
}
async fn send(out: &DownloadSink, id: u64, mut b: Bytes) -> bool {
    while !b.is_empty() { let part = b.split_to(b.len().min(CHUNK)); if out.send(DownloadEvent::Data(id, part)).await.is_err() { return false } }
    true
}
/// A download whose bytes are here already, or which failed before the first byte.
fn finish(page: &Rc<PageInner>, url: &Url, name: &str, mime: String, got: Result<Bytes, String>) {
    let Some(out) = sink(page) else { return };
    let max = limit(page);
    let got = got.and_then(|b| if b.len() > max { Err(format!("the file is larger than {max} bytes")) } else { Ok(b) });
    let id = page.shared.next_id();
    let d = Download { id, url: url.to_string(), name: name_for("", Some(name), url), mime, size: got.as_ref().ok().map(|b| b.len() as u64) };
    tokio::task::spawn_local(async move {
        if out.send(DownloadEvent::Begin(d)).await.is_err() { return }
        let error = match got { Ok(b) => { if !send(&out, id, b).await { return } None } Err(e) => Some(e) };
        let _ = out.send(DownloadEvent::End(id, error)).await;
    });
}
/// Click on a link with `download`. `data` is the content of a blob. False: not a download, follow the link.
pub fn link(c: &Cur, url: &str, name: String, data: Option<(Vec<u8>, String)>) -> bool {
    let page = c.page.clone();
    if sink(&page).is_none() { return false }
    let Ok(u) = Url::parse(url) else { return false };
    if let Some((b, mime)) = data { finish(&page, &u, &name, mime, Ok(b.into())); return true }
    if u.scheme() == "data" { let Some((mime, b)) = page::data_url(&u) else { return false }; finish(&page, &u, &name, mime, Ok(b.into())); return true }
    // like browsers: the attribute counts only for the page's own origin
    let here = c.frame.owner_url();
    if c.frame.is_opaque() || !matches!(u.scheme(), "http" | "https") || u.origin() != here.origin() { return false }
    let loader = c.frame.loader;
    tokio::task::spawn_local(async move {
        let mut r = Request::get(u.clone());
        r.kind = ResourceKind::Other; r.jar = Some(page.ctx.jar.clone()); r.referrer = Some(here.to_string()); r.page_url = Some(here);
        match page.request(None, r, "Download", loader).await {
            Ok(r) if (200..300).contains(&r.status) => save(&page, r, Some(&name)),
            Ok(r) => finish(&page, &u, &name, r.mime(), Err(format!("HTTP {}", r.status))),
            Err(e) => finish(&page, &u, &name, String::new(), Err(e)),
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        let n = |h: &str, hint: &str, u: &str| name_for(h, Some(hint), &Url::parse(u).unwrap());
        assert_eq!(n("attachment; filename=\"a;b \\\"c\\\".txt\"", "x", "http://a/z"), "a;b _c_.txt");
        assert_eq!(n("attachment; filename=plain.txt; filename*=UTF-8''%e2%82%ac.txt", "", "http://a/z"), "\u{20ac}.txt");
        assert_eq!(n("attachment; filename*=nonsense", "hint.csv", "http://a/z"), "hint.csv");
        assert_eq!(n("", "", "http://a/b/r%C3%A9.zip?x=/y"), "r\u{e9}.zip");
        assert_eq!((n("", "", "http://a/"), n("", "", "data:,x")), ("download".into(), "download".into()));
        for (bad, good) in [("../../etc/passwd", "passwd"), ("C:\\a\\b.txt", "b.txt"), (".bashrc", "bashrc"), ("..", "download"), ("a\n\0b", "a__b"), ("con: ?", "con_ _")] { assert_eq!(clean(bad), good) }
        assert!(clean(&"\u{e9}".repeat(300)).len() <= 200);
    }
    #[test]
    fn what_is_saved() {
        for (h, save) in [("attachment", true), ("ATTACHMENT; filename=a", true), ("inline; filename=a", false), ("filename=a", false), ("", false), ("form-data; name=x", true)] { assert_eq!(disposition(h).0, save, "{h}") }
        for m in ["", "text/html", "text/plain", "application/json", "application/ld+json", "application/xhtml+xml", "image/png", "application/pdf", "application/x-javascript"] { assert!(shown(m), "{m}") }
        for m in ["application/octet-stream", "application/zip", "text/csv", "text/calendar"] { assert!(!shown(m), "{m}") }
    }
}
