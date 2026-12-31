//! Classic WebDriver over HTTP: `/session/{id}/...`. Works on the same session and pages as the BiDi connection.
use super::*;

const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";
const SHADOW: &str = "shadow-6066-11e4-a52e-4f735466cecf";

pub(super) struct State { window: Option<String>, script: Option<u64>, page_load: u64, implicit: u64, strategy: String, /** text for the open prompt */ typed: Option<String>,
    /// A classic session: a prompt stays open until the next command, which finds it with these rules; true = that command fails and says so.
    pub(super) on: bool, pub(super) prompts: [(Option<DialogRule>, bool); 4] }
impl Default for State { fn default() -> Self { State { window: None, script: Some(30_000), page_load: 300_000, implicit: 0, strategy: "normal".into(), typed: None, on: false, prompts: [(None, true); 4] } } }

pub(super) fn respond(r: Res<Value>) -> Response {
    let e = match r { Ok(v) => return Json(json!({ "value": v })).into_response(), Err(e) => e };
    // BiDi names that classic clients do not know
    let name = match e.0 { "no such node" => "stale element reference", "no such frame" => "no such window", n => n };
    let code = match name {
        "invalid argument" | "invalid selector" | "element not interactable" | "element click intercepted" | "invalid element state" | "invalid cookie domain" => 400,
        "no such element" | "stale element reference" | "no such window" | "no such alert" | "no such cookie" | "no such shadow root" | "invalid session id" | "unknown command" => 404,
        "unknown method" => 405,
        _ => 500,
    };
    http_error(StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR), name, &e.1)
}

/// JSON of a classic client -> BiDi LocalValue
fn to_local(v: &Value) -> Value {
    match v {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(_) => json!({ "type": "boolean", "value": v }),
        Value::Number(_) => json!({ "type": "number", "value": v }),
        Value::String(_) => json!({ "type": "string", "value": v }),
        Value::Array(a) => json!({ "type": "array", "value": a.iter().map(to_local).collect::<Vec<_>>() }),
        Value::Object(o) => match o.get(ELEMENT).or_else(|| o.get(SHADOW)) {
            Some(id) => json!({ "sharedId": id }),
            None => json!({ "type": "object", "value": o.iter().map(|(k, v)| json!([k, to_local(v)])).collect::<Vec<_>>() }),
        },
    }
}
/// BiDi RemoteValue -> the JSON a classic client expects
fn from_remote(v: &Value) -> Value {
    let x = &v["value"];
    match v["type"].as_str().unwrap_or("") {
        "string" | "boolean" | "bigint" | "date" => x.clone(),
        "number" => if x.is_number() { x.clone() } else { Value::Null },
        "array" | "set" | "nodelist" | "htmlcollection" => x.as_array().into_iter().flatten().map(from_remote).collect(),
        "object" | "map" => Value::Object(x.as_array().into_iter().flatten().filter_map(|p| {
            let k = p[0].as_str().map(String::from).or_else(|| p[0]["value"].as_str().map(String::from))?;
            Some((k, from_remote(&p[1])))
        }).collect()),
        "node" => json!({ (if x["nodeType"] == 11 { SHADOW } else { ELEMENT }): v["sharedId"] }),
        "undefined" | "null" => Value::Null,
        _ => json!({}),
    }
}
fn cookie_json(c: &Cookie) -> Value {
    let mut v = json!({ "name": c.name, "value": c.value, "domain": c.domain, "path": c.path, "httpOnly": c.http_only, "secure": c.secure });
    if let Some(e) = c.expires { v["expiry"] = json!(e as i64); }
    if let Some(s) = &c.same_site { v["sameSite"] = json!(s); }
    v
}

