//! Files of this computer for `<input type=file>`. Off unless the server was started with --allow-file-access:
//! otherwise whoever may connect could read any file through a page of their own.
use rl_dom::NodeId;
use rl_engine::{Browser, Page, UploadFile};
use std::{path::Path, time::UNIX_EPOCH};

/// All files of one command together
const MAX_BYTES: u64 = 256 << 20;

#[derive(Debug)]
pub enum Refused { /** the server does not allow it */ Off(String), /** wrong element or file */ Bad(String) }

fn mime(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "txt" | "text" | "log" => "text/plain", "html" | "htm" => "text/html", "css" => "text/css", "csv" => "text/csv", "md" => "text/markdown", "xml" => "text/xml",
        "js" | "mjs" => "text/javascript", "json" => "application/json", "pdf" => "application/pdf", "zip" => "application/zip", "gz" => "application/gzip", "wasm" => "application/wasm",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "svg" => "image/svg+xml", "avif" => "image/avif", "ico" => "image/x-icon", "bmp" => "image/bmp",
        "mp3" => "audio/mpeg", "wav" => "audio/wav", "ogg" => "audio/ogg", "mp4" => "video/mp4", "webm" => "video/webm", "mov" => "video/quicktime",
        "doc" => "application/msword", "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "xls" => "application/vnd.ms-excel", "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "",
    }
}
async fn read(paths: &[String]) -> Result<Vec<UploadFile>, String> {
    let (mut out, mut left) = (vec![], MAX_BYTES);
    for p in paths {
        let path = Path::new(p);
        if !path.is_absolute() { return Err(format!("{p}: the path must be absolute")); }
        let m = tokio::fs::metadata(path).await.map_err(|e| format!("{p}: {e}"))?;
        // Reading a pipe or a device could go on for ever
        if !m.is_file() { return Err(format!("{p} is not a file")); }
        left = left.checked_sub(m.len()).ok_or_else(|| format!("more than {} MB of files at once", MAX_BYTES >> 20))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_millis() as f64);
        out.push(UploadFile { mime: mime(&name).into(), name, modified, data: tokio::fs::read(path).await.map_err(|e| format!("{p}: {e}"))? });
    }
    Ok(out)
}
pub async fn choose(b: &Browser, page: &Page, node: NodeId, paths: &[String]) -> Result<(), Refused> {
    if !b.config().allow_file_access { return Err(Refused::Off("putting files of this computer into a page is off; start the server with --allow-file-access".into())); }
    let bad = |e: anyhow::Error| Refused::Bad(format!("{e:#}"));
    let many = paths.len() > 1;
    let wrong = page.with_view(move |v| {
        let d = &*v.doc;
        if node as usize >= d.nodes.len() || d.tag(node) != "input" || !d.attr(node, "type").is_some_and(|t| t.eq_ignore_ascii_case("file")) { return Some("the element is not a file input"); }
        if d.attr(node, "disabled").is_some() { return Some("the file input is disabled"); }
        (many && d.attr(node, "multiple").is_none()).then_some("the file input takes only one file")
    }).await.map_err(bad)?;
    if let Some(w) = wrong { return Err(Refused::Bad(w.into())); }
    page.set_files(node, read(paths).await.map_err(Refused::Bad)?).await.map_err(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn reads_only_plain_files() {
        let dir = std::env::temp_dir().join(format!("rl-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.TXT");
        std::fs::write(&f, "hi").unwrap();
        let p = |x: &Path| vec![x.to_string_lossy().into_owned()];
        let r = read(&p(&f)).await.unwrap();
        assert_eq!((&*r[0].name, &*r[0].mime, &*r[0].data), ("a.TXT", "text/plain", &b"hi"[..]));
        assert!(r[0].modified > 1.6e12);
        for x in [&*dir, Path::new("a.TXT"), Path::new("/dev/zero"), &dir.join("none")] { assert!(read(&p(x)).await.is_err(), "{x:?}"); }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
