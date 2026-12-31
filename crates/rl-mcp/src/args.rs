//! The arguments of every tool are checked here, against the list in tools.rs, before the tool does anything.
//! One line per argument: `name:type|description`. A `!` after the type: it must be there. `string=a,b`: only these words.
use crate::tools::Def;
use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

pub struct Arg { pub name: &'static str, kind: &'static str, words: Vec<&'static str>, pub needed: bool, pub about: &'static str }
pub fn of(d: &Def) -> impl Iterator<Item = Arg> {
    d.args.lines().map(|l| {
        let (head, about) = l.split_once('|').unwrap_or((l, ""));
        let (name, ty) = head.split_once(':').unwrap_or((head, "string"));
        let (kind, words) = ty.trim_end_matches('!').split_once('=').unwrap_or((ty.trim_end_matches('!'), ""));
        Arg { name, kind, words: words.split(',').filter(|w| !w.is_empty()).collect(), needed: ty.ends_with('!'), about }
    })
}
/// Whole numbers are sizes, times and places in a list: never below zero, and asking for nothing at all makes no sense.
fn least(name: &str) -> i64 { matches!(name, "limit" | "max_chars") as i64 }
impl Arg {
    pub fn schema(&self) -> Value {
        let mut p = match self.kind { "any" => json!({}), "string[]" => json!({"type":"array","items":{"type":"string"}}), "object[]" => json!({"type":"array","items":{"type":"object"}}), t => json!({"type":t}) };
        if !self.words.is_empty() { p["enum"] = json!(self.words); }
        if self.kind == "integer" { p["minimum"] = least(self.name).into(); }
        p["description"] = self.about.into();
        p
    }
    fn wrong(&self, v: &Value) -> Option<String> {
        let need = |what: &str| Some(format!("must be {what}, not {}", short(v)));
        match self.kind {
            "string" if !v.is_string() => need("a text"),
            "boolean" if !v.is_boolean() => need("true or false"),
            "number" if !v.is_number() => need("a number"),
            // 5.0 is a whole number too
            "integer" => match v.as_f64() { Some(n) if n.fract() == 0.0 && n >= least(self.name) as f64 => None, _ => need(if least(self.name) > 0 { "a whole number from 1 up" } else { "a whole number from 0 up" }) },
            "object" if !v.is_object() => need("an object"),
            // One text instead of a list of one
            "string[]" if !(v.is_string() || v.as_array().is_some_and(|l| l.iter().all(Value::is_string))) => need("a list of strings"),
            "object[]" if !v.as_array().is_some_and(|l| l.iter().all(Value::is_object)) => need("a list of objects"),
            _ => match v.as_str() { Some(s) if !self.words.is_empty() && !self.words.iter().any(|w| same(w, s)) => need(&self.words.join(", ").rsplit_once(", ").map_or_else(String::new, |(a, b)| format!("{a} or {b}"))), _ => None },
        }
    }
}
fn short(v: &Value) -> String { crate::snapshot::clip(&v.to_string(), 60) }
/// Names of load states come as `networkIdle`, `network_idle` or in Puppeteer's words.
fn same(word: &str, s: &str) -> bool {
    let s = s.to_ascii_lowercase().replace('_', "");
    let s = match &*s { "networkidle0" => "networkidle", "networkidle2" => "networkalmostidle", s => s };
    word.eq_ignore_ascii_case(s)
}
/// Other spellings that work, as (the name in the list, the other name).
const ALSO: [(&str, &str); 4] = [("wait_until", "waitUntil"), ("full_page", "fullPage"), ("http_only", "httpOnly"), ("same_site", "sameSite")];

