//! OpenAI Responses API. Nothing is stored on the server: the whole conversation goes out with every request,
//! reasoning items included, exactly as they came.
use crate::llm::{Stream, Tool, ToolCall, ToolResult, Tuning, Turn, Usage, arguments, trim_old};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

pub(crate) fn body(model: &str, system: &str, history: &[Value], tools: &[Tool], tuning: &Tuning) -> Value {
    // One turn of the model is a list of items
    let mut input: Vec<Value> = history.iter().flat_map(|m| match m { Value::Array(items) => items.clone(), m => vec![m.clone()] }).collect();
    trim_old(input.iter_mut().filter(|i| i["type"] == "function_call_output").map(|i| &mut i["output"]).collect());
    let mut b = json!({
        "model": model, "instructions": system, "input": input, "store": false,
        // Strict mode would make every optional argument required
        "tools": tools.iter().map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.schema, "strict": false })).collect::<Vec<_>>(),
    });
    if let Some(t) = tuning.temperature { b["temperature"] = t.into(); }
    if let Some(e) = &tuning.effort { b["reasoning"] = json!({ "effort": e }); }
    if tuning.stream { b["stream"] = true.into(); }
    b
}
pub(crate) fn results(results: Vec<ToolResult>) -> Vec<Value> {
    results.into_iter().map(|r| json!({ "type": "function_call_output", "call_id": r.id, "output": r.text })).collect()
}
pub(crate) fn parse(v: &Value) -> Result<Turn> {
    match v["status"].as_str().unwrap_or("completed") {
        "completed" => {}
        "incomplete" => match v["incomplete_details"]["reason"].as_str().unwrap_or("no reason given") {
            "max_output_tokens" => bail!("the model's answer was cut off at the length limit"),
            "content_filter" => bail!("the provider's content filter stopped the answer"),
            o => bail!("the answer is incomplete: {o}"),
        },
        s => bail!("the provider failed: {}", v["error"]["message"].as_str().unwrap_or(s)),
    }
    let items = v["output"].as_array().context("the model sent no output")?;
    let (mut text, mut calls) = (String::new(), vec![]);
    for i in items {
        match i["type"].as_str().unwrap_or("") {
            "message" => for c in i["content"].as_array().into_iter().flatten() {
                if c["type"] == "refusal" { bail!("the model declined this request: {}", c["refusal"].as_str().unwrap_or("no reason given")); }
                text.push_str(c["text"].as_str().unwrap_or(""));
            },
            "function_call" => calls.push(ToolCall { id: i["call_id"].as_str().unwrap_or("").into(), name: i["name"].as_str().unwrap_or("").into(), args: arguments(&i["arguments"]) }),
            _ => {}
        }
    }
    let (u, n) = (&v["usage"], |v: &Value| v.as_u64().unwrap_or(0));
    let usage = Usage { input: n(&u["input_tokens"]), output: n(&u["output_tokens"]), cached: n(&u["input_tokens_details"]["cached_tokens"]), requests: 1 };
    Ok(Turn { text, calls, message: items.clone().into(), usage })
}

#[derive(Default)]
pub(crate) struct Events { items: std::collections::BTreeMap<u64, Value>, last: Value }
impl Stream for Events {
    fn add(&mut self, v: &Value) -> Result<String, String> {
        match v["type"].as_str().unwrap_or("") {
            "response.output_text.delta" => return Ok(v["delta"].as_str().unwrap_or("").into()),
            "response.output_item.done" => { self.items.insert(v["output_index"].as_u64().unwrap_or(self.items.len() as u64), v["item"].clone()); }
            "response.completed" | "response.incomplete" | "response.failed" => self.last = v["response"].clone(),
            "error" => return Err(format!("the provider failed: {}", v["message"].as_str().unwrap_or("no reason given"))),
            _ => {}
        }
        Ok(String::new())
    }
    fn ended(&self) -> bool { !self.last.is_null() }
    fn finish(mut self: Box<Self>) -> Value {
        if self.last["output"].as_array().is_none_or(Vec::is_empty) { self.last["output"] = self.items.into_values().collect(); }
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_turn_goes_back_as_it_came() {
        let output = json!([{ "type": "reasoning", "id": "r", "summary": [], "encrypted_content": "e" }, { "type": "function_call", "id": "f", "call_id": "c", "name": "goto", "arguments": "{\"url\":\"u\"}" }, { "type": "function_call", "call_id": "d", "name": "goto", "arguments": "{bad" }]);
        let t = parse(&json!({ "status": "completed", "output": output, "usage": { "input_tokens": 9, "output_tokens": 2, "input_tokens_details": { "cached_tokens": 4 } } })).unwrap();
        assert_eq!((t.calls[0].id.as_str(), t.calls[0].args.as_ref().unwrap()["url"].as_str(), t.calls[1].args.is_err()), ("c", Some("u"), true));
        assert_eq!(t.usage, Usage { input: 9, output: 2, cached: 4, requests: 1 });
        let b = body("m", "s", &[json!({ "role": "user", "content": "hi" }), t.message], &[], &Tuning::default());
        assert_eq!(b["input"].as_array().unwrap()[1..], output.as_array().unwrap()[..]);
        assert_eq!(b["store"], false);
    }
    #[test]
    fn unfinished_answers_are_errors() {
        for (v, want) in [(json!({ "status": "incomplete", "incomplete_details": { "reason": "max_output_tokens" }, "output": [] }), "length limit"), (json!({ "status": "failed", "error": { "message": "boom" } }), "boom"),
            (json!({ "status": "completed", "output": [{ "type": "message", "content": [{ "type": "refusal", "refusal": "no way" }] }] }), "declined")] { assert!(parse(&v).err().unwrap().to_string().contains(want), "{want}"); }
    }
    #[test]
    fn items_come_from_the_events_when_the_last_one_has_none() {
        let mut e = Box::new(Events::default());
        assert_eq!(e.add(&json!({ "type": "response.output_text.delta", "delta": "hé" })).unwrap(), "hé");
        e.add(&json!({ "type": "response.output_item.done", "output_index": 0, "item": { "type": "message", "content": [{ "type": "output_text", "text": "hé" }] } })).unwrap();
        assert!(!e.ended());
        e.add(&json!({ "type": "response.completed", "response": { "status": "completed", "output": [] } })).unwrap();
        assert!(e.ended());
        assert_eq!(parse(&e.finish()).unwrap().text, "hé");
        assert!(Events::default().add(&json!({ "type": "error", "message": "busy" })).unwrap_err().contains("busy"));
    }
}
