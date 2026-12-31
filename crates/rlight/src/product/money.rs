//! Prices and currencies in text.

/// Signs that stand for one currency only. `$`, `¥` and `kr` are used by several countries and say nothing certain.
const SIGNS: &[(&str, Option<&str>)] = &[
    ("US$", Some("USD")), ("CA$", Some("CAD")), ("C$", Some("CAD")), ("AU$", Some("AUD")), ("A$", Some("AUD")), ("NZ$", Some("NZD")), ("HK$", Some("HKD")), ("S$", Some("SGD")), ("R$", Some("BRL")), ("NT$", Some("TWD")), ("MX$", Some("MXN")),
    ("€", Some("EUR")), ("£", Some("GBP")), ("₹", Some("INR")), ("₩", Some("KRW")), ("₺", Some("TRY")), ("₽", Some("RUB")), ("₪", Some("ILS")), ("₫", Some("VND")), ("₴", Some("UAH")), ("฿", Some("THB")), ("₱", Some("PHP")), ("₦", Some("NGN")),
    ("zł", Some("PLN")), ("Kč", Some("CZK")), ("Ft", Some("HUF")), ("$", None), ("¥", None), ("￥", None), ("kr", None), ("Rs.", None), ("Rs", None),
];
const CODES: &[&str] = &["USD", "EUR", "GBP", "CAD", "AUD", "NZD", "JPY", "CNY", "INR", "KRW", "CHF", "SEK", "NOK", "DKK", "PLN", "CZK", "HUF", "RON", "BGN", "TRY", "RUB", "UAH", "ILS", "AED", "SAR", "QAR", "KWD", "EGP", "ZAR", "NGN", "KES",
    "BRL", "MXN", "ARS", "CLP", "COP", "PEN", "SGD", "HKD", "TWD", "THB", "VND", "IDR", "MYR", "PHP", "PKR", "BDT", "LKR", "ISK"];

pub fn code(s: &str) -> Option<String> {
    let s = s.trim(); if s.len() == 3 && s.bytes().all(|b| b.is_ascii_alphabetic()) { let u = s.to_ascii_uppercase(); if CODES.contains(&&*u) { return Some(u) } }
    None
}
pub fn same(a: f64, b: f64) -> bool { (a - b).abs() < 0.005 }

/// "1,299.00", "1.299,00", "1 299", "12.5". None when it can be read in two ways, as "1.299" alone.
pub fn number(s: &str) -> Option<f64> {
    let s: String = s.trim().chars().map(|c| if matches!(c, '\u{a0}' | '\u{202f}' | '\u{2009}' | '\'' | '’') { ' ' } else { c }).collect();
    if s.is_empty() || !s.starts_with(|c: char| c.is_ascii_digit()) || !s.ends_with(|c: char| c.is_ascii_digit()) || !s.chars().all(|c| c.is_ascii_digit() || " .,".contains(c)) { return None }
    let cut = s.rfind(['.', ',']);
    let (whole, part) = match cut {
        None => (&s[..], ""),
        Some(i) => {
            let (tail, sep) = (&s[i + 1..], s.as_bytes()[i] as char);
            let again = s[..i].contains(sep);
            if tail.contains(' ') { return None }
            match tail.len() { 1 | 2 if !again => (&s[..i], tail), 3 if again || sep == ',' || s[..i].contains([' ', ',']) => (&s[..], ""), _ => return None }
        }
    };
    let groups: Vec<&str> = whole.split([' ', '.', ',']).collect();
    if groups.len() > 1 && (groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3 && g.len() != 2)) || groups.last().is_some_and(|g| groups.len() > 1 && g.len() != 3) { return None }
    format!("{}.{}", groups.concat(), if part.is_empty() { "0" } else { part }).parse().ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Money { pub value: f64, pub currency: Option<String> }

