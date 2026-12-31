//! The LP domain: page reading and acting by node, made for agents. Node ids are the backend node ids of the DOM domain.
use super::{lp_settings::{invalid, named}, *};
mod nodes;

fn has_node(p: &Value) -> bool { ["nodeId", "backendNodeId", "objectId"].iter().any(|k| p.get(k).is_some_and(|v| !v.is_null())) }
/// How long to wait: a page that is still loading gets more time.
fn patience(p: &Value, loaded: bool) -> Res<Duration> {
    match p.get("timeout") { None => Ok(Duration::from_millis(if loaded { 5000 } else { 15_000 })), Some(v) => v.as_u64().map(|n| Duration::from_millis(n.min(86_400_000))).ok_or_else(|| invalid("timeout: milliseconds expected")) }
}

const FORMS: &str = "(() => { const els = [], ref = e => els.push(e) - 1; const forms = [...document.forms].map(f => {
  const text = e => (e.innerText ?? e.textContent).trim().replace(/\\s+/g, ' ');
  const all = [...f.elements].filter(e => !['fieldset', 'output', 'object'].includes(e.localName));
  const isSubmit = e => e.type === 'submit' || e.type === 'image';
  return { ref: ref(f), id: f.id, name: f.getAttribute('name') || '', action: f.action, method: f.method,
    fields: all.filter(e => !isSubmit(e) && e.type !== 'button' && e.type !== 'reset').map(e => {
      const o = { ref: ref(e), tag: e.localName, type: e.type, name: e.name, id: e.id, value: e.type === 'password' ? '' : e.value, label: e.getAttribute('aria-label') || [...(e.labels || [])].map(text).join(' '),
        placeholder: e.getAttribute('placeholder') || '', required: !!e.required, disabled: !!e.disabled, readOnly: !!e.readOnly };
      if (e.type === 'checkbox' || e.type === 'radio') o.checked = e.checked;
      if (e.localName === 'select') o.options = [...e.options].map(x => ({ value: x.value, text: text(x), selected: x.selected }));
      return o; }),
    submit: all.filter(isSubmit).map(e => ({ ref: ref(e), text: e.localName === 'input' ? e.value : text(e), name: e.name })) };
}); return { forms, els }; })()";
const VISIBLE: &str = "function(){const c=getComputedStyle(this);if(c.visibility!=='visible')return false;for(let p=this;p instanceof Element;p=p.parentElement)if(getComputedStyle(p).display==='none')return false;return true}";
/// Replaces `ref` numbers from a page script by node ids.
fn swap_refs(v: &mut Value, ids: &[u64]) {
    match v {
        Value::Object(o) => {
            if let Some(i) = o.remove("ref").and_then(|r| r.as_u64()).and_then(|r| ids.get(r as usize)) { o.insert("backendNodeId".into(), json!(i)); }
            for x in o.values_mut() { swap_refs(x, ids); }
        }
        Value::Array(a) => for x in a { swap_refs(x, ids); },
        _ => {}
    }
}

