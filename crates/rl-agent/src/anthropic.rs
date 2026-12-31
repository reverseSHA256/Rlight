//! Anthropic Messages API, also used for Claude models on Vertex AI.
use crate::llm::{Stream, Tool, ToolCall, ToolResult, Tuning, Turn, Usage, append};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

pub(crate) fn body(model: &str, system: &str, history: &[Value], tools: &[Tool], tuning: &Tuning) -> Value {
    // Thinking counts too. Without a stream, a longer answer could run into time limits on the way
    let mut b = json!({
        "model": model, "max_tokens": if tuning.stream { 64000 } else { 16000 }, "system": system, "messages": history, "cache_control": { "type": "ephemeral" },
        "tools": tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.schema })).collect::<Vec<_>>(),
    });
    if let Some(t) = tuning.temperature { b["temperature"] = t.into(); }
    if let Some(e) = &tuning.effort { b["output_config"] = json!({ "effort": e }); }
    if tuning.stream { b["stream"] = true.into(); }
    b
}
/// All results of one turn belong into one message.
pub(crate) fn results(results: Vec<ToolResult>) -> Value {
    json!({ "role": "user", "content": results.into_iter().map(|r| json!({ "type": "tool_result", "tool_use_id": r.id, "content": r.text, "is_error": r.failed })).collect::<Vec<_>>() })
}
pub(crate) fn parse(v: &Value) -> Result<Turn> {
    let stop = v["stop_reason"].as_str().unwrap_or("");
    match stop {
        "tool_use" | "end_turn" | "stop_sequence" => {}
        "refusal" => bail!("the model declined this request ({})", v["stop_details"]["category"].as_str().unwrap_or("no category given")),
        "max_tokens" => bail!("the model's answer was cut off at the length limit"),
        "model_context_window_exceeded" => bail!("the conversation is too long for this model"),
        o => bail!("the model stopped for an unknown reason: \"{o}\""),
    }
    let mut blocks = v["content"].as_array().context("the model sent no content")?.clone();
    let text = blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("");
    let mut calls = vec![];
    for b in blocks.iter_mut().filter(|b| stop == "tool_use" && b["type"] == "tool_use") {
        let args = if b["input"].is_object() { Ok(b["input"].clone()) } else { Err("the arguments are not a JSON object".to_string()) };
        if args.is_err() { b["input"] = json!({}); } // the server takes back objects only
        calls.push(ToolCall { id: b["id"].as_str().unwrap_or("").into(), name: b["name"].as_str().unwrap_or("").into(), args });
    }
    let (u, n) = (&v["usage"], |v: &Value| v.as_u64().unwrap_or(0));
    let cached = n(&u["cache_read_input_tokens"]);
    let usage = Usage { input: n(&u["input_tokens"]) + n(&u["cache_creation_input_tokens"]) + cached, output: n(&u["output_tokens"]), cached, requests: 1 };
    Ok(Turn { text, calls, message: json!({ "role": "assistant", "content": blocks }), usage })
}

#[derive(Default)]
pub(crate) struct Events { blocks: Vec<Value>, json: Vec<String>, stop: Value, details: Value, usage: Value, ended: bool }
impl Stream for Events {
    fn add(&mut self, v: &Value) -> Result<String, String> {
        let i = (v["index"].as_u64().unwrap_or(0) as usize).min(1000);
        if v.get("index").is_some() { while self.blocks.len() <= i { self.blocks.push(Value::Null); self.json.push(String::new()); } }
        match v["type"].as_str().unwrap_or("") {
            "message_start" => self.usage = v["message"]["usage"].clone(),
            "content_block_start" if v.get("index").is_some() => self.blocks[i] = v["content_block"].clone(),
            "content_block_delta" if v.get("index").is_some() => {
                let d = &v["delta"];
                let s = |k: &str| d[k].as_str().unwrap_or("");
                match s("type") {
                    "text_delta" => { append(&mut self.blocks[i]["text"], s("text")); return Ok(s("text").into()); }
                    "input_json_delta" => self.json[i].push_str(s("partial_json")),
                    "thinking_delta" => append(&mut self.blocks[i]["thinking"], s("thinking")),
                    "signature_delta" => append(&mut self.blocks[i]["signature"], s("signature")),
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(d) = v["delta"].as_object() { self.stop = d.get("stop_reason").cloned().unwrap_or_default(); self.details = d.get("stop_details").cloned().unwrap_or_default(); }
                for (k, n) in v["usage"].as_object().into_iter().flatten().filter(|(_, n)| !n.is_null()) { self.usage[k] = n.clone(); }
            }
            "message_stop" => self.ended = true,
            _ => {}
        }
        Ok(String::new())
    }
    fn ended(&self) -> bool { self.ended }
    fn finish(mut self: Box<Self>) -> Value {
        // Broken JSON stays a string, so `parse` can report it
        for (b, j) in self.blocks.iter_mut().zip(&self.json) { if !j.is_empty() { b["input"] = serde_json::from_str(j).unwrap_or_else(|_| j.as_str().into()); } }
        self.blocks.retain(|b| !b.is_null());
        json!({ "content": self.blocks, "stop_reason": self.stop, "stop_details": self.details, "usage": self.usage })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_an_answer() {
        let content = json!([{ "type": "thinking", "thinking": "", "signature": "s" }, { "type": "text", "text": "ok" }, { "type": "tool_use", "id": "1", "name": "click", "input": { "node": 4 } }]);
        let t = parse(&json!({ "stop_reason": "tool_use", "content": content, "usage": { "input_tokens": 1, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 2, "output_tokens": 3 } })).unwrap();
        assert_eq!((t.text.as_str(), t.calls.len(), &t.message["content"]), ("ok", 1, &content));
        assert_eq!(t.usage, Usage { input: 8, output: 3, cached: 5, requests: 1 });
        for stop in ["refusal", "max_tokens", "schema_enforcement_failed", ""] { assert!(parse(&json!({ "stop_reason": stop, "content": content })).is_err(), "{stop}"); }
    }
    #[test]
    fn broken_arguments_do_not_run_the_tool() {
        let mut e = Box::new(Events::default());
        for v in [json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "1", "name": "goto", "input": {} } }), json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": "{\"url\":" } }),
            json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" } }), json!({ "type": "message_stop" })] { e.add(&v).unwrap(); }
        assert!(e.ended());
        let t = parse(&e.finish()).unwrap();
        assert!(t.calls[0].args.is_err());
        assert_eq!(t.message["content"][0]["input"], json!({}));
    }
}