const FIND: &str = "function(how, what, root) {
  const r = root || document, text = a => (a.innerText ?? a.textContent).trim();
  if (how === 'css selector') return [...r.querySelectorAll(what)];
  if (how === 'tag name') return [...r.querySelectorAll('*')].filter(e => e.localName === what.toLowerCase() || what === '*');
  if (how === 'link text') return [...r.querySelectorAll('a')].filter(a => text(a) === what.trim());
  if (how === 'partial link text') return [...r.querySelectorAll('a')].filter(a => text(a).includes(what));
  const x = document.evaluate(what, r, null, 7, null), l = [];
  for (let i = 0; i < x.snapshotLength; i++) l.push(x.snapshotItem(i));
  return l;
}";
const VISIBLE: &str = "function() {
  if (!this.isConnected) return false;
  const e = ['OPTION', 'OPTGROUP'].includes(this.tagName) && this.closest('select') || this;
  const s = getComputedStyle(e);
  if (s.visibility === 'hidden' || s.visibility === 'collapse' || s.opacity === '0') return false;
  for (let p = e; p instanceof Element; p = p.parentElement) { const s = getComputedStyle(p); if (s.display === 'none' || s.opacity === '0') return false; }
  const r = e.getBoundingClientRect();
  return (r.width > 0 && r.height > 0) || [...e.children].some(c => { const q = c.getBoundingClientRect(); return q.width > 0 && q.height > 0; });
}";

/// What a person can read: nothing of an element that is not shown.
const TEXT: &str = "function() {
  const seen = e => e.checkVisibility({ visibilityProperty: true });
  if (this instanceof Element && !seen(this) && ![...this.querySelectorAll('*')].some(seen)) return '';
  return (this.innerText ?? this.textContent).trim();
}";

