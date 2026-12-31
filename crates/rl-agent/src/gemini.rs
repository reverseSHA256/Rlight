//! Gemini generateContent, for the Gemini API and for Gemini models on Vertex AI.
use crate::llm::{Stream, Tool, ToolCall, ToolResult, Tuning, Turn, Usage, append, trim_old};
use anyhow::{Result, bail};
use serde_json::{Value, json};

pub(crate) fn body(model: &str, system: &str, history: &[Value], tools: &[Tool], tuning: &Tuning) -> Result<Value> {
    let mut contents = history.to_vec();
    trim_old(contents.iter_mut().filter_map(|m| m["parts"].as_array_mut()).flatten().filter_map(|p| p.get_mut("functionResponse")?.get_mut("response")?.get_mut("output")).collect());
    let mut b = json!({ "systemInstruction": { "parts": [{ "text": system }] }, "contents": contents });
    if !tools.is_empty() { b["tools"] = json!([{ "functionDeclarations": tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "parametersJsonSchema": t.schema })).collect::<Vec<_>>() }]); }
    if let Some(t) = tuning.temperature { b["generationConfig"]["temperature"] = t.into(); }
    if let Some(e) = &tuning.effort { b["generationConfig"]["thinkingConfig"] = thinking(model, e)?; }
    Ok(b)
}
/// Gemini 3 and later take a level, the models before them a number of tokens.
fn thinking(model: &str, effort: &str) -> Result<Value> {
    if !model.starts_with("gemini-2") {
        if effort == "none" { bail!("{model} cannot turn thinking off; the lowest effort is minimal or low"); }
        return Ok(json!({ "thinkingLevel": effort.to_ascii_uppercase() }));
    }
    let budget = match effort { "none" => 0, "minimal" | "low" => 1024, "medium" => 8192, "high" | "xhigh" | "max" => 24576, o => bail!("unknown effort \"{o}\"; use none, minimal, low, medium, high or xhigh") };
    Ok(json!({ "thinkingBudget": budget }))
}
pub(crate) fn results(results: Vec<ToolResult>) -> Value {
    json!({ "role": "user", "parts": results.into_iter().map(|r| {
        let mut f = json!({ "name": r.name, "response": { (if r.failed { "error" } else { "output" }): r.text } });
        if !r.id.is_empty() { f["id"] = r.id.into(); } // older models give calls no id
        json!({ "functionResponse": f })
    }).collect::<Vec<_>>() })
}
pub(crate) fn parse(v: &Value) -> Result<Turn> {
    let c = &v["candidates"][0];
    if c.is_null() { bail!("the provider blocked the request: {}", v["promptFeedback"]["blockReason"].as_str().unwrap_or("it sent no answer and no reason")); }
    match c["finishReason"].as_str().unwrap_or("STOP") {
        "STOP" => {}
        "MAX_TOKENS" => bail!("the model's answer was cut off at the length limit"),
        o => bail!("the model stopped with {o}{}", c["finishMessage"].as_str().map(|m| format!(": {m}")).unwrap_or_default()),
    }
    let parts = c["content"]["parts"].as_array().cloned().unwrap_or_default();
    let text = parts.iter().filter(|p| p["thought"] != true).filter_map(|p| p["text"].as_str()).collect();
    let calls = parts.iter().filter_map(|p| p.get("functionCall")).map(|f| ToolCall {
        id: f["id"].as_str().unwrap_or("").into(), name: f["name"].as_str().unwrap_or("").into(),
        args: match &f["args"] { Value::Null => Ok(json!({})), a @ Value::Object(_) => Ok(a.clone()), _ => Err("the arguments are not a JSON object".into()) },
    }).collect();
    let (u, n) = (&v["usageMetadata"], |v: &Value| v.as_u64().unwrap_or(0));
    let usage = Usage { input: n(&u["promptTokenCount"]), output: n(&u["candidatesTokenCount"]) + n(&u["thoughtsTokenCount"]), cached: n(&u["cachedContentTokenCount"]), requests: 1 };
    // The parts go back unchanged: their thought signatures are checked by the server
    Ok(Turn { text, calls, message: json!({ "role": "model", "parts": parts }), usage })
}