pub(super) async fn cmd(srv: &Server, t: &Arc<Tgt>, m: &str, p: &Value) -> Res {
    let ok = json!({});
    let ep = t.epoch();
    Ok(match m {
        "LP.getMarkdown" => json!({ "markdown": nodes::dump(srv, t, p, "markdown").await? }),
        "LP.dump" => { let kind = s(p, "format").unwrap_or("html"); json!({ "format": kind, "content": nodes::dump(srv, t, p, kind).await? }) }
        "LP.getSemanticTree" => nodes::semantic_tree(t, p).await?,
        "LP.getStructuredData" => { let d = t.page.dump(DumpFormat::StructuredData, Default::default()).await?; json!({ "structuredData": serde_json::from_str::<Value>(&d).map_err(|e| err(e.to_string()))? }) }
        "LP.getInteractiveElements" => nodes::interactive_elements(t, p).await?,
        "LP.getNodeDetails" => {
            let n = nodes::node(t, p).await?;
            let live = t.page.live_for(n).await?;
            let mut v = t.page.with_node(n, move |v, n| {
                let d = &*v.doc;
                if !d.is_element(n) { return None; }
                let mut role = None;
                let mut name = None;
                let mut stack = vec![rl_dom::output::semantic_tree(d)];
                while let Some(x) = stack.pop() {
                    if x["nodeId"] == json!(n) { role = x.get("role").cloned(); name = x.get("name").cloned(); break; }
                    if let Some(l) = x["children"].as_array() { stack.extend(l.iter().cloned()); }
                }
                let attrs: Map<String, Value> = d.attrs(n).iter().map(|a| (a.name.local.to_string(), json!(&*a.value))).collect();
                let rect = rl_engine::layout_provider().and_then(|l| l.rects(v).get(&n).copied());
                let d = &*v.doc;
                Some(json!({ "backendNodeId": enc_node(ep, n), "tag": d.tag(n), "role": role, "name": name, "attributes": attrs, "text": squash(&d.text_content(n)).chars().take(1000).collect::<String>(),
                    "interactive": rl_dom::output::interactive_elements_in(d, n, Some(&live)).first().is_some_and(|e| e.id == n), "childCount": d.children(n).filter(|c| d.is_element(*c)).count(),
                    "rect": rect.map(|r| json!({ "x": r[0], "y": r[1], "width": r[2], "height": r[3] })) }))
            }).await?.ok_or_else(|| err("The node is not an element"))?;
            crate::cdp::shift(&mut v, crate::cdp::base_of(n));
            if crate::cdp::base_of(n) != 0 && !v["rect"].is_null() { let r = t.page.node_rect(n).await?; v["rect"] = json!({ "x": r[0], "y": r[1], "width": r[2], "height": r[3] }); }
            v["visible"] = t.call_value(n, VISIBLE, vec![]).await?;
            v["value"] = t.call_value(n, "function(){return this.type==='password'?null:typeof this.value==='string'?this.value:null}", vec![]).await?;
            json!({ "nodeDetails": v })
        }
        "LP.detectForms" => {
            let eval = RuntimeCmd::Evaluate { expression: FORMS.into(), return_by_value: false, await_promise: false, world: MAIN_WORLD };
            let r = t.page.runtime(eval).await?;
            let list = match s(&r["result"], "objectId") { Some(o) if r.get("exceptionDetails").is_none_or(Value::is_null) => o.to_string(), _ => return Err(err(format!("Reading the forms failed: {}", r["exceptionDetails"]["text"]))) };
            let call = |f: &str, arg: Value, by_value| t.page.runtime(RuntimeCmd::CallFunctionOn { function: f.into(), this: Some(list.clone()), args: vec![arg], return_by_value: by_value, await_promise: false, world: MAIN_WORLD });
            let mut forms = call("function(){return this.forms}", json!({ "value": 0 }), true).await?["result"]["value"].clone();
            let count = call("function(){return this.els.length}", json!({ "value": 0 }), true).await?["result"]["value"].as_u64().unwrap_or(0);
            let mut ids = vec![];
            for i in 0..count {
                let o = call("function(i){return this.els[i]}", json!({ "value": i }), false).await?;
                let oid = s(&o["result"], "objectId").ok_or_else(|| err("A form field is gone"))?.to_string();
                ids.push(enc_node(ep, t.node_for(&oid).await?));
                let _ = t.page.runtime(RuntimeCmd::ReleaseObject { object_id: oid }).await;
            }
            let _ = t.page.runtime(RuntimeCmd::ReleaseObject { object_id: list.clone() }).await;
            swap_refs(&mut forms, &ids);
            json!({ "forms": forms })
        }
        "LP.getPageStatus" => {
            let ready = t.page.eval("document.readyState").await?;
            let (url, title) = (t.page.url().await?, t.page.title().await?);
            let st = lock(&t.st);
            let doc = st.reqs.values().filter(|r| r.kind == "Document" && r.loader == st.loader).last().and_then(|r| r.resp.as_ref());
            json!({ "url": url, "title": title, "readyState": ready, "httpStatus": doc.and_then(|r| r.get("status")), "mimeType": doc.and_then(|r| r.get("mimeType")), "pendingRequests": st.inflight.len(), "networkIdle": st.inflight.is_empty() })
        }
        // Preferences from robots.txt, known only when that file is obeyed
        "LP.getContentSignal" => {
            let l = t.page.content_signals().await?;
            json!({ "available": l.is_some(), "contentSignals": l.unwrap_or_default().into_iter().map(|(n, v)| json!({ "name": n, "value": v })).collect::<Vec<_>>() })
        }
        "LP.clickNode" => { let n = nodes::node(t, p).await?; t.page.click(rl_engine::Target::Node(n)).await?; ok }
        "LP.fillNode" => nodes::fill(t, p).await?,
        "LP.scrollNode" => nodes::scroll(t, p).await?,
        "LP.waitForSelector" => {
            let css = s(p, "selector").ok_or_else(|| invalid("selector: string value expected"))?;
            match t.page.wait_for_selector(css, patience(p, t.has_fired("load"))?).await {
                Ok(n) => json!({ "backendNodeId": enc_node(t.epoch(), n) }),
                Err(e) => { let e = e.to_string(); return Err(if e.starts_with("timed out") { named("InternalError", e) } else if e.starts_with("page ") { err(e) } else { invalid(e) }); }
            }
        }
        "LP.waitUntil" => {
            // "state" is the older name of the parameter here
            let name = s(p, "until").or(s(p, "state")).ok_or_else(|| invalid("until: string value expected"))?;
            let state = match name {
                "domcontentloaded" => WaitUntil::DomContentLoaded, "load" => WaitUntil::Load, "networkalmostidle" => WaitUntil::NetworkAlmostIdle, "networkidle" => WaitUntil::NetworkIdle, "settled" => WaitUntil::Settled, "done" => WaitUntil::Done,
                _ => return Err(invalid(format!("until: {name} is not one of load, domcontentloaded, networkalmostidle, networkidle, settled, done"))),
            };
            let time = patience(p, t.has_fired("load"))?;
            if !t.page.wait_state(state, time).await? { return Err(named("Timeout", format!("the page did not reach {name} in {} ms", time.as_millis()))); }
            // the events of this state go out before the answer
            let event = if state == WaitUntil::DomContentLoaded { "DOMContentLoaded" } else { "load" };
            for _ in 0..100 { if t.has_fired(event) { break; } tokio::time::sleep(Duration::from_millis(1)).await; }
            ok
        }
        // Answers the open dialog. When there is none: the answer for the next one, also after a navigation, and only for that one.
        "LP.handleJavaScriptDialog" => {
            let accept = p.get("accept").and_then(Value::as_bool).ok_or_else(|| bad("accept: boolean value expected"))?;
            let text = match p.get("promptText") { None | Some(Value::Null) => None, Some(Value::String(x)) => Some(x.clone()), _ => return Err(bad("promptText: string value expected")) };
            if t.page.open_dialog().is_none() || !t.page.answer_dialog(accept, text.clone()) { t.page.next_dialog(accept, text); }
            ok
        }
        _ => return Err(no_method(m)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nodes_inside_an_iframe() {
        rl_engine::set_layout_provider(Box::new(rl_layout::Provider));
        let srv = Server::new(Some(Browser::new(rl_engine::BrowserConfig { workers: 1, ..Default::default() }).unwrap()));
        let t = srv.create_target(None, "about:blank", None, None).await.unwrap();
        let html = r#"<input value="main"><iframe srcdoc="<section style='height:100px;overflow:auto'><input value='nested'><button onclick='this.textContent=123'>Press</button><div style='height:900px'></div></section>"></iframe>"#;
        t.page.goto("https://example.org/", NavOptions { html: Some(html.into()), ..Default::default() }).await.unwrap();
        let frame = t.page.frames().await.unwrap().into_iter().find(|f| f.parent.is_some()).unwrap();
        let n = t.page.with_frame_view(frame.id, |v| v.doc.find_tag("section")).await.unwrap();
        let id = enc_node(t.epoch(), frame.base + n);
        let root = json!({"backendNodeId":id});
        let r = cmd(&srv, &t, "LP.getInteractiveElements", &root).await.unwrap();
        let input = &r["elements"][0]["backendNodeId"];
        assert_eq!(r["elements"][0]["value"], "nested", "{r}");
        cmd(&srv, &t, "LP.fillNode", &json!({"backendNodeId":input, "text":"new"})).await.unwrap();
        let details = cmd(&srv, &t, "LP.getNodeDetails", &json!({"backendNodeId":input})).await.unwrap();
        assert_eq!(details["nodeDetails"]["value"], "new", "{details}");
        assert_eq!(details["nodeDetails"]["backendNodeId"], *input);
        let tree = cmd(&srv, &t, "LP.getSemanticTree", &root).await.unwrap();
        assert!(tree.to_string().contains(&input.to_string()), "{tree}");
        for format in ["html", "png", "pdf"] {
            let r = cmd(&srv, &t, "LP.dump", &json!({"backendNodeId":id, "format":format})).await.unwrap();
            let content = r["content"].as_str().unwrap();
            assert!(match format { "html" => content.contains("Press"), "png" => content.starts_with("iVBOR"), _ => content.starts_with("JVBER") });
        }
        let scroll = cmd(&srv, &t, "LP.scrollNode", &json!({"backendNodeId":id, "y":30})).await.unwrap();
        assert_eq!(scroll["backendNodeId"], id, "{scroll}");
        assert_eq!(scroll["y"], 30);
        let button = &r["elements"][1]["backendNodeId"];
        cmd(&srv, &t, "LP.clickNode", &json!({"backendNodeId":button})).await.unwrap();
        let details = cmd(&srv, &t, "LP.getNodeDetails", &json!({"backendNodeId":button})).await.unwrap();
        assert_eq!(details["nodeDetails"]["text"], "123", "{details}");
    }
    #[test]
    fn waiting_time() {
        let ms = |p: Value, loaded| patience(&p, loaded).map(|d| d.as_millis()).ok();
        assert_eq!([ms(json!({}), true), ms(json!({}), false), ms(json!({ "timeout": 7 }), false), ms(json!({ "timeout": "7" }), true), ms(json!({ "timeout": -1 }), true)], [Some(5000), Some(15_000), Some(7), None, None]);
    }
}
