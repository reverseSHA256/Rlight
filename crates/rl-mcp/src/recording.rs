//! Convert MCP actions to replayable script steps.
use crate::tools::{BrowserHost, Group, Session, callable, find, full_url, has_text, WAITS};
use rl_dom::NodeId;
use rl_engine::{Page, Target};
use serde_json::{Value, json};

/// "s1e42" or a CSS selector
pub(crate) fn place(s: &str) -> Value { if s.trim_start_matches('@').strip_prefix('s').and_then(|r| r.split_once('e')).is_some_and(|(a, b)| a.parse::<u64>().is_ok() && b.parse::<u64>().is_ok()) { json!({"ref": s}) } else { json!({"selector": s}) } }

/// The call as script steps, with selectors instead of refs.
pub async fn steps(h: &BrowserHost, g: &Group, s: &Session, name: &str, a: &Value) -> Vec<(&'static str, Value)> {
    let op = match name {
        "goto" | "browser_navigate" => return a["url"].as_str().map(|u| { let mut v = json!({"url": full_url(u)}); if let Some(c) = a["wait_for"].as_str() { v["waitFor"] = c.into() } ("goto", v) }).into_iter().collect(),
        "browser_click" | "click" => "click",
        "browser_fill" | "fill" => "fill", "browser_type" => "type", "browser_press_key" => "press", "browser_select_option" => "select",
        "check" => "check", "hover" => "hover", "extract" => "extract", "cookie_banner" => return vec![("cookieBanner", json!({"action": a["action"]}))], "back" => "back", "forward" => "forward", "reload" => "reload",
        "call_page_tool" => return a["name"].as_str().map(|n| ("callPageTool", json!({"name": n, "arguments": if a["arguments"].is_null() { json!({}) } else { a["arguments"].clone() }}))).into_iter().collect(),
        "drag" => { let [f, t] = crate::tools::ends(a); return match (located(h, s, &f).await, located(h, s, &t).await) { (Some(f), Some(t)) => vec![("drag", json!({"from": f, "to": t}))], _ => not_recorded(name) } }
        "scroll" => { let mut v = located(h, s, a).await.unwrap_or(json!({})); v["dx"] = a["dx"].as_f64().unwrap_or(0.0).into(); v["dy"] = a["dy"].as_f64().unwrap_or(if a["dx"].is_null() { 600.0 } else { 0.0 }).into(); return vec![("scroll", v)] }
        "fill_form" => {
            let mut l = vec![];
            for f in a["fields"].as_array().into_iter().flatten() {
                let Some(mut v) = located(h, s, f).await else { continue };
                let css = v["selector"].as_str().unwrap_or("").to_string();
                let select = match find(&s.page, &css).await { Ok(n) => s.page.with_view(move |v| v.doc.tag(n) == "select").await.unwrap_or(false), _ => false };
                let val = &f["value"];
                l.push(if val.is_boolean() { v["checked"] = val.clone(); ("check", v) } else if select { v["values"] = if val.is_array() { val.clone() } else { json!([plain(val)]) }; ("select", v) } else { v["value"] = plain(val).into(); ("fill", v) });
            }
            if let Some(b) = a["submit"].as_str() { if let Some(v) = located(h, s, &place(b)).await { l.push(("click", v)); } }
            return l;
        }
        "browser_evaluate" => {
            let js = callable(a["expression"].as_str().unwrap_or(""));
            // Kept results are not there in a replay
            if js.contains("saved") && !g.saved.lock().unwrap().is_empty() { return not_recorded(name); }
            return vec![("evaluate", json!({"expression": js}))];
        }
        "browser_wait_for" => {
            let mut l = vec![];
            if let Some(n) = a["time"].as_f64() { l.push(("waitForTimeout", json!({"ms": n.clamp(0.0, 300.0) * 1000.0}))); }
            for k in WAITS {
                let Some(x) = a[k].as_str() else { continue };
                let (op, mut v) = match k {
                    "load_state" => ("waitForLoadState", json!({"state": x})), "selector" => ("waitForSelector", json!({"selector": x})), "function" => ("waitForFunction", json!({"expression": callable(x)})),
                    _ => ("waitForFunction", json!({"expression": has_text(x, k == "text_gone")})),
                };
                if !a["timeout"].is_null() { v["timeout"] = a["timeout"].clone(); }
                l.push((op, v));
            }
            return l;
        }
        "set_cookie" => {
            let mut v = a.clone();
            if let Some(o) = v.as_object_mut() { o.remove("session"); }
            if let Some(u) = a["url"].as_str() { v["url"] = full_url(u).into(); }
            return vec![("setCookie", v)];
        }
        "clear_cookies" if a["name"].is_null() && a["domain"].is_null() => return vec![("clearCookies", json!({}))],
        "tab_close" if a["tab"].is_null() => return vec![("close", json!({}))],
        // login, tab_new and popup_follow write their own steps
        "clear_cookies" | "tab_close" | "storage_import" | "run" => return not_recorded(name),
        _ => return vec![],
    };
    let mut v = located(h, s, a).await.unwrap_or(json!({}));
    for k in ["value", "text", "key", "checked", "schema", "button", "double"] { if !a[k].is_null() { v[k] = a[k].clone(); } }
    if let ("back" | "forward" | "reload", Some(c)) = (op, a["wait_for"].as_str()) { v["waitFor"] = c.into() }
    if !a["values"].is_null() { v["values"] = if a["values"].is_array() { a["values"].clone() } else { json!([a["values"]]) }; }
    let mut l = vec![(op, v)];
    if a["submit"] == true { l.push(("press", json!({"key": "Enter"}))); }
    l
}
fn not_recorded(tool: &str) -> Vec<(&'static str, Value)> { vec![("note", format!("not recorded: {tool}").into())] }
/// Where a replay finds this element again.
pub(crate) async fn at(p: &Page, n: NodeId) -> Option<Value> {
    // A selector would look in the main document, so elements of frames are recorded by their place.
    if n > 0xff_ffff {
        let (r, at) = (p.node_rect(n).await.ok()?, p.with_view(|v| v.scroll).await.ok()?);
        return Some(json!({"x": f64::from(r[0] + r[2] / 2.0) - at.0, "y": f64::from(r[1] + r[3] / 2.0) - at.1}))
    }
    Some(json!({"selector": p.with_view(move |v| rl_agent::css_path(v.doc, n)).await.ok()??}))
}
async fn located(h: &BrowserHost, s: &Session, a: &Value) -> Option<Value> {
    Some(match h.target(s, a).await.ok()?? {
        Target::Node(n) => at(&s.page, n).await?,
        Target::Selector(c) => json!({"selector": c}),
        Target::Point(x, y) => json!({"x": x, "y": y}),
    })
}
pub(crate) fn plain(v: &Value) -> String { v.as_str().map_or_else(|| v.to_string(), String::from) }