#[derive(Default)]
pub(crate) struct Chunks { parts: Vec<Value>, finish: Value, message: Value, feedback: Value, usage: Value }
impl Stream for Chunks {
    fn add(&mut self, v: &Value) -> Result<String, String> {
        let (c, mut text) = (&v["candidates"][0], String::new());
        for p in c["content"]["parts"].as_array().into_iter().flatten() {
            let (more, signed) = (p["text"].as_str(), p.get("thoughtSignature").is_some());
            if let Some(t) = more.filter(|_| p["thought"] != true) { text.push_str(t); }
            if more == Some("") && !signed { continue; }
            // Only plain pieces of text are joined. A part with a signature has to stay as it is
            match self.parts.last_mut().filter(|l| more.is_some() && !signed && l["text"].is_string() && l.get("thoughtSignature").is_none() && l["thought"] == p["thought"]) {
                Some(l) => append(&mut l["text"], more.unwrap_or("")),
                None => self.parts.push(p.clone()),
            }
        }
        if v["usageMetadata"].is_object() { self.usage = v["usageMetadata"].clone(); }
        if v["promptFeedback"]["blockReason"].is_string() { self.feedback = v["promptFeedback"].clone(); }
        if c["finishReason"].is_string() { (self.finish, self.message) = (c["finishReason"].clone(), c["finishMessage"].clone()); }
        Ok(text)
    }
    fn ended(&self) -> bool { self.finish.is_string() || self.feedback.is_object() }
    fn finish(self: Box<Self>) -> Value {
        if self.finish.is_null() { return json!({ "promptFeedback": self.feedback }); }
        json!({ "candidates": [{ "content": { "role": "model", "parts": self.parts }, "finishReason": self.finish, "finishMessage": self.message }], "usageMetadata": self.usage })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signatures_survive_a_stream() {
        let mut s = Box::new(Chunks::default());
        let call = json!({ "functionCall": { "name": "goto", "args": { "url": "u" }, "id": "1" }, "thoughtSignature": "sig" });
        for parts in [json!([{ "text": "hel" }]), json!([{ "text": "lo" }, call]), json!([{ "text": "", "thoughtSignature": "end" }])] { s.add(&json!({ "candidates": [{ "content": { "parts": parts } }] })).unwrap(); }
        assert!(!s.ended());
        s.add(&json!({ "candidates": [{ "finishReason": "STOP" }], "usageMetadata": { "promptTokenCount": 7, "candidatesTokenCount": 2, "thoughtsTokenCount": 3 } })).unwrap();
        let t = parse(&s.finish()).unwrap();
        assert_eq!((t.text.as_str(), t.calls[0].name.as_str(), t.usage.output), ("hello", "goto", 5));
        assert_eq!(t.message, json!({ "role": "model", "parts": [{ "text": "hello" }, call, { "text": "", "thoughtSignature": "end" }] }));
    }
    #[test]
    fn results_match_their_calls() {
        let r = |id: &str, failed| ToolResult { id: id.into(), name: "goto".into(), text: "t".into(), failed };
        assert_eq!(results(vec![r("1", false), r("", true)]), json!({ "role": "user", "parts": [{ "functionResponse": { "name": "goto", "response": { "output": "t" }, "id": "1" } }, { "functionResponse": { "name": "goto", "response": { "error": "t" } } }] }));
    }
    #[test]
    fn effort_follows_the_model() {
        assert_eq!(thinking("gemini-flash-latest", "xhigh").unwrap(), json!({ "thinkingLevel": "XHIGH" }));
        assert_eq!(thinking("gemini-2.5-pro", "none").unwrap(), json!({ "thinkingBudget": 0 }));
        assert!(thinking("gemini-4-carbon", "none").is_err() && thinking("gemini-2.5-pro", "huge").is_err());
    }
    #[test]
    fn blocked_answers_are_errors() {
        for (v, want) in [(json!({ "promptFeedback": { "blockReason": "SAFETY" } }), "SAFETY"), (json!({ "candidates": [{ "finishReason": "MAX_TOKENS" }] }), "length limit"), (json!({ "candidates": [{ "finishReason": "MALFORMED_FUNCTION_CALL", "finishMessage": "why" }] }), "why")] {
            assert!(parse(&v).err().unwrap().to_string().contains(want), "{want}");
        }
    }
}