/// Every amount with a currency sign or code right before or after it.
pub fn find(text: &str) -> Vec<Money> {
    let mut out = vec![];
    let mut i = 0;
    let mut taken = None; // where a sign starts that already belongs to the amount before it: "5 € 12 pieces"
    let b = text.as_bytes();
    while i < b.len() {
        if !b[i].is_ascii_digit() { i += 1; continue }
        let start = i;
        let mut end = i;
        for (k, c) in text[start..].char_indices() {
            if c.is_ascii_digit() { end = start + k + 1 }
            else if !(matches!(c, '.' | ',' | '\'' | '’') || c == '\u{a0}' || c == '\u{202f}' || c == '\u{2009}' || c == ' ') || start + k > end { break }
        }
        // A space joins groups of three digits only: "12 500" but not "12.50 200".
        let mut raw = &text[start..end];
        if number(raw).is_none() { raw = raw.split([' ', '\u{a0}']).next().unwrap_or(raw); end = start + raw.len(); }
        i = end.max(start + 1);
        let before = text[..start].trim_end_matches([' ', '\u{a0}', '\u{202f}']);
        let after = text[end..].trim_start_matches([' ', '\u{a0}', '\u{202f}']);
        if start > 0 && before.len() == start && before.ends_with(|c: char| c.is_alphanumeric() || c == '-' && before.len() > 1 && before[..before.len() - 1].ends_with(char::is_alphanumeric)) && sign_end(before).is_none() { continue }
        let free = taken.is_none_or(|t| before.len() <= t || before[t..].chars().count() > 4);
        let at = text.len() - after.len();
        // "$12 99" is 12.99 with the dot left out, or 12 and something else.
        if !raw.contains(['.', ',']) && split_cents(&text[end..]) { continue }
        let front = sign_end(before).filter(|_| free);
        if front.is_none() && sign_start(after).is_some() { taken = Some(at) }
        let c = front.or_else(|| sign_start(after));
        let Some(c) = c else { continue };
        // "$12.50 USD": the code settles what the sign leaves open.
        let c = c.or_else(|| sign_start(after).flatten());
        if let Some(v) = number(raw).or_else(|| dotted(raw)) { out.push(Money { value: v, currency: c }) }
    }
    out
}
fn split_cents(s: &str) -> bool { let Some(t) = s.strip_prefix([' ', '\u{a0}']) else { return false }; let n = t.bytes().take_while(u8::is_ascii_digit).count(); n == 2 && !t[n..].starts_with(['.', ',', '%']) }
/// "1.299 €" is written by people who write "1.299,00 €".
fn dotted(s: &str) -> Option<f64> { let (a, b) = s.split_once('.')?; (b.len() == 3 && (1..=3).contains(&a.len()) && a != "0").then(|| format!("{a}{b}").parse().ok())? }
fn sign_end(s: &str) -> Option<Option<String>> {
    if let Some((_, c)) = SIGNS.iter().find(|(k, _)| s.ends_with(k) && !(k.starts_with(char::is_alphabetic) && s[..s.len() - k.len()].ends_with(char::is_alphabetic))) { return Some(c.map(String::from)) }
    let t = s.get(s.len().checked_sub(3)?..)?; (!s[..s.len() - 3].ends_with(char::is_alphabetic) && t == t.to_ascii_uppercase()).then(|| code(t)).flatten().map(Some)
}
fn sign_start(s: &str) -> Option<Option<String>> {
    if let Some((_, c)) = SIGNS.iter().find(|(k, _)| s.starts_with(k) && !(k.starts_with(char::is_alphabetic) && s[k.len()..].starts_with(char::is_alphabetic))) { return Some(c.map(String::from)) }
    let t = s.get(..3)?; (!s[3..].starts_with(char::is_alphabetic) && t == t.to_ascii_uppercase()).then(|| code(t)).flatten().map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn numbers() {
        for (s, v) in [("12.50", 12.5), ("1,299.00", 1299.0), ("1.299,00", 1299.0), ("1 299", 1299.0), ("12,5", 12.5), ("1,299", 1299.0), ("1,00,000.00", 100000.0), ("1.299.000", 1299000.0), ("7", 7.0)] { assert_eq!(number(s), Some(v), "{s}") }
        for s in ["", "1.299", "abc", "12.", "1,2,3", "12 5"] { assert_eq!(number(s), None, "{s}") }
    }
    #[test] fn amounts() {
        let f = |s: &str| find(s).into_iter().map(|m| (m.value, m.currency.unwrap_or_default())).collect::<Vec<_>>();
        assert_eq!(f("Now £51.77 each"), [(51.77, "GBP".to_string())]);
        assert_eq!(f("1.299,00 € 12 pieces"), [(1299.0, "EUR".to_string())]);
        assert_eq!(f("1.299 €"), [(1299.0, "EUR".to_string())]);
        assert_eq!(f("$12.50 USD or CA$ 17"), [(12.5, "USD".to_string()), (17.0, "CAD".to_string())]);
        assert_eq!(f("$10.00 - $20.00"), [(10.0, String::new()), (20.0, String::new())]);
        assert_eq!(f("Model X100, 4.5 stars, 200 reviews"), []);
        assert_eq!(f("$12 99"), []);
        assert_eq!(f("5 € 7 €"), [(5.0, "EUR".to_string()), (7.0, "EUR".to_string())]);
        assert_eq!(f("EUR 5 and USB 3"), [(5.0, "EUR".to_string())]);
    }
    #[test] fn codes() { assert_eq!(code("usd").as_deref(), Some("USD")); assert_eq!(code("Size"), None); assert_eq!(code("ABC"), None); }
}