impl Session {
    /// Is this element still in the page? The number may be of another page, or made up.
    async fn known(&self, c: &Ctx, id: &str) -> Res<()> {
        let mut it = id.rsplitn(3, '.'); let form = it.next().is_some_and(|n| n.parse::<NodeId>().is_ok()) && it.next().is_some_and(|n| n.parse::<u64>().is_ok()) && it.next().is_some();
        let none = || E("no such element", format!("no element {id} was ever found")); let stale = || E("stale element reference", format!("the element {id} is no longer in the page"));
        if !form { return Err(none()); }
        c.node(id).map_err(|_| stale())?;
        match self.js(c, "function() { return this.isConnected }", Some(id), &[]).await { Ok(v) if v == true => Ok(()), Ok(_) => Err(stale()), Err(_) => Err(none()) }
    }
    fn window(&self) -> Res<Arc<Ctx>> {
        let i = self.inner.lock().unwrap();
        let c = match &i.classic.window { Some(w) => i.ctxs.values().find(|c| c.id == *w), None => i.ctxs.values().next() };
        c.cloned().ok_or_else(|| E("no such window", "the current window is closed; switch to another one".into()))
    }
    /// Runs a page function with JSON arguments; `this` is an element id.
    async fn js(&self, c: &Ctx, f: &str, this: Option<&str>, args: &[Value]) -> Res<Value> {
        let mut p = json!({ "functionDeclaration": f, "awaitPromise": true, "target": { "context": c.id }, "arguments": args.iter().map(to_local).collect::<Vec<_>>() });
        if let Some(t) = this { p["this"] = json!({ "sharedId": t }); }
        let r = self.call_function(&p).await?;
        if r["type"] == "exception" { return Err(E("javascript error", r["exceptionDetails"]["text"].as_str().unwrap_or("script error").into())); }
        Ok(from_remote(&r["result"]))
    }
    async fn find(&self, c: &Ctx, b: &Value, root: Option<&str>, many: bool) -> Res<Value> {
        let (how, what) = (need_str(b, "using")?, need_str(b, "value")?);
        if !matches!(how, "css selector" | "tag name" | "link text" | "partial link text" | "xpath") { return bad(format!("unknown location strategy {how}")); }
        let until = tokio::time::Instant::now() + Duration::from_millis(self.inner.lock().unwrap().classic.implicit);
        let args = [json!(how), json!(what), root.map_or(Value::Null, |r| json!({ ELEMENT: r }))];
        loop {
            let l = self.js(c, FIND, None, &args).await.map_err(|e| if e.0 == "javascript error" { E("invalid selector", format!("{what}: {}", e.1)) } else { e })?;
            if l.as_array().is_some_and(|l| !l.is_empty()) { return Ok(if many { l } else { l[0].clone() }); }
            if tokio::time::Instant::now() >= until { return if many { Ok(json!([])) } else { Err(E("no such element", format!("nothing matches {how} {what}"))) }; }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    /// Runs an input action. If it starts a navigation, waits for the new page as the page load strategy says.
    async fn act<T>(&self, c: &Ctx, job: impl std::future::Future<Output = Res<T>>) -> Res<Value> {
        let mut rx = c.page.events();
        job.await?;
        let (limit, strategy) = { let i = self.inner.lock().unwrap(); (i.classic.page_load, i.classic.strategy.clone()) };
        let mut started = false;
        let mut end = tokio::time::Instant::now() + Duration::from_millis(30);
        loop {
            match tokio::time::timeout_at(end, rx.recv()).await {
                Err(_) => return if started { Err(E("timeout", "the page did not load in time".into())) } else { Ok(Value::Null) },
                Ok(Err(RecvError::Lagged(_))) => {}
                Ok(Err(RecvError::Closed)) => return Ok(Value::Null),
                Ok(Ok(e)) => match &*e {
                    PageEvent::NavigationStarted { .. } if strategy != "none" => { started = true; end = tokio::time::Instant::now() + Duration::from_millis(limit); }
                    PageEvent::Navigated { url, loader_id } => c.commit(*loader_id, url),
                    PageEvent::Load if started => return Ok(Value::Null),
                    PageEvent::DomContentLoaded if started && strategy == "eager" => return Ok(Value::Null),
                    PageEvent::RequestFailed { .. } if started && c.page.eval("document.readyState").await.is_ok_and(|s| s == "complete") => return Ok(Value::Null),
                    _ => {}
                },
            }
        }
    }
    async fn open(self: &Arc<Self>, c: Arc<Ctx>, url: Option<String>) -> Res<Value> {
        let (limit, wait) = { let i = self.inner.lock().unwrap(); (i.classic.page_load, match i.classic.strategy.as_str() { "none" => "none", "eager" => "interactive", _ => "complete" }) };
        tokio::time::timeout(Duration::from_millis(limit), self.navigate(c, url, &json!(wait))).await.map_err(|_| E("timeout", "the page did not load in time".into()))??;
        Ok(Value::Null)
    }
    async fn history(&self, c: &Arc<Ctx>, back: bool) -> Res<Value> {
        let o = NavOptions { timeout: Duration::from_millis(self.inner.lock().unwrap().classic.page_load), ..nav_options(WaitUntil::Load) };
        let mut rx = c.page.events();
        if back { c.page.go_back(o).await? } else { c.page.go_forward(o).await? };
        while let Ok(e) = rx.try_recv() { if let PageEvent::Navigated { url, loader_id } = &*e { c.commit(*loader_id, url); } }
        Ok(Value::Null)
    }
    async fn send_keys(&self, c: &Ctx, id: &str, text: &str) -> Res<()> {
        let kind = self.js(c, "function() {
            if (this.localName === 'input' && this.type === 'file') return 'file';
            if (document.activeElement !== this) { this.focus(); try { const n = this.value.length; this.setSelectionRange(n, n); } catch {} }
            const a = document.activeElement;
            if (a === this && this.localName === 'input' && ['color', 'range'].includes(this.type)) return 'value';
            return a === this || a !== document.body && a?.contains(this) ? 'ok' : 'no';
        }", Some(id), &[]).await?;
        match kind.as_str() { Some("ok") => {} Some("value") => { c.page.fill(rl_engine::Target::Node(c.node(id)?), text).await.map_err(|e| E("invalid argument", e.to_string()))?; return Ok(()); } Some("file") => return self.choose_files(c, c.node(id)?, &text.split('\n').map(String::from).collect::<Vec<_>>()).await.map_err(|e| E(if e.0 == "unable to set file input" { "invalid argument" } else { e.0 }, e.1)), _ => return Err(E("element not interactable", "the element cannot be focused".into())) }
        let mut held: Vec<String> = vec![];
        for ch in text.chars() {
            let v = ch.to_string();
            if ch == '\u{e000}' { for k in held.drain(..).rev() { let (key, code, _) = key_info(&k); c.page.dispatch_key("keyup", &key, &code, None, 0).await?; } continue; }
            let (key, code, t) = key_info(&v);
            if matches!(&*key, "Shift" | "Control" | "Alt" | "Meta") {
                if let Some(i) = held.iter().position(|k| *k == v) { held.remove(i); c.page.dispatch_key("keyup", &key, &code, None, modifiers(&held)).await?; }
                else { held.push(v); c.page.dispatch_key("keydown", &key, &code, None, modifiers(&held)).await?; }
                continue;
            }
            let m = modifiers(&held);
            c.page.dispatch_key("keydown", &key, &code, t.as_deref().filter(|_| m & 7 == 0), m).await?;
            c.page.dispatch_key("keyup", &key, &code, None, m).await?;
        }
        for k in held.iter().rev() { let (key, code, _) = key_info(k); c.page.dispatch_key("keyup", &key, &code, None, 0).await?; }
        Ok(())
    }
    async fn click(&self, c: &Ctx, id: &str) -> Res<()> {
        let kind = self.js(c, "function() {
            if (this.localName === 'input' && this.type === 'file') return 'file';
            if (this.localName === 'option') {
                const s = this.closest('select');
                if (!s || s.disabled || this.disabled) return 'disabled';
                const was = this.selected; this.selected = s.multiple ? !was : true;
                if (this.selected !== was) { s.dispatchEvent(new Event('input', { bubbles: true })); s.dispatchEvent(new Event('change', { bubbles: true })); }
                return 'done';
            }
            this.scrollIntoView({ block: 'nearest' });
            const r = this.getBoundingClientRect();
            return r.width || r.height || this.children.length ? 'click' : 'empty';
        }", Some(id), &[]).await?;
        match kind.as_str() {
            Some("click") => c.page.click(rl_engine::Target::Node(c.node(id)?)).await.map_err(|e| { let s = e.to_string(); if s.contains(" is covered by ") { E("element click intercepted", s) } else { E("element not interactable", s) } }),
            Some("done") => Ok(()),
            Some("file") => bad("a click on a file field opens a window of the system; send the path as keys"),
            _ => Err(E("element not interactable", "the element has no size or is disabled".into())),
        }
    }
    async fn window_rect(&self, c: &Ctx) -> Res<Value> { let v = c.page.with_view(|v| v.viewport).await?; Ok(json!({ "x": 0, "y": 0, "width": v.width, "height": v.height })) }
    async fn resize(&self, c: &Ctx, w: u64, h: u64) -> Res<Value> {
        self.set_viewport(&json!({ "context": c.id, "viewport": { "width": w, "height": h } })).await?;
        self.window_rect(c).await
    }
    fn handles(&self) -> Value { self.inner.lock().unwrap().ctxs.values().map(|c| json!(c.id)).collect() }

    /// With unhandledPromptBehavior "ignore" an open prompt stops the page: only the alert and window commands work then,
    /// and a command that opened one is done.
    pub(super) async fn classic_command(self: &Arc<Self>, method: &str, path: &str, b: &Value) -> Res<Value> {
        let free = ["alert", "window", "timeouts", "cookie"].contains(&path.trim_matches('/').split('/').next().unwrap_or(""));
        let (ask, rules) = { let i = self.inner.lock().unwrap(); (asks(&i.prompts), i.classic.prompts) };
        let page = match self.window() { Ok(c) if !free && ask => c.page.clone(), _ => return self.classic(method, path, b).await };
        if let Some((kind, text)) = page.open_dialog() {
            let (rule, notify) = rules[prompt_kind(&kind)];
            if let Some(DialogRule::Accept | DialogRule::Dismiss) = rule { page.answer_dialog(rule == Some(DialogRule::Accept), None); if notify { return Err(E("unexpected alert open", text)); } } else { return Err(E("unexpected alert open", text)); }
        }
        tokio::select! { r = self.classic(method, path, b) => r, _ = page.dialog_opened() => Ok(Value::Null) }
    }
    fn alert(&self, c: &Ctx, method: &str, what: &str, b: &Value) -> Res<Value> {
        let Some((kind, message)) = c.page.open_dialog() else { return Err(E("no such alert", "no alert is open".into())) };
        let text = &mut self.inner.lock().unwrap().classic.typed;
        match (method, what) {
            ("GET", "text") => return Ok(json!(message)),
            ("POST", "text") => { let t = need_str(b, "text")?; if kind != "prompt" { return Err(E("element not interactable", format!("{kind} takes no text"))); } *text = Some(t.into()); return Ok(Value::Null); }
            ("POST", "accept" | "dismiss") => {}
            _ => return Err(E("unknown command", format!("{method} alert/{what}"))),
        }
        if c.page.answer_dialog(what == "accept", text.take()) { Ok(Value::Null) } else { Err(E("no such alert", "the alert is gone".into())) }
    }

    async fn classic(self: &Arc<Self>, method: &str, path: &str, b: &Value) -> Res<Value> {
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        // These work without an open window
        match (method, &parts[..]) {
            ("GET", ["timeouts"]) => { let i = self.inner.lock().unwrap(); return Ok(json!({ "script": i.classic.script, "pageLoad": i.classic.page_load, "implicit": i.classic.implicit })); }
            ("POST", ["timeouts"]) => {
                let ms = |k: &str| match &b[k] { Value::Null => Ok(None), v => v.as_u64().filter(|n| *n < 1 << 53).map(Some).ok_or_else(|| E("invalid argument", format!("bad timeout {k}"))) };
                let (script, load, implicit) = (ms("script")?, ms("pageLoad")?, ms("implicit")?);
                let mut i = self.inner.lock().unwrap();
                if b.get("script").is_some() { i.classic.script = script; }
                if let Some(x) = load { i.classic.page_load = x; }
                if let Some(x) = implicit { i.classic.implicit = x; }
                return Ok(Value::Null);
            }
            ("GET", ["window", "handles"]) => return Ok(self.handles()),
            ("POST", ["window"]) => { let c = self.ctx(need_str(b, "handle")?)?; self.inner.lock().unwrap().classic.window = Some(c.id.clone()); return Ok(Value::Null); }
            ("POST", ["window", "new"]) => { opt_str(b, "type")?; let c = self.create("default", None).await?; return Ok(json!({ "handle": c.id, "type": if b["type"] == "window" { "window" } else { "tab" } })); }
            _ => {}
        }
        let c = self.window()?;
        if let ["element", id, ..] = &parts[..] { if *id != "active" { self.known(&c, id).await?; } }
        let prop = |f: &'static str, id: &str, args: Vec<Value>| { let (s, c, id) = (self.clone(), c.clone(), id.to_string()); async move { s.js(&c, f, Some(&id), &args).await } };
        match (method, &parts[..]) {
            ("GET", ["window"]) => Ok(json!(c.id)),
            ("DELETE", ["window"]) => { let id = c.id.clone(); self.close_ctx(&c).await; self.inner.lock().unwrap().classic.window = Some(id); Ok(self.handles()) }
            ("GET", ["window", "rect"]) => self.window_rect(&c).await,
            ("POST", ["window", "rect"]) => {
                let r = self.window_rect(&c).await?; for k in ["x", "y"] { if !b[k].is_null() && !b[k].is_number() { return bad(format!("bad {k}")); } }
                let n = |k: &str| match &b[k] { Value::Null => Ok(r[k].as_u64().unwrap_or(0)), v => v.as_f64().filter(|x| *x >= 0.0).map(|x| x as u64).ok_or_else(|| E("invalid argument", format!("bad {k}"))) };
                self.resize(&c, n("width")?, n("height")?).await
            }
            // There is no screen; a full window gets the size of a common one
            ("POST", ["window", "maximize" | "fullscreen"]) => self.resize(&c, 1920, 1080).await,
            ("POST", ["window", "minimize"]) => unsupported("there is no window to minimize"),
            ("POST", ["frame"]) if b["id"].is_null() => if b.get("id").is_some() { Ok(Value::Null) } else { bad("\"id\" is missing") },
            ("POST", ["frame", "parent"]) => Ok(Value::Null),
            ("POST", ["frame"]) => unsupported("switching to a frame is not supported"),

            ("POST", ["url"]) => { let u = need_str(b, "url")?; url::Url::parse(u).map_err(|e| E("invalid argument", format!("bad URL {u}: {e}")))?; self.open(c, Some(u.into())).await }
            ("GET", ["url"]) => Ok(json!(c.page.url().await?)),
            ("GET", ["title"]) => Ok(json!(c.page.title().await?)),
            ("GET", ["source"]) => Ok(json!(c.page.dump(rl_engine::DumpFormat::Html, Default::default()).await?)),
            ("POST", ["refresh"]) => self.open(c, None).await,
            ("POST", ["back"]) => self.history(&c, true).await,
            ("POST", ["forward"]) => self.history(&c, false).await,

            ("POST", [k @ ("element" | "elements")]) => self.find(&c, b, None, *k == "elements").await,
            ("GET", ["element", "active"]) => { let v = self.js(&c, "function() { return document.activeElement }", None, &[]).await?; if v.is_null() { Err(E("no such element", "nothing has the focus".into())) } else { Ok(v) } }
            ("POST", ["element" | "shadow", id, k @ ("element" | "elements")]) => { c.node(id)?; self.find(&c, b, Some(id), *k == "elements").await }
            ("GET", ["element", id, "shadow"]) => { let v = prop("function() { return this.shadowRoot }", id, vec![]).await?; if v.is_null() { Err(E("no such shadow root", "the element has no open shadow root".into())) } else { Ok(v) } }
            ("GET", ["element", id, "text"]) => prop(TEXT, id, vec![]).await,
            ("GET", ["element", id, "name"]) => prop("function() { return this.localName }", id, vec![]).await,
            ("GET", ["element", id, "attribute", n]) => prop("function(n) { const v = this.getAttribute(n); return v !== null && typeof this[n] === 'boolean' ? 'true' : v }", id, vec![json!(n)]).await,
            ("GET", ["element", id, "property", n]) => prop("function(n) { return this[n] }", id, vec![json!(n)]).await,
            ("GET", ["element", id, "css", n]) => prop("function(n) { return getComputedStyle(this).getPropertyValue(n) }", id, vec![json!(n)]).await,
            ("GET", ["element", id, "rect"]) => prop("function() { const r = this.getBoundingClientRect(); return { x: r.x + scrollX, y: r.y + scrollY, width: r.width, height: r.height } }", id, vec![]).await,
            ("GET", ["element", id, "enabled"]) => prop("function() { return !this.matches(':disabled') }", id, vec![]).await,
            ("GET", ["element", id, "selected"]) => prop("function() { return !!(this.localName === 'option' ? this.selected : this.checked) }", id, vec![]).await,
            ("GET", ["element", id, "displayed"]) => prop(VISIBLE, id, vec![]).await,
            ("GET", ["element", id, "screenshot"]) => Ok(self.screenshot(&json!({ "context": c.id, "origin": "document", "clip": { "type": "element", "element": { "sharedId": id } } })).await?["data"].clone()),
            ("POST", ["element", id, "click"]) => { c.node(id)?; self.act(&c, self.click(&c, id)).await }
            ("POST", ["element", id, "clear"]) => {
                if prop("function() { return this.isContentEditable || (this.matches('textarea,input:not([type=checkbox],[type=radio],[type=button],[type=submit],[type=reset],[type=image],[type=hidden])') && !this.disabled && !this.readOnly) }", id, vec![]).await? != true { return Err(E("invalid element state", "the element cannot be edited".into())); }
                if prop("function() { return this.checkVisibility({ visibilityProperty: true }) }", id, vec![]).await? != true { return Err(E("element not interactable", "the element is not shown".into())); }
                c.page.fill(rl_engine::Target::Node(c.node(id)?), "").await?;
                Ok(Value::Null)
            }
            ("POST", ["element", id, "value"]) => { c.node(id)?; let t = need_str(b, "text")?; self.act(&c, self.send_keys(&c, id, t)).await }

            ("POST", ["execute", k @ ("sync" | "async")]) => {
                let code = need_str(b, "script")?;
                let f = if *k == "sync" { format!("function() {{ {code}\n}}") } else {
                    format!("function() {{ return new Promise((done, fail) => {{ const r = (function() {{ {code}\n}}).apply(null, [...arguments, done]); if (r && typeof r.then === 'function') r.then(null, fail); }}) }}")
                };
                let Some(args) = b["args"].as_array().cloned() else { return bad("\"args\" must be an array") };
                for a in &args { if let Some(id) = a.get(ELEMENT).and_then(Value::as_str) { self.known(&c, id).await?; } }
                let limit = self.inner.lock().unwrap().classic.script.map_or(Duration::from_secs(86400), Duration::from_millis);
                tokio::time::timeout(limit, self.js(&c, &f, None, &args)).await.map_err(|_| E("script timeout", "the script did not finish in time".into()))?
            }
            ("GET", ["screenshot"]) => Ok(self.screenshot(&json!({ "context": c.id })).await?["data"].clone()),
            ("POST", ["print"]) => { if !matches!(opt_str(b, "orientation")?, None | Some("portrait" | "landscape")) { return bad("unknown orientation"); } let mut p = b.clone(); p["context"] = json!(c.id); Ok(self.print(&p).await?["data"].clone()) }

            ("GET", ["cookie"]) => Ok(self.cookies(&c).await?.iter().map(cookie_json).collect()),
            ("GET", ["cookie", n]) => self.cookies(&c).await?.iter().find(|x| x.name == *n).map(cookie_json).ok_or_else(|| E("no such cookie", n.to_string())),
            ("DELETE", ["cookie", rest @ ..]) => {
                for x in self.cookies(&c).await? { if rest.first().is_none_or(|n| *n == x.name) { c.page.context().delete_cookie(&x.name, Some(&x.domain), Some(&x.path)); } }
                Ok(Value::Null)
            }
            ("POST", ["cookie"]) => {
                let k = &b["cookie"];
                let url = c.page.url().await?;
                let host = url::Url::parse(&url).ok().and_then(|u| u.host_str().map(String::from)).ok_or_else(|| E("invalid cookie domain", format!("{url} has no cookies")))?;
                let domain = opt_str(k, "domain")?.unwrap_or(&host).to_string();
                if !covers(&domain, &host) { return Err(E("invalid cookie domain", format!("{domain} is not a domain of {host}"))); }
                if !header_check::cookie_name(need_str(k, "name")?) || !header_check::cookie_value(need_str(k, "value")?) || !header_check::cookie_value(opt_str(k, "path")?.unwrap_or("")) { return Err(E("unable to set cookie", "a cookie cannot hold line breaks or semicolons".into())); }
                if !k["expiry"].is_null() && !k["expiry"].is_u64() { return bad("\"expiry\" must be a positive integer"); }
                for f in ["httpOnly", "secure"] { if !k[f].is_null() && !k[f].is_boolean() { return bad(format!("\"{f}\" must be a boolean")); } }
                if opt_str(k, "sameSite")?.is_some_and(|x| !matches!(x, "Strict" | "Lax" | "None")) { return bad("unknown sameSite"); }
                c.page.context().set_cookie(Cookie { name: need_str(k, "name")?.into(), value: need_str(k, "value")?.into(), domain, path: opt_str(k, "path")?.unwrap_or("/").into(),
                    expires: k["expiry"].as_f64(), http_only: k["httpOnly"] == true, secure: k["secure"] == true, same_site: opt_str(k, "sameSite")?.map(String::from) }).map_err(|e| E("unable to set cookie", e.to_string()))?;
                Ok(Value::Null)
            }

            ("POST", ["actions"]) => { for id in b["actions"].as_array().into_iter().flatten().flat_map(|s| s["actions"].as_array().into_iter().flatten()).filter_map(|a| a["origin"].get(ELEMENT)?.as_str()) { self.known(&c, id).await?; } let a = action_ids(&b["actions"]); self.act(&c, self.perform(&c, &a)).await }
            ("DELETE", ["actions"]) => { self.dispatch("input.releaseActions", &json!({ "context": c.id })).await?; Ok(Value::Null) }
            (_, ["alert", what]) => self.alert(&c, method, what, b),
            (_, ["url" | "title" | "source" | "refresh" | "back" | "forward" | "element" | "elements" | "screenshot" | "print" | "actions" | "timeouts"] | ["execute", "sync" | "async"] | ["window", "rect" | "handles" | "new"]) => Err(E("unknown method", format!("{path} does not know {method}"))),
            _ => Err(E("unknown command", format!("{method} {path} is not supported"))),
        }
    }
    async fn cookies(&self, c: &Ctx) -> Res<Vec<Cookie>> {
        let Ok(u) = url::Url::parse(&c.page.url().await?) else { return Ok(vec![]) };
        let host = u.host_str().unwrap_or("").to_string();
        Ok(c.page.context().cookies().into_iter().filter(|k| covers(&k.domain, &host) && path_covers(&k.path, u.path()) && (!k.secure || u.scheme() == "https" || host == "localhost" || host == "127.0.0.1")).collect())
    }
}
pub(super) fn covers(domain: &str, host: &str) -> bool { let d = domain.trim_start_matches('.'); host.eq_ignore_ascii_case(d) || (host.len() > d.len() && host.to_ascii_lowercase().ends_with(&format!(".{}", d.to_ascii_lowercase()))) }
fn path_covers(cookie: &str, path: &str) -> bool { path.starts_with(cookie) && (cookie.ends_with('/') || path.len() == cookie.len() || path.as_bytes().get(cookie.len()) == Some(&b'/')) }
/// Classic clients name the origin element of a pointer move by the element key
fn action_ids(v: &Value) -> Value {
    match v {
        Value::Array(a) => a.iter().map(action_ids).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), match x.get(ELEMENT).filter(|_| k == "origin") { Some(id) => json!({ "type": "element", "element": { "sharedId": id } }), None => action_ids(x) })).collect()),
        _ => v.clone(),
    }
}
/// Capabilities that nobody knows or that cannot be are refused, before a session is made.
pub(super) fn check(c: &Value) -> Res<()> {
    let names = ["acceptInsecureCerts", "browserName", "browserVersion", "platformName", "pageLoadStrategy", "proxy", "setWindowRect", "timeouts", "strictFileInteractability", "unhandledPromptBehavior", "userAgent", "webSocketUrl"];
    for m in std::iter::once(&c["alwaysMatch"]).chain(c["firstMatch"].as_array().into_iter().flatten()).filter_map(Value::as_object) {
        if let Some(k) = m.keys().find(|k| !k.contains(':') && !names.contains(&&***k)) { return bad(format!("unknown capability {k}")); }
        if let Some(v) = m.get("pageLoadStrategy") { if !v.is_null() && !matches!(v.as_str(), Some("none" | "eager" | "normal")) { return bad(format!("unknown pageLoadStrategy {v}")); } }
        for (k, v) in m.get("timeouts").and_then(Value::as_object).into_iter().flatten() {
            if !matches!(&**k, "script" | "pageLoad" | "implicit") || !(v.as_u64().is_some_and(|n| n < 1 << 53) || k == "script" && v.is_null()) { return bad(format!("bad timeout {k}: {v}")); }
        }
    }
    Ok(())
}
/// Reads the capabilities only classic clients use and fills in what they expect back.
pub(super) fn begin(s: &Session, want: impl Fn(&str) -> Value, caps: &mut Value) {
    let mut i = s.inner.lock().unwrap();
    let st = &mut i.classic;
    if let Some(x) = want("pageLoadStrategy").as_str().filter(|x| matches!(*x, "none" | "eager" | "normal")) { st.strategy = x.into(); }
    let t = want("timeouts");
    if let Some(x) = t["pageLoad"].as_u64() { st.page_load = x; }
    if let Some(x) = t["implicit"].as_u64() { st.implicit = x; }
    if t.get("script").is_some() { st.script = t["script"].as_u64(); }
    caps["pageLoadStrategy"] = json!(st.strategy);
    caps["timeouts"] = json!({ "script": st.script, "pageLoad": st.page_load, "implicit": st.implicit });
    caps["setWindowRect"] = json!(true);
    caps["strictFileInteractability"] = json!(false);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values_both_ways() {
        assert_eq!(to_local(&json!([{ ELEMENT: "c.1.5" }, { "a": 1 }])), json!({ "type": "array", "value": [{ "sharedId": "c.1.5" }, { "type": "object", "value": [["a", { "type": "number", "value": 1 }]] }] }));
        let r = json!({ "type": "object", "value": [["l", { "type": "nodelist", "value": [{ "type": "node", "sharedId": "x", "value": { "nodeType": 1 } }] }], ["u", { "type": "undefined" }]] });
        assert_eq!(from_remote(&r), json!({ "l": [{ ELEMENT: "x" }], "u": null }));
    }
    #[test]
    fn cookie_scope() {
        assert!(covers(".a.com", "x.a.com") && covers("a.com", "a.com") && !covers("a.com", "ba.com") && !covers("x.a.com", "a.com"));
        assert!(path_covers("/", "/x") && path_covers("/a", "/a/b") && !path_covers("/a", "/ab"));
    }
    #[test]
    fn pointer_origin() { assert_eq!(action_ids(&json!([{ "origin": { ELEMENT: "e" }, "x": 0 }])), json!([{ "origin": { "type": "element", "element": { "sharedId": "e" } }, "x": 0 }])); }
}
