//! WWW-Authenticate: which ways to sign in a server offers.

/// (scheme, realm) of every challenge.
pub fn challenges(headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for (_, v) in headers.iter().filter(|h| h.0.eq_ignore_ascii_case("www-authenticate")) {
        for part in split(v) {
            let part = part.trim();
            if part.is_empty() { continue; }
            // "Scheme", "Scheme key=value" or a further "key=value" of the scheme before
            let (first, rest) = part.split_once(' ').unwrap_or((part, ""));
            let param = if first.contains('=') { part } else { out.push((first.into(), String::new())); rest };
            if let (Some((k, v)), Some(last)) = (param.split_once('='), out.last_mut()) { if k.trim().eq_ignore_ascii_case("realm") { last.1 = plain(v.trim()); } }
        }
    }
    out
}
pub fn basic(l: &[(String, String)]) -> bool { l.iter().any(|c| c.0.eq_ignore_ascii_case("basic")) }
/// At commas outside of quotes
fn split(v: &str) -> Vec<&str> {
    let (mut out, mut from, mut quoted, mut escaped) = (vec![], 0, false, false);
    for (i, c) in v.char_indices() {
        if escaped { escaped = false; continue; }
        match c { '\\' if quoted => escaped = true, '"' => quoted = !quoted, ',' if !quoted => { out.push(&v[from..i]); from = i + 1; } _ => {} }
    }
    out.push(&v[from..]);
    out
}
fn plain(v: &str) -> String {
    let Some(q) = v.strip_prefix('"') else { return v.into() };
    let (mut out, mut it) = (String::new(), q.chars());
    while let Some(c) = it.next() { match c { '\\' => out.extend(it.next()), '"' => break, c => out.push(c) } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn of(v: &[&str]) -> Vec<(String, String)> { challenges(&v.iter().map(|v| ("WWW-Authenticate".to_string(), v.to_string())).collect::<Vec<_>>()) }
    #[test]
    fn reads_challenges() {
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(of(&["Basic realm=\"a, \\\"b\\\"\", charset=\"UTF-8\""]), [two("Basic", "a, \"b\"")]);
        assert_eq!(of(&["Digest nonce=\"x\", realm=\"d\", Basic realm=plain", "Negotiate"]), [two("Digest", "d"), two("Basic", "plain"), two("Negotiate", "")]);
        assert!(basic(&of(&["basic"])) && !basic(&of(&["Digest realm=\"basic\""])) && of(&["", "realm=x"]).is_empty());
    }
}