/// Whole numbers become integers, and what is null was not given.
pub fn check(d: &Def, a: &mut Map<String, Value>) -> Result<()> {
    a.retain(|_, v| !v.is_null());
    let known: Vec<Arg> = of(d).collect();
    let point = Arg { name: "x", kind: "number", words: vec![], needed: false, about: "" };
    let session = Arg { name: "session", kind: "string", words: vec![], needed: false, about: "" };
    for (k, v) in a.iter_mut() {
        let name = ALSO.iter().find(|x| x.1 == k).map_or(k.as_str(), |x| x.0);
        let arg = known.iter().find(|x| x.name == name)
            .or_else(|| (k == "session" && d.name != "session_new").then_some(&session))
            // Whatever takes an element also takes the point where it is
            .or_else(|| (matches!(k.as_str(), "x" | "y") && known.iter().any(|x| x.name == "ref")).then_some(&point));
        let Some(arg) = arg else {
            let l: Vec<&str> = known.iter().map(|x| x.name).chain((!d.name.starts_with("session_")).then_some("session")).collect();
            bail!("nothing was done: {} has no argument \"{}\"; it takes {}", d.name, crate::snapshot::clip(k, 60), if l.is_empty() { "none".into() } else { l.join(", ") })
        };
        if let Some(w) = arg.wrong(v) { bail!("nothing was done: the argument \"{k}\" of {} {w}", d.name) }
        if arg.kind == "integer" && !v.is_u64() { *v = (v.as_f64().unwrap_or(0.0) as u64).into(); }
    }
    for x in known.iter().filter(|x| x.needed && !a.contains_key(x.name)) {
        if d.name == "session_close" && a.contains_key("session") { continue; }
        bail!("nothing was done: the argument \"{}\" of {} is missing", x.name, d.name)
    }
    if d.name == "fill_form" { fields(a)?; }
    Ok(())
}
fn fields(a: &Map<String, Value>) -> Result<()> {
    for (i, f) in a["fields"].as_array().into_iter().flatten().enumerate() {
        let bad = |why: String| bail!("nothing was done: in \"fields\", entry {} {why}", i + 1);
        if let Some(k) = f.as_object().into_iter().flatten().map(|x| x.0).find(|k| !matches!(k.as_str(), "ref" | "selector" | "value")) { return bad(format!("has \"{}\"; it takes ref or selector, and value", crate::snapshot::clip(k, 60))); }
        if let Some(k) = ["ref", "selector"].into_iter().find(|k| !f[*k].is_null() && !f[*k].is_string()) { return bad(format!("has a \"{k}\" that is no text")); }
        if f["ref"].is_null() && f["selector"].is_null() { return bad("needs ref or selector".into()); }
        if f["value"].is_null() || f["value"].is_object() { return bad("needs a value: a text, a number, true or false, or a list for a select".into()); }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::DEFS;
    fn go(tool: &str, a: Value) -> Result<Value, String> {
        let mut m = a.as_object().unwrap().clone();
        check(DEFS.iter().find(|d| d.name == tool).unwrap(), &mut m).map(|()| m.into()).map_err(|e| e.to_string())
    }
    #[test]
    fn wrong_arguments_are_named() {
        for (tool, a, word) in [("goto", json!({}), "\"url\" of goto is missing"), ("goto", json!({"url": null}), "missing"), ("goto", json!({"url": 5}), "must be a text, not 5"), ("goto", json!({"url": "a", "timeout": "200"}), "\"timeout\""),
            ("goto", json!({"url": "a", "timeout": -5}), "from 0 up, not -5"), ("goto", json!({"url": "a", "timeout": 1.5}), "whole number"), ("goto", json!({"url": "a", "wait_until": "soon"}), "must be commit, "), ("check", json!({"selector": "a", "checked": "false"}), "true or false"),
            ("clear_cookies", json!({"nam": "x"}), "has no argument \"nam\"; it takes name, domain, session"), ("markdown", json!({"session": 2}), "\"session\""), ("session_new", json!({"name": 2}), "\"name\""), ("session_new", json!({"session": "x"}), "no argument"),
            ("find_element", json!({"role": "a", "limit": 0}), "from 1 up"), ("browser_select_option", json!({"selector": "a", "values": [1]}), "list of strings"), ("save", json!({"path": "a", "what": "banana"}), "must be script, "), ("env_names", json!({"a": 1}), "it takes session"),
            ("fill_form", json!({"fields": [{"selector": "a", "value": 1}, {"selector": "b"}]}), "entry 2 needs a value"), ("fill_form", json!({"fields": [{"value": 1}]}), "ref or selector"), ("click", json!({"selector": "a", "button": "banana"}), "left, middle or right"), ("scroll", json!({"dy": "100"}), "a number")] {
            let e = go(tool, a.clone()).expect_err(&format!("{tool} {a}"));
            assert!(e.contains(word) && e.starts_with("nothing was done"), "{e}");
        }
    }
    #[test]
    fn what_clients_send_today_passes() {
        for (tool, a) in [("goto", json!({"url": "a", "waitUntil": "networkidle0", "timeout": 5.0, "wait_for": null})), ("goto", json!({"url": "a", "wait_until": "network_idle"})), ("browser_wait_for", json!({"load_state": "networkIdle"})), ("browser_screenshot", json!({"fullPage": true})),
            ("set_cookie", json!({"name": "a", "value": "", "httpOnly": true, "sameSite": "Lax", "expires": -1})), ("session_close", json!({"session": "a"})), ("html", json!({"strip": "js,css"})), ("browser_select_option", json!({"selector": "a", "values": "b"})),
            ("extract", json!({"schema": "{\"a\":\"b\"}"})), ("storage_import", json!({"state": "{}"})), ("fill", json!({"x": 1, "y": 2.5, "value": "a"})), ("run", json!({"script": "1"})), ("env_names", json!({"session": "a"})), ("browser_evaluate", json!({"expression": "1", "max_chars": 10}))] {
            if let Err(e) = go(tool, a.clone()) { panic!("{tool} {a}: {e}"); }
        }
        assert_eq!(go("goto", json!({"url": "a", "timeout": 5.0, "wait_for": null})).unwrap(), json!({"url": "a", "timeout": 5}));
    }
    #[test]
    fn every_kind_is_known() {
        for d in DEFS { for a in of(d) { assert!(["any", "string", "boolean", "number", "integer", "object", "string[]", "object[]"].contains(&a.kind), "{} {}: {}", d.name, a.name, a.kind); } }
    }
}
