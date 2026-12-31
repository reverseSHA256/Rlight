//! May a file that came be used? The hashes of an `integrity` attribute, and `X-Content-Type-Options: nosniff`. Rules and messages are those of Chrome.
use crate::page::Text;
use base64::{Engine, engine::general_purpose::{STANDARD, STANDARD_NO_PAD}};

/// The hashes that count: those of the strongest algorithm. Empty = nothing is asked. What makes no sense is ignored.
fn wanted(attr: &str) -> (&'static str, Vec<Vec<u8>>) {
    let mut best = (0, vec![]);
    for t in attr.split_ascii_whitespace() {
        let Some((k, v)) = t.split('?').next().and_then(|t| t.split_once('-')) else { continue };
        let Some(k) = ["", "sha256", "sha384", "sha512"].iter().position(|a| *a == k) else { continue };
        let Some(v) = STANDARD_NO_PAD.decode(v.trim_end_matches('=').replace('-', "+").replace('_', "/")).ok().filter(|v| !v.is_empty()) else { continue };
        if k > best.0 { best = (k, vec![]) } if k == best.0 { best.1.push(v) }
    }
    (["", "SHA-256", "SHA-384", "SHA-512"][best.0], best.1)
}
/// Why a file does not fit the `integrity` attribute of its element; None when it does.
fn broken(attr: &str, t: &Text) -> Option<String> {
    if attr.is_empty() { return None } let (name, l) = wanted(attr); if l.is_empty() { return None }
    if t.opaque { return Some(format!("Subresource Integrity: The resource '{}' has an integrity attribute, but the resource requires the request to be CORS enabled to check the integrity, and it is not. The resource has been blocked because the integrity cannot be enforced.", t.url)) }
    let is = crate::page::digest(name, t.raw.as_deref().unwrap_or(t.text.as_bytes()))?; if l.contains(&is) { return None }
    Some(format!("Failed to find a valid digest in the 'integrity' attribute for resource '{}' with computed {name} integrity '{}'. The resource has been blocked.", t.url, STANDARD.encode(is)))
}
fn is_js(m: &str) -> bool {
    let m = m.to_ascii_lowercase(); let Some((k, n)) = m.split_once('/') else { return false }; let n = if matches!(k, "text" | "application") { n } else { return false };
    matches!(n, "javascript" | "ecmascript" | "x-javascript" | "x-ecmascript") || k == "text" && (matches!(n, "jscript" | "livescript") || n.strip_prefix("javascript1.").is_some_and(|v| matches!(v, "0" | "1" | "2" | "3" | "4" | "5")))
}
/// Does the answer forbid to guess its type?
pub fn nosniff(h: &[(String, String)]) -> bool { h.iter().find(|h| h.0.eq_ignore_ascii_case("x-content-type-options")).is_some_and(|h| h.1.split(',').next().is_some_and(|v| v.trim().eq_ignore_ascii_case("nosniff"))) }
pub fn script_refused(attr: &str, t: &Text) -> Option<String> {
    if t.nosniff && !is_js(&t.mime) { return Some(format!("Refused to execute script from '{}' because its MIME type ('{}') is not executable, and strict MIME type checking is enabled.", t.url, t.mime)) } broken(attr, t)
}
pub fn sheet_refused(attr: &str, t: &Text) -> Option<String> {
    if t.nosniff && !t.mime.eq_ignore_ascii_case("text/css") { return Some(format!("Refused to apply style from '{}' because its MIME type ('{}') is not a supported stylesheet MIME type, and strict MIME checking is enabled.", t.url, t.mime)) } broken(attr, t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_strongest_hashes_count() {
        for (a, n, l) in [("", "", 0), ("hello md5-abcd sha256-!!! sha256-", "", 0), ("SHA256-YWJj", "", 0), ("sha256-YWJj", "SHA-256", 1), ("sha256-YWJj sha512-YWJj?x sha512-_-8= sha384-YWJj", "SHA-512", 2)] { let w = wanted(a); assert_eq!((w.0, w.1.len()), (n, l), "{a}") }
    }
    #[test] fn types_and_headers() {
        for (m, js) in [("text/javascript", true), ("application/x-javascript", true), ("Text/JavaScript1.5", true), ("text/plain", false), ("", false), ("application/json", false), ("application/jscript", false)] { assert_eq!(is_js(m), js, "{m}") }
        for (v, on) in [("nosniff", true), (" NoSniff , x", true), ("x, nosniff", false), ("", false)] { assert_eq!(nosniff(&[("X-Content-Type-Options".into(), v.into())]), on, "{v}") }
    }
}
