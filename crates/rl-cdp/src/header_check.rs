//! What may go into a header or a cookie. A line break in one would end it and begin another.
/// The characters of a token (RFC 9110): header names and methods.
pub fn token(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) }
pub fn header_value(s: &str) -> bool { !s.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) }
pub fn cookie_value(s: &str) -> bool { !s.bytes().any(|b| b == b';' || b == 0x7f || (b < 0x20 && b != b'\t')) }
pub fn cookie_name(s: &str) -> bool { cookie_value(s) && !s.contains('=') }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_line_breaks() {
        assert!(token("X-Extra") && !token("a b") && !token("a\n") && !token("") && !token("a:") && !token("é"));
        assert!(header_value("a é; b") && !header_value("a\r\nx-evil: 1") && !header_value("\0"));
        assert!(cookie_value("a=b é") && cookie_name("a b") && !cookie_name("a=b") && !cookie_value("a;b") && !cookie_value("a\nb"));
    }
}
/// A time limit in milliseconds. A number larger than any clock means no limit in practice, 30 years here.
pub fn limit(ms: f64) -> std::time::Duration { std::time::Duration::from_secs_f64(ms.clamp(0.0, 1e12) / 1000.0) }
