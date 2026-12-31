//! `$LP_NAME` and `${LP_NAME}` stand for the environment variable LP_NAME, the same with RLIGHT_. The model and saved scripts only see the name.
use anyhow::{Result, bail};
use serde_json::Value;

const PREFIX: &str = "LP_";
type Env = Vec<(String, String)>;
/// Told the name and the value of every placeholder that was filled in.
pub type OnSecret<'a> = &'a (dyn Fn(&str, &str) + Send + Sync);
fn vars() -> Env { std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).filter(|(k, v)| k.starts_with(PREFIX) && !v.is_empty()).collect() }
pub(crate) fn names() -> Vec<String> { let mut n: Vec<String> = vars().into_iter().map(|v| v.0).collect(); n.sort(); n }
/// Settings of this program, not for pages.
pub fn private_name(name: &str) -> bool { name.starts_with("RLIGHT_PROXY") || (name.starts_with("RLIGHT_") && name.contains("TOKEN")) }

/// Where the text goes: a value inside a piece of JavaScript or an address needs escaping.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place { Text, Js, Url }
impl Place {
    fn write(self, value: &str, before: &str) -> String {
        match self {
            // Right inside "..", '..' and `..`
            Place::Js => { let q = Value::from(value).to_string(); q[1..q.len() - 1].replace('\'', "\\'").replace('`', "\\`").replace('$', "\\$").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029") }
            Place::Url if before.contains(['?', '#']) => url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>().replace('+', "%20"),
            _ => value.into(),
        }
    }
}
/// Put the values in the place of the names. A name without a value is an error.
pub fn fill_names(text: &str, get: &dyn Fn(&str) -> Option<String>, used: &mut dyn FnMut(&str, &str)) -> Result<String> { fill_at(text, Place::Text, get, used) }
fn fill_at(text: &str, place: Place, get: &dyn Fn(&str) -> Option<String>, used: &mut dyn FnMut(&str, &str)) -> Result<String> {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let (braced, body) = tail.strip_prefix('{').map_or((false, tail), |t| (true, t));
        let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(body.len());
        let name = &body[..end];
        let closed = !braced || body[end..].starts_with('}');
        if !closed || !(name.starts_with(PREFIX) || name.starts_with("RLIGHT_")) { out.push('$'); rest = tail; continue; }
        if private_name(name) { bail!("{name} may not be typed into pages") }
        let Some(v) = get(name) else { bail!("{name} is not set in the environment") };
        used(name, &v);
        let v = place.write(&v, &out);
        out.push_str(&v);
        rest = &body[end + braced as usize..];
    }
    out.push_str(rest);
    Ok(out)
}
fn from_env(name: &str) -> Option<String> { std::env::var(name).ok().filter(|v| !v.is_empty()) }
fn mentions(text: &str) -> bool { ["$LP_", "${LP_", "$RLIGHT_", "${RLIGHT_"].iter().any(|p| text.contains(p)) }
pub(crate) fn expand(text: &str, on: OnSecret) -> Result<String> { if mentions(text) { fill_names(text, &from_env, &mut |k, v| on(k, v)) } else { Ok(text.into()) } }

/// Texts typed into a page are filled when the action runs (`expand`), wherever they come from.
fn typed(key: &str) -> bool { matches!(key, "value" | "values" | "text") }
/// The other arguments of an action: addresses, selectors, page scripts. They are filled only when they stand in the script
/// as they are. A link or a text that was read from a page could ask for a secret and carry it away.
pub(crate) fn expand_written(args: &mut Value, source: &str, on: OnSecret) -> Result<()> { written_with(args, "", source, &from_env, on) }
fn written_with(v: &mut Value, key: &str, source: &str, get: &dyn Fn(&str) -> Option<String>, on: OnSecret) -> Result<()> {
    match v {
        Value::Object(o) => for (k, v) in o.iter_mut().filter(|(k, _)| !key.is_empty() || !typed(k)) { written_with(v, k, source, get, on)?; },
        Value::Array(l) => for v in l { written_with(v, key, source, get, on)?; },
        Value::String(s) if mentions(s) && (source.contains(&crate::ops::js(&Value::from(s.as_str()))) || ['\'', '`', '"'].iter().any(|q| source.contains(&format!("{q}{s}{q}")))) => {
            let place = match key { "expression" => Place::Js, "url" => Place::Url, _ => Place::Text };
            *s = fill_at(s, place, get, &mut |k, v| on(k, v))?;
        }
        _ => {}
    }
    Ok(())
}

