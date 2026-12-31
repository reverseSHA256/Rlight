//! The WebMCP domain: tools a page registers through `document.modelContext`. Their texts are written by the page.
use super::*;

fn number(p: &Value, k: &str) -> Res<Option<u64>> {
    match p.get(k) { None | Some(Value::Null) => Ok(None), Some(v) => v.as_str().and_then(|s| s.parse().ok()).map(Some).ok_or_else(|| bad(format!("Invalid parameters: {k} is not known"))) }
}
/// Child frames are not targets of their own here, so their tools belong to the page's frame.
fn tool_json(fid: &str, t: &PageTool) -> Value {
    let mut v = json!({ "toolId": t.id.to_string(), "name": t.name, "description": t.description, "frameId": fid });
    if let Some(s) = &t.input_schema { v["inputSchema"] = s.clone(); }
    if let Some(s) = &t.output_schema { v["outputSchema"] = s.clone(); }
    let on: Map<String, Value> = [("readOnlyHint", "readOnly"), ("untrustedContentHint", "untrustedContent"), ("consequentialHint", "consequential"), ("debugging", "debugging")].iter()
        .filter(|(k, _)| t.annotations.as_ref().is_some_and(|a| a[*k] == true)).map(|(_, n)| (n.to_string(), json!(true))).collect();
    if !on.is_empty() { v["annotations"] = Value::Object(on); }
    v
}
pub(super) async fn cmd(x: &Arc<Sess>, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
    let ok = json!({});
    Ok(match m {
        "WebMCP.enable" => {
            if std::mem::replace(&mut lock(&x.flags).webmcp, true) { return Ok(ok); }
            let l = t.page.tools().await?;
            if !l.is_empty() { x.event("WebMCP.toolsAdded", json!({ "tools": l.iter().map(|i| tool_json(&t.id, i)).collect::<Vec<_>>() })); }
            ok
        }
        "WebMCP.disable" => { lock(&x.flags).webmcp = false; ok }
        "WebMCP.invokeTool" => {
            if need(p, "frameId")? != t.id { return Err(err("No frame for given id found")); }
            let (id, name) = (number(p, "toolId")?, s(p, "toolName"));
            if id.is_some() == name.is_some() { return Err(bad("Give either toolId or toolName")); }
            let input = p.get("input").filter(|v| v.is_object()).cloned().ok_or_else(|| bad("Invalid parameters: input: object expected"))?;
            json!({ "invocationId": t.page.prepare_tool(id, name.unwrap_or(""), input).await?.to_string() })
        }
        "WebMCP.cancelInvocation" => {
            let id = number(p, "invocationId")?.ok_or_else(|| bad("Invalid parameters: invocationId: string value expected"))?;
            if !t.page.cancel_tool(id).await? { return Err(err("No running invocation with given id found")); }
            ok
        }
        _ => return Err(no_method(m)),
    })
}
/// The tool starts after the client has the answer with the invocation id.
pub(super) async fn answered(x: &Sess, method: &str, r: &Res) {
    if method != "WebMCP.invokeTool" { return; }
    if let (Some(t), Some(id)) = (x.tgt(), r.as_ref().ok().and_then(|v| s(v, "invocationId")).and_then(|i| i.parse().ok())) { let _ = t.page.run_tool(id).await; }
}
pub(super) fn event(t: &Arc<Tgt>, e: &PageEvent) {
    let send = |m: &str, p: Value| t.emit(|f| f.webmcp, m, p); let fid = &t.id;
    match e {
        PageEvent::ToolsAdded { tools } => send("WebMCP.toolsAdded", json!({ "tools": tools.iter().map(|i| tool_json(fid, i)).collect::<Vec<_>>() })),
        PageEvent::ToolsRemoved { tools } => send("WebMCP.toolsRemoved", json!({ "tools": tools.iter().map(|i| json!({ "toolId": i.id.to_string(), "name": i.name, "frameId": fid })).collect::<Vec<_>>() })),
        PageEvent::ToolInvoked { call, tool, name, input, .. } => send("WebMCP.toolInvoked", json!({ "invocationId": call.to_string(), "toolId": tool.to_string(), "toolName": name, "frameId": fid, "input": input })),
        PageEvent::ToolResponded { call, outcome } => {
            let mut v = json!({ "invocationId": call.to_string(), "status": outcome.status });
            if let Some(o) = &outcome.output { v["output"] = o.clone(); }
            if let Some(m) = &outcome.error { v["errorText"] = json!(m); }
            send("WebMCP.toolResponded", v);
        }
        _ => {}
    }
}
