//! Text on its way from V8 to Rust. A text that a script put together is a tree of parts, and V8 joins the parts in its own heap
//! before anybody can look at the whole. Long texts are copied part by part here, so that V8 needs no memory for them, and
//! texts longer than `MAX` are refused, or cut where only a person reads them.

/// Longest text in letters that is taken over.
pub const MAX: usize = 200_000_000;
/// Up to here V8 may join the parts.
const SHORT: usize = 1 << 20;
/// What is left of a text that is cut.
const HEAD: usize = 10_000;

/// A text above `MAX`, with its length.
#[derive(Debug, PartialEq)]
pub struct TooLong(pub usize);
impl std::fmt::Display for TooLong { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "the text is too long: {} characters, at most {MAX} are possible", self.0) } }

/// The first `n` letters. Does not join the parts.
fn copy(s: &v8::Isolate, t: v8::Local<v8::String>, n: usize) -> String {
    if t.is_onebyte() {
        let mut b = vec![0u8; n]; t.write_one_byte_v2(s, 0, &mut b, v8::WriteFlags::empty());
        return if b.is_ascii() { String::from_utf8(b).unwrap_or_default() } else { b.iter().map(|&c| c as char).collect() };
    }
    let mut b = vec![0u16; n]; t.write_v2(s, 0, &mut b, v8::WriteFlags::empty()); String::from_utf16_lossy(&b)
}
/// The text of any value.
#[inline]
pub fn read(s: &v8::PinScope, v: v8::Local<v8::Value>) -> Result<String, TooLong> {
    let Some(t) = v.to_string(s) else { return Ok(String::new()) };
    match t.length() { n if n <= SHORT => Ok(t.to_rust_string_lossy(s)), n if n > MAX => Err(TooLong(n)), n => Ok(copy(s, t, n)) }
}
/// The same for messages: of a text above `MAX` the beginning, with a note.
pub fn shown(s: &v8::PinScope, v: v8::Local<v8::Value>) -> String {
    read(s, v).unwrap_or_else(|TooLong(n)| v.to_string(s).map(|t| copy(s, t, HEAD)).unwrap_or_default() + &format!("... [cut, the text has {n} characters]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Texts made by a script, in an isolate whose heap could not hold the long ones in one piece.
    fn with(js: &str, f: impl FnOnce(Result<String, TooLong>, String)) {
        let mut iso = crate::runtime::script_isolate(); v8::scope!(let hs, &mut iso); let ctx = crate::runtime::script_context(hs).unwrap(); let s = &mut v8::ContextScope::new(hs, ctx);
        let src = v8::String::new(s, js).unwrap(); let v = v8::Script::compile(s, src, None).unwrap().run(s).unwrap(); let (a, b) = (read(s, v), shown(s, v)); f(a, b)
    }
    #[test] fn short_and_long_texts_are_whole() {
        with("'a\u{e9}'+1", |r, _| assert_eq!(r.unwrap(), "a\u{e9}1"));
        with("'ab'.repeat(3e6)+'\u{e9}'", |r, _| assert_eq!(r.unwrap(), "ab".repeat(3_000_000) + "\u{e9}"));
        with("'\u{4e00}\u{1f600}'.repeat(1e6)+'\\ud800'", |r, _| assert_eq!(r.unwrap(), "\u{4e00}\u{1f600}".repeat(1_000_000) + "\u{fffd}"));
        with("let t='';for(let i=0;i<2e6;i++)t+='x'+i%10;t", |r, _| { let r = r.unwrap(); assert_eq!((r.len(), &r[..6]), (4_000_000, "x0x1x2")) });
    }
    #[test] fn too_long_a_text_is_refused_or_cut() {
        with("'x'.repeat(5e8)", |r, s| { assert_eq!(r, Err(TooLong(500_000_000))); assert_eq!(s, "x".repeat(HEAD) + "... [cut, the text has 500000000 characters]") });
        with("({toString:()=>'\u{4e00}'.repeat(3e8)})", |r, s| { assert_eq!(r, Err(TooLong(300_000_000))); assert!(s.starts_with('\u{4e00}') && s.ends_with("300000000 characters]")) });
    }
}
