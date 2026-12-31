//! Tools of the page itself (WebMCP), as text for a model. Names, descriptions and results are written by the page:
//! everything here is untrusted, cut to size, and stays apart from the built-in tools.
use anyhow::{Result, bail};
use rl_engine::{PageTool, ToolOutcome, ToolStatus, cut_text};
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};

const MAX_TEXT: usize = 2_000;
const MAX_SCHEMA: usize = 20_000;

/// `{"tools": [..]}` with at most about `max` bytes; `more` counts the tools left out.
pub fn list(tools: &[PageTool], max: usize) -> Value {
    let (mut l, mut size) = (vec![], 0);
    for t in tools {
        let mut v = json!({ "name": t.name, "description": cut_text(&t.description, MAX_TEXT) });
        if let Some(x) = &t.title { v["title"] = cut_text(x, 200).into(); }
        if let Some(s) = &t.input_schema { let n = s.to_string().len(); if n <= MAX_SCHEMA { v["inputSchema"] = s.clone(); } else { v["note"] = format!("inputSchema left out: {n} bytes").into(); } }
        for k in ["readOnlyHint", "untrustedContentHint", "consequentialHint"] { if t.annotations.as_ref().is_some_and(|a| a[k] == true) { v[k] = true.into(); } }
        if t.frame != 0 { v["frame"] = cut_text(&t.url, 500).into(); }
        size += v.to_string().len();
        if size > max { break; }
        l.push(v);
    }
    let more = tools.len() - l.len();
    let mut v = json!({ "tools": l });
    if more > 0 { v["more"] = more.into(); }
    v
}
/// What a call gave: the texts of an MCP content list, any other value as JSON. A failure is an error.
pub fn result(name: &str, r: ToolOutcome, url: &str) -> Result<String> {
    if r.gone { return Ok(format!("The tool gave no result because the page went away. The page is now at {url}")); }
    if r.status != ToolStatus::Completed { bail!("the page tool {} failed; text from the page: {}", cut_text(name, 200), r.error.unwrap_or_default()) }
    let v = r.output.unwrap_or_default();
    let texts: Vec<&str> = v["content"].as_array().into_iter().flatten().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
    let text = if texts.is_empty() { serde_json::to_string_pretty(&v)? } else { texts.join("\n") };
    if v["isError"] == true { bail!("the page tool {} reported an error; text from the page: {text}", cut_text(name, 200)) }
    Ok(text)
}

/// Remembers which tools were shown, to tell only about changes.
#[derive(Default)]
pub struct Shown(Option<u64>);
impl Shown {
    /// True when the tools are others than the last time. A page that loads again with the same tools is no change.
    pub fn changed(&mut self, tools: &[PageTool]) -> bool {
        let now = (!tools.is_empty()).then(|| {
            let mut h = DefaultHasher::new();
            for t in tools { (&t.name, &t.title, &t.description, t.input_schema.as_ref().map(Value::to_string), t.annotations.as_ref().map(Value::to_string)).hash(&mut h); }
            h.finish()
        });
        std::mem::replace(&mut self.0, now) != now
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tool(name: &str, description: &str) -> PageTool { PageTool { id: 1, name: name.into(), title: None, description: description.into(), input_schema: Some(json!({ "type": "object" })), output_schema: None, annotations: Some(json!({ "readOnlyHint": true, "debugging": true })), frame: 0, origin: String::new(), url: String::new() } }
    fn done(v: Value) -> ToolOutcome { ToolOutcome { status: ToolStatus::Completed, output: Some(v), error: None, gone: false } }
    #[test]
    fn lists_are_cut() {
        assert_eq!(list(&[tool("a", "b")], 1000), json!({ "tools": [{ "name": "a", "description": "b", "inputSchema": { "type": "object" }, "readOnlyHint": true }] }));
        let many: Vec<_> = (0..100).map(|i| tool(&format!("t{i}"), &"é".repeat(5000))).collect();
        let v = list(&many, 10_000);
        assert!(v.to_string().len() < 11_000); assert_eq!(v["tools"].as_array().unwrap().len() + v["more"].as_u64().unwrap() as usize, 100);
        let mut big = tool("a", "b"); big.input_schema = Some(json!({ "x": "y".repeat(30_000) }));
        assert!(list(&[big], 100_000)["tools"][0]["note"].as_str().unwrap().contains("left out"));
    }
    #[test]
    fn results() {
        assert_eq!(result("t", done(json!({ "content": [{ "type": "text", "text": "a" }, { "type": "text", "text": "b" }] })), "").unwrap(), "a\nb");
        assert_eq!(result("t", done(json!("x")), "").unwrap(), "\"x\"");
        assert_eq!(result("t", done(json!({ "content": [] })), "").unwrap(), "{\n  \"content\": []\n}");
        assert!(result("t", done(json!({ "isError": true, "content": [{ "type": "text", "text": "sold out" }] })), "").unwrap_err().to_string().contains("sold out"));
        assert!(result("t", ToolOutcome { status: ToolStatus::Error, output: None, error: Some("E: x".into()), gone: false }, "").is_err());
    }
    #[test]
    fn only_changes_are_news() {
        let mut s = Shown::default(); let (a, b) = (tool("a", "x"), tool("b", "x"));
        assert!(!s.changed(&[])); assert!(s.changed(&[a.clone()]));
        let again = PageTool { id: 9, ..a.clone() }; assert!(!s.changed(&[again]));
        assert!(s.changed(&[a, b])); assert!(s.changed(&[])); assert!(!s.changed(&[]));
    }
}