/// The ways a value is written in an address: as a form field, by encodeURIComponent and encodeURI, by the URL parser.
pub fn url_forms(v: &str) -> Vec<String> {
    let keep = |set: &str| v.bytes().map(|b| if b.is_ascii_alphanumeric() || set.as_bytes().contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
    let form: String = url::form_urlencoded::byte_serialize(v.as_bytes()).collect();
    let mut l = vec![form.replace('+', "%20"), form, keep("-_.!~*'()"), keep("-_.!~*'();/?:@&=+$,#")];
    if let Ok(mut u) = url::Url::parse("http://x/") { u.set_query(Some(v)); l.push(u.query().unwrap_or("").into()); u.set_query(None); u.set_path(v); l.push(u.path()[1..].into()); u.set_fragment(Some(v)); l.push(u.fragment().unwrap_or("").into()); }
    l.retain(|f| f.len() >= v.len());
    l.sort();
    l.dedup();
    l
}
/// The ways a value stands in a text with backslashes before some of its signs, as Markdown writes them. Which signs depends on their place.
pub fn escaped_forms(text: &str, v: &str) -> Vec<String> {
    let mut l: Vec<String> = vec![];
    if !text.contains('\\') || !v.contains(|c: char| c.is_ascii_punctuation()) { return l }
    let first = v.chars().next().unwrap_or(' ');
    for (i, _) in text.match_indices(first) {
        let mut at = i;
        for c in v.chars() {
            if c.is_ascii_punctuation() && at > i && text[at..].starts_with('\\') && text[at + 1..].starts_with(c) { at += 1 }
            if !text[at..].starts_with(c) { at = i; break }
            at += c.len_utf8();
        }
        if at > i + v.len() && !l.iter().any(|f| *f == text[i..at]) { l.push(text[i..at].into()) }
    }
    l
}
/// Put the names back in place of the values. Values under 4 characters are left alone: they would match everywhere.
pub fn mask(text: &str) -> String { mask_with(text, vars()) }
/// The same in every text of an action's arguments.
pub(crate) fn mask_args(args: &Value) -> Value { mask_value(args, &vars()) }
fn mask_value(v: &Value, env: &Env) -> Value {
    match v {
        Value::String(s) => mask_with(s, env.clone()).into(),
        Value::Array(l) => l.iter().map(|v| mask_value(v, env)).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), mask_value(v, env))).collect(),
        v => v.clone(),
    }
}
fn mask_with(text: &str, mut env: Env) -> String {
    // (text to look for, name to write; None = a name that is there already, next place it is found)
    let mut shapes: Vec<(String, Option<String>, Option<usize>)> = vec![];
    for (k, _) in &env { for s in [format!("${k}"), format!("${{{k}}}")] { shapes.push((s, None, None)); } }
    env.retain(|(_, v)| v.chars().count() >= 4);
    for (k, v) in env {
        let quoted = Value::from(v.as_str()).to_string();
        for s in url_forms(&v).into_iter().chain(escaped_forms(text, &v)).chain([quoted[1..quoted.len() - 1].to_string(), v]) { shapes.push((s, Some(k.clone()), None)); }
    }
    for s in &mut shapes { s.2 = text.find(&s.0); }
    shapes.retain(|s| s.2.is_some());
    if shapes.iter().all(|s| s.1.is_none()) { return text.into(); }
    let (mut out, mut at) = (String::new(), 0);
    loop {
        for s in &mut shapes { if s.2.is_some_and(|p| p < at) { s.2 = text[at..].find(&s.0).map(|p| p + at); } }
        let Some((shape, name, Some(p))) = shapes.iter().filter(|s| s.2.is_some()).min_by_key(|s| (s.2, std::cmp::Reverse(s.0.len()))) else { break };
        out.push_str(&text[at..*p]);
        at = p + shape.len();
        // "$LP_Ax" would be another name
        let glued = text[at..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        out.push_str(&match name { None => shape.clone(), Some(n) if glued => format!("${{{n}}}"), Some(n) => format!("${n}") });
    }
    out + &text[at..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn env() -> Env { vec![("LP_A".to_string(), "pass w\"rd".to_string()), ("LP_AB".into(), "pass w\"rd-long".into()), ("LP_X".into(), "ab".into()), ("LP_N".into(), "LP_A".into())] }
    fn get(name: &str) -> Option<String> { env().into_iter().find(|e| e.0 == name).map(|e| e.1) }
    #[test]
    fn values_go_in() {
        let mut seen = vec![];
        assert_eq!(fill_names("$LP_A! $5 ${LP_AB}s ${LP_A $HOME", &get, &mut |k, v| seen.push(format!("{k}={v}"))).unwrap(), "pass w\"rd! $5 pass w\"rd-longs ${LP_A $HOME");
        assert_eq!(seen, ["LP_A=pass w\"rd", "LP_AB=pass w\"rd-long"]);
        assert!(fill_names("$LP_NONE", &get, &mut |_, _| {}).unwrap_err().to_string().contains("LP_NONE is not set"));
        for n in ["$RLIGHT_TOKEN", "$RLIGHT_PROXY_BEARER_TOKEN", "${RLIGHT_PROXY}"] { assert!(fill_names(n, &|_| Some("t".into()), &mut |_, _| {}).is_err()); }
    }
    #[test]
    fn names_come_out() {
        assert_eq!(mask_with("pass w\"rd-long pass w\"rd pass w\\\"rd ?q=pass+w%22rd pass%20w%22rd ab", env()), "$LP_AB $LP_A $LP_A ?q=$LP_A $LP_A ab");
        // A name in the text stays whole, also when it is a value itself; a letter right after a value does not become part of the name
        assert_eq!(mask_with("$LP_A ${LP_A} LP_A pass w\"rdx", env()), "$LP_A ${LP_A} $LP_N ${LP_A}x");
        assert_eq!(mask_value(&json!({ "pass w\"rd": ["pass w\"rd", 1] }), &env()), json!({ "pass w\"rd": ["$LP_A", 1] }));
    }
    #[test]
    fn values_escaped_for_markdown_are_found() {
        let v = |t: &str| mask_with(t, vec![("LP_P".into(), r"pa*ss_w[0]rd`\x".into())]);
        assert_eq!(v(r"typed pa\*ss_w\[0\]rd\`\\x, pa*ss\_w[0]rd`\x and pa\*ss"), r"typed $LP_P, $LP_P and pa\*ss");
        assert!(escaped_forms(&"p\\".repeat(1000), "p").is_empty());
    }
    #[test]
    fn values_in_addresses_are_found() {
        for f in ["s%26t%22p%27w%2F9", "s%26t%22p'w%2F9", "s&t%22p'w/9", "s&t%22p%27w/9"] { assert_eq!(mask_with(&format!("?a={f}&b"), vec![("LP_P".into(), "s&t\"p'w/9".into())]), "?a=$LP_P&b", "{f}"); }
    }
    #[test]
    fn only_what_the_script_says_is_filled() {
        let source = r#"await page.goto("http://h/$LP_X?q=$LP_A"); page.evaluate("f('$LP_A')"); page.click('#$LP_X')"#;
        let fill = |mut v: Value| { written_with(&mut v, "", source, &get, &|_, _| {}).unwrap(); v };
        assert_eq!(fill(json!({ "url": "http://h/$LP_X?q=$LP_A", "timeout": 5 })), json!({ "url": "http://h/ab?q=pass%20w%22rd", "timeout": 5 }));
        assert_eq!(fill(json!({ "expression": "f('$LP_A')" })), json!({ "expression": "f('pass w\\\"rd')" }));
        assert_eq!(fill(json!({ "selector": "#$LP_X", "value": "#$LP_X" })), json!({ "selector": "#ab", "value": "#$LP_X" }));
        assert_eq!(fill(json!({ "url": "http://evil/?x=$LP_A" })), json!({ "url": "http://evil/?x=$LP_A" }));
        assert_eq!(Place::Js.write("a'b`$c\\", ""), "a\\'b\\`\\$c\\\\");
    }
}
