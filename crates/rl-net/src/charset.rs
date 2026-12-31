//! Which character encoding a document uses.
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252, X_USER_DEFINED};

fn header_charset(ct: &str) -> Option<&'static Encoding> {
    let lower = ct.to_ascii_lowercase();
    let i = lower.find("charset")?;
    let rest = lower[i + 7..].trim_start().strip_prefix('=')?.trim_start();
    let label = match rest.as_bytes().first()? {
        q @ (b'"' | b'\'') => rest[1..].split(*q as char).next()?,
        _ => rest.split(|c: char| c == ';' || c.is_ascii_whitespace() || c == '"' || c == '\'').next()?,
    };
    Encoding::for_label(label.as_bytes())
}

/// BOM, then the Content-Type header, then `<meta>` in the first 1024 bytes, or later while the head goes on (as in Chrome). Without any of them: UTF-8 when the
/// bytes are valid UTF-8, else windows-1252.
pub fn decoder_for(headers: &[(String, String)], first: &[u8]) -> &'static Encoding {
    if let Some((e, _)) = Encoding::for_bom(first) { return e }
    let ct = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str());
    if let Some(e) = ct.and_then(header_charset) { return e }
    if let Some(e) = prescan(first) { return e }
    match std::str::from_utf8(first) {
        Ok(_) => UTF_8,
        Err(e) if e.error_len().is_none() => UTF_8, // cut in the middle of a character
        Err(_) => WINDOWS_1252,
    }
}

fn prescan(b: &[u8]) -> Option<&'static Encoding> {
    let (mut i, mut head) = (0, true);
    while i < b.len() && (i < 1024 || head) {
        if b[i] != b'<' { i += 1; continue }
        if b[i..].starts_with(b"<!--") {
            i += 2 + b[i + 2..].windows(3).position(|w| w == b"-->")? + 3;
            continue;
        }
        let is_meta = b.len() > i + 5 && b[i + 1..i + 5].eq_ignore_ascii_case(b"meta") && (b[i + 5].is_ascii_whitespace() || b[i + 5] == b'/');
        if !is_meta {
            let end = b.get(i + 1) == Some(&b'/'); let s = i + 1 + end as usize; let e = b[s..].iter().position(|c| !c.is_ascii_alphanumeric()).map_or(b.len(), |n| s + n); let name = b[s..e].to_ascii_lowercase();
            if name.is_empty() { i += 1; continue }
            if end { head &= name != b"head" } else { head &= matches!(&*name, b"script" | b"noscript" | b"style" | b"link" | b"object" | b"title" | b"base" | b"html" | b"head") }
            i = e;
            // what stands in these is no markup
            if !end && matches!(&*name, b"script" | b"style" | b"title") { i += b[i..].windows(name.len() + 2).position(|w| w[0] == b'<' && w[1] == b'/' && w[2..].eq_ignore_ascii_case(&name)).unwrap_or(b.len() - i) }
            continue
        }
        i += 5;
        let (mut content, mut charset, mut http_equiv) = (None, None, false);
        while let Some((name, value, next)) = attr(b, i) {
            i = next;
            match name.as_str() {
                "charset" if charset.is_none() => charset = Encoding::for_label(value.as_bytes()),
                "content" if content.is_none() => content = header_charset(&value),
                "http-equiv" => http_equiv = value.eq_ignore_ascii_case("content-type"),
                _ => {}
            }
        }
        if let Some(e) = charset.or(if http_equiv { content } else { None }) {
            return Some(if e == UTF_16BE || e == UTF_16LE { UTF_8 } else if e == X_USER_DEFINED { WINDOWS_1252 } else { e });
        }
    }
    None
}
fn attr(b: &[u8], mut i: usize) -> Option<(String, String, usize)> {
    while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') { i += 1 }
    if i >= b.len() || b[i] == b'>' { return None }
    let s = i;
    while i < b.len() && !(b[i].is_ascii_whitespace() || matches!(b[i], b'=' | b'>' | b'/')) { i += 1 }
    let name = String::from_utf8_lossy(&b[s..i]).to_ascii_lowercase();
    while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
    if i >= b.len() || b[i] != b'=' { return Some((name, String::new(), i.max(s + 1))) }
    i += 1;
    while i < b.len() && b[i].is_ascii_whitespace() { i += 1 }
    if i >= b.len() { return None }
    let (s, e, n);
    if b[i] == b'"' || b[i] == b'\'' {
        s = i + 1;
        e = s + b[s..].iter().position(|c| *c == b[i])?;
        n = e + 1;
    } else {
        s = i;
        while i < b.len() && !(b[i].is_ascii_whitespace() || b[i] == b'>') { i += 1 }
        e = i; n = i;
    }
    Some((name, String::from_utf8_lossy(&b[s..e]).into_owned(), n))
}
