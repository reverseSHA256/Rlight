//! The page actions shared by scripts, the LLM agent and the REPL. One name, one JSON argument object.
use crate::secrets;
use anyhow::{Context as _, Result, anyhow, bail};
use rl_dom::{DOC, Document, NIL, NodeId};
use rl_engine::{DumpFormat, DumpOptions, FieldValue, NavOptions, NavResult, Page, PageView, Target, WaitUntil};
use serde_json::{Value, json};
use std::{sync::OnceLock, time::Duration};

type Screenshot = Box<dyn Fn(&mut PageView, bool) -> Result<Vec<u8>> + Send + Sync>;
static SCREENSHOT: OnceLock<Screenshot> = OnceLock::new();
/// This crate does not link the layout engine, so the binary installs the PNG renderer: (view, full page) -> PNG bytes.
pub fn set_screenshot_provider(f: impl Fn(&mut PageView, bool) -> Result<Vec<u8>> + Send + Sync + 'static) {
    let _ = SCREENSHOT.set(Box::new(f));
}

fn text<'a>(a: &'a Value, key: &str) -> Result<&'a str> {
    a.get(key).and_then(Value::as_str).ok_or_else(|| anyhow!("missing text argument \"{key}\""))
}
fn timeout(a: &Value) -> Duration {
    Duration::from_millis(a.get("timeout").and_then(Value::as_u64).unwrap_or(30_000))
}
pub(crate) fn target(a: &Value) -> Result<Option<Target>> {
    if let Some(s) = selector(a)? { return Ok(Some(Target::Selector(s.into()))); }
    if let Some(n) = a.get("node").and_then(Value::as_u64) {
        return Ok(Some(Target::Node(NodeId::try_from(n).context("node id is out of range")?)));
    }
    if let (Some(x), Some(y)) = (a.get("x").and_then(Value::as_f64), a.get("y").and_then(Value::as_f64)) { return Ok(Some(Target::Point(x, y))); }
    Ok(None)
}
fn need(a: &Value) -> Result<Target> { target(a)?.ok_or_else(|| anyhow!("missing target: give \"selector\", \"node\" or \"x\" and \"y\"")) }

/// The selector that a navigation waits for. Anything but a text is an error: ignoring it would look like a success.
pub fn wait_for(a: &Value, key: &str) -> Result<Option<String>> {
    match a.get(key) { None | Some(Value::Null) => Ok(None), Some(Value::String(s)) => Ok(Some(s.clone())), Some(x) => bail!("{key} must be a CSS selector, not {x}") }
}
fn nav(a: &Value) -> Result<NavOptions> {
    let mut o = NavOptions { timeout: timeout(a), ..Default::default() };
    if let Some(w) = a.get("waitUntil").and_then(Value::as_str) {
        o.wait_until = match w.to_ascii_lowercase().as_str() {
            "commit" => WaitUntil::Commit,
            "domcontentloaded" => WaitUntil::DomContentLoaded,
            "load" => WaitUntil::Load,
            "networkalmostidle" | "networkidle2" => WaitUntil::NetworkAlmostIdle,
            "networkidle" | "networkidle0" => WaitUntil::NetworkIdle,
            "settled" => WaitUntil::Settled,
            "done" => WaitUntil::Done,
            other => bail!("unknown waitUntil \"{other}\""),
        };
    }
    o.wait_for = wait_for(a, "waitFor")?;
    Ok(o)
}
/// A navigation as clients see it: without the headers, and with the reason when the page has not settled.
pub fn nav_json(r: NavResult) -> Value {
    let mut v = json!({ "url": r.url, "status": r.status, "settled": r.settled });
    if let Some(s) = r.reason { v["reason"] = s.into() }
    if let Some(t) = r.next_timer_ms { v["next_timer_ms"] = t.into() }
    if let Some(t) = r.pending_timers { v["pending_timers"] = json!(t) }
    v
}
/// None when it is missing. Anything but text is an error: passed over, the action would go to another element or to the whole page.
pub fn selector(a: &Value) -> Result<Option<&str>> {
    match &a["selector"] { Value::Null => Ok(None), Value::String(s) => Ok(Some(s)), v => bail!("the selector must be text, not {v}") }
}
fn number(a: &Value, k: &str) -> Result<f64> { match &a[k] { Value::Null => Ok(0.0), v => v.as_f64().with_context(|| format!("\"{k}\" must be a number, not {v}")) } }
fn dump_options(a: &Value) -> Result<DumpOptions> { Ok(DumpOptions { selector: selector(a)?.map(Into::into), ..Default::default() }) }

/// Run one action. Unknown names are errors.
pub async fn run_op(page: &Page, op: &str, a: &Value) -> Result<Value> { run_op_with(page, op, a, &|_, _| {}, None).await }
/// The same; `on` hears of every secret that is typed. With `root`, files are new ones below that folder only.
pub(crate) async fn run_op_with(page: &Page, op: &str, a: &Value, on: secrets::OnSecret<'_>, root: Option<&std::path::Path>) -> Result<Value> {
    let dump = async |f| page.dump(f, dump_options(a)?).await.map(Value::from);
    Ok(match op {
        "goto" => nav_json(page.goto(text(a, "url")?, nav(a)?).await?),
        "reload" => nav_json(page.reload(nav(a)?).await?),
        "back" => page.go_back(nav(a)?).await?.map(nav_json).unwrap_or(Value::Null),
        "forward" => page.go_forward(nav(a)?).await?.map(nav_json).unwrap_or(Value::Null),
        "click" => {
            let button = match a["button"].as_str().unwrap_or("left") { "left" => 0, "middle" => 1, "right" => 2, b => bail!("unknown button \"{b}\"") };
            page.click_checked(need(a)?, button, if a["double"] == true { 2 } else { 1 }).await?.json()
        }
        "hover" => { page.hover(need(a)?).await?; Value::Null }
        "fill" => { let given = text(a, "value")?; let v = secrets::expand(given, on)?; let secret = v != given; page.fill_checked(need(a)?, FieldValue::Text(v), secret).await?.json() }
        "type" => { let given = text(a, "text")?; let v = secrets::expand(given, on)?; page.type_checked(target(a)?, &v, v != given).await?.json() }
        "press" => { page.press_key(target(a)?, text(a, "key")?).await?; Value::Null }
        "select" => {
            let values: Vec<String> = a.get("values").and_then(Value::as_array).context("missing list argument \"values\"")?
                .iter().filter_map(Value::as_str).map(|v| secrets::expand(v, on)).collect::<Result<_>>()?;
            json!(page.select_option(need(a)?, &values).await?)
        }
        "check" => { page.set_checked(need(a)?, a.get("checked").and_then(Value::as_bool).unwrap_or(true)).await?; Value::Null }
        "drag" => {
            let end = |k: &str| { let v = &a[k]; if let Some(s) = v.as_str() { Ok(Target::Selector(s.into())) } else { target(v)?.with_context(|| format!("missing \"{k}\": give a selector, \"node\" or \"x\" and \"y\"")) } };
            page.drag(end("from")?, end("to")?).await?.json()
        }
        "scroll" => {
            page.scroll(target(a)?, number(a, "dx")?, number(a, "dy")?).await?.json()
        }
        "waitForSelector" => json!(page.wait_for_selector(text(a, "selector")?, timeout(a)).await?),
        "waitForFunction" => page.wait_for_function(text(a, "expression")?, timeout(a)).await?,
        "evaluate" => page.eval(text(a, "expression")?).await?,
        "extract" => crate::extract(page, a.get("schema").context("missing argument \"schema\"")?).await?,
        // `warnings`: also say which child frames are missing in the text
        "markdown" | "text" => {
            let (s, w) = page.dump_with_warnings(if op == "text" { DumpFormat::Text } else { DumpFormat::Markdown }, dump_options(a)?).await?;
            if a["warnings"] == true { json!({ "text": s, "warnings": w }) } else { s.into() }
        }
        "frameWarnings" => json!(page.dump_with_warnings(DumpFormat::Text, dump_options(a)?).await?.1),
        "html" => dump(DumpFormat::Html).await?,
        "tree" => dump(DumpFormat::SemanticTreeText).await?,
        "links" => {
            let out = page.dump(DumpFormat::Links, dump_options(a)?).await?;
            serde_json::from_str(&out).unwrap_or_else(|_| json!(out.lines().filter(|l| !l.is_empty()).collect::<Vec<_>>()))
        }
        "screenshot" => {
            let path = std::path::PathBuf::from(text(a, "path")?);
            let full = a.get("fullPage").and_then(Value::as_bool).unwrap_or(false);
            if SCREENSHOT.get().is_none() { bail!("screenshots are not supported in this build: no renderer is installed"); }
            let png = page.with_view(move |v| (SCREENSHOT.get().expect("checked above"))(v, full)).await??;
            if let Some(r) = root { return Ok(json!(crate::store(r, text(a, "path")?, &png, false).await?)); }
            image_target(&path)?;
            tokio::fs::write(&path, &png).await.with_context(|| format!("cannot write {}", path.display()))?;
            json!(path.display().to_string())
        }
        "url" => json!(page.url().await?),
        "waitForLoadState" => {
            let o = nav(&json!({ "waitUntil": a.get("state") }))?;
            if !page.wait_until(o.wait_until, timeout(a)).await? { bail!("the page did not reach this state in {} ms", timeout(a).as_millis()); }
            Value::Null
        }
        "cookieBanner" => crate::cookie_banner(page, match text(a, "action")? { "accept" => true, "reject" => false, x => bail!("the action is accept or reject, not \"{x}\"") }).await?,
        "classify" => crate::classify_page(page, a, &|s| s).await?,
        "structured" => serde_json::from_str(&page.dump(DumpFormat::StructuredData, dump_options(a)?).await?)?,
        "search" => crate::search::search(text(a, "query")?).await?,
        "cookies" => json!(page.context().cookies()),
        "clearCookies" => { page.context().clear_cookies(); Value::Null }
        "setCookie" => { page.context().set_cookie(cookie(page, a, on).await?)?; Value::Null }
        "download" => {
            let url = url::Url::parse(&page.url().await?)?.join(text(a, "url")?).context("the address is not valid")?;
            let path = text(a, "path")?;
            let r = page.context().fetch_raw(url.as_str()).await?;
            if r.status >= 400 { bail!("{url} answered {}", r.status); }
            match root {
                Some(d) => { crate::store(d, path, &r.body, false).await?; }
                None => tokio::fs::write(path, &r.body).await.with_context(|| format!("cannot write {path}"))?,
            }
            json!({ "url": r.url, "path": path, "size": r.body.len() })
        }
        "pageTools" => crate::webmcp::list(&page.tools().await?, 100_000),
        "callPageTool" => {
            let name = text(a, "name")?;
            let args = a.get("arguments").filter(|v| !v.is_null()).cloned().unwrap_or_else(|| json!({}));
            let r = page.call_tool(name, args, timeout(a)).await?;
            crate::webmcp::result(name, r, &page.url().await?)?.into()
        }
        "title" => json!(page.title().await?),
        "close" => { page.close().await?; Value::Null }
        _ => bail!("action \"{op}\" is not supported"),
    })
}

/// Scripts can come from a model or a stranger, so a screenshot replaces only an older PNG or an empty file.
fn image_target(path: &std::path::Path) -> Result<()> {
    use std::io::Read;
    if path.metadata().is_ok_and(|m| !m.is_file()) { return Ok(()); } // devices and pipes hold nothing to lose; a folder fails on write
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("cannot write {}", path.display())),
    };
    let mut head = Vec::new();
    f.by_ref().take(8).read_to_end(&mut head).with_context(|| format!("cannot write {}", path.display()))?;
    if !head.is_empty() && head != *b"\x89PNG\r\n\x1a\n" { bail!("{} exists and is not a PNG file, so it was not replaced", path.display()); }
    Ok(())
}
/// Recorded steps can hold typed passwords: only the user may read the file.
pub fn write_script(path: &std::path::Path, script: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    let mut f = o.open(path)?;
    #[cfg(unix)] if f.metadata()?.is_file() { use std::os::unix::fs::PermissionsExt; f.set_permissions(std::fs::Permissions::from_mode(0o600))?; }
    f.write_all(script.as_bytes())
}
/// `domain`, or `url` to take domain, path and secure from; without both the open page counts.
async fn cookie(page: &Page, a: &Value, on: secrets::OnSecret<'_>) -> Result<rl_engine::Cookie> {
    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
    let flag = |x: &str, y: &str| a.get(x).or(a.get(y)).and_then(Value::as_bool);
    let from = match (s("domain"), s("url")) { (Some(_), None) => None, (_, Some(u)) => Some(u), _ => Some(page.url().await?) };
    let from = from.map(|u| url::Url::parse(&u)).transpose().context("the cookie url is not valid")?;
    let host = from.as_ref().and_then(|u| u.host_str()).map(str::to_string);
    let c = rl_engine::Cookie {
        name: text(a, "name")?.into(), value: secrets::expand(text(a, "value")?, on)?,
        domain: s("domain").or(host).context("a cookie needs a \"domain\" or a \"url\"")?, path: s("path").unwrap_or("/".into()),
        expires: a.get("expires").and_then(Value::as_f64).filter(|e| *e >= 0.0), http_only: flag("httpOnly", "http_only").unwrap_or(false),
        secure: flag("secure", "secure").unwrap_or(from.is_some_and(|u| u.scheme() == "https")), same_site: s("sameSite").or(s("same_site")),
    };
    cookie_fits(&c)?;
    Ok(c)
}
/// Refuses what would end the cookie in a header, or start another one.
pub fn cookie_fits(c: &rl_engine::Cookie) -> Result<()> {
    let bad = |s: &str| s.chars().any(|c| c == ';' || c.is_ascii_control());
    if c.name.is_empty() { bail!("the name of a cookie is empty") }
    if bad(&c.name) || c.name.contains('=') { bail!("the name of the cookie {:?} holds a character that is not allowed there: a semicolon, an equals sign or a line break", c.name.chars().take(60).collect::<String>()) }
    if bad(&c.value) { bail!("the value of the cookie {} holds a character that is not allowed: a semicolon or a line break would make another cookie of it", c.name) }
    if c.domain.contains(['/', ';', ' ']) || bad(&c.domain) || bad(&c.path) { bail!("the domain or path of the cookie {} is not valid or holds a character that is not allowed", c.name) }
    Ok(())
}

/// A CSS selector that finds exactly this element again. None for elements inside shadow trees or detached ones.
pub fn css_path(doc: &Document, node: NodeId) -> Option<String> {
    let mut parts = vec![];
    let mut n = node;
    if n as usize >= doc.nodes.len() || !doc.is_element(n) { return None; }
    loop {
        if let Some(id) = doc.attr(n, "id").filter(|s| plain_ident(s)) {
            if doc.descendants(DOC).filter(|&d| doc.attr(d, "id") == Some(id)).count() == 1 {
                parts.push(format!("#{id}"));
                break;
            }
        }
        let parent = doc.node(n).parent;
        if parent == NIL { return None; }
        let tag = doc.tag(n);
        if !plain_ident(tag) { return None; }
        let same: Vec<NodeId> = doc.children(parent).filter(|&c| doc.tag(c) == tag).collect();
        parts.push(if same.len() > 1 { format!("{tag}:nth-of-type({})", same.iter().position(|&c| c == n)? + 1) } else { tag.to_string() });
        if parent == DOC { break; }
        if !doc.is_element(parent) { return None; }
        n = parent;
    }
    parts.reverse();
    Some(parts.join(" > "))
}
fn plain_ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Steps kept for /save. Node ids do not survive a reload, so they are stored as CSS selectors.
#[derive(Clone, Debug, Default)]
pub struct Recorder { steps: Vec<(u64, String, Value)> }
impl Recorder {
    pub fn push(&mut self, op: &str, args: Value) { self.push_on(0, op, args); }
    /// A step on one of several pages; the number only tells them apart.
    pub fn push_on(&mut self, page: u64, op: &str, args: Value) { self.steps.push((page, op.into(), args)); }
    /// Leave word in the script about something that has no step.
    pub fn note(&mut self, text: &str) { self.steps.push((0, NOTE.into(), text.into())); }
    pub fn len(&self) -> usize { self.steps.len() }
    pub fn is_empty(&self) -> bool { self.steps.is_empty() }
    /// A script that `run_script` can replay. Values of LP_* variables are written as their names.
    pub fn to_script(&self) -> String {
        let mut out = String::from("// Recorded by rlight. Replay: rlight run <this file>\n");
        let mut pages: Vec<u64> = vec![];
        let end = self.steps.iter().rposition(|s| s.1 != NOTE);
        for (i, (page, op, a)) in self.steps.iter().enumerate() {
            if op == NOTE { out.push_str(&format!("// {}\n", a.as_str().unwrap_or("").replace(['\n', '\r', '\u{2028}', '\u{2029}'], " "))); continue; }
            let n = pages.iter().position(|p| p == page).unwrap_or(pages.len());
            let name = if n == 0 { "page".to_string() } else { format!("page{}", n + 1) };
            if n == pages.len() { pages.push(*page); out.push_str(&format!("const {name} = new Page();\n")); }
            out.push_str(&step_js(&name, op, &secrets::mask_args(a), Some(i) == end));
            out.push('\n');
        }
        out
    }
}
const NOTE: &str = "note";
/// A step that a replay cannot do. It stops there: to go on without it would look like a success.
const REFUSED: &str = "refused";
fn step_js(page: &str, op: &str, a: &Value, last: bool) -> String {
    let get = |k: &str| js(a.get(k).unwrap_or(&Value::Null));
    let has = |k: &str| a.get(k).is_some_and(|v| !v.is_null());
    let place = || if has("selector") { get("selector") } else if has("node") { get("node") } else { format!("{{ x: {}, y: {} }}", get("x"), get("y")) };
    let placed = has("selector") || has("node") || has("x");
    let options = |skip: &str| {
        let rest: serde_json::Map<String, Value> = a.as_object().into_iter().flatten().filter(|(k, _)| *k != skip).map(|(k, v)| (k.clone(), v.clone())).collect();
        if rest.is_empty() { String::new() } else { format!(", {}", js(&Value::Object(rest))) }
    };
    match op {
        REFUSED => format!("throw new Error({});", get("why")),
        "goto" => format!("await {page}.goto({}{});", get("url"), options("url")),
        "click" if has("button") || a["double"] == true => format!("await {page}.click({}, {{ button: {}, double: {} }});", place(), if has("button") { get("button") } else { "\"left\"".into() }, a["double"] == true),
        "click" | "hover" => format!("await {page}.{op}({});", place()),
        "fill" => format!("await {page}.fill({}, {});", place(), get("value")),
        "type" if placed => format!("await {page}.type({}, {});", place(), get("text")),
        "type" => format!("await {page}.type({});", get("text")),
        "press" if placed => format!("await {page}.press({}, {});", place(), get("key")),
        "press" => format!("await {page}.press({});", get("key")),
        "select" => format!("await {page}.select({}, {});", place(), get("values")),
        "check" => format!("await {page}.check({}, {});", place(), if has("checked") { get("checked") } else { "true".into() }),
        "drag" => { let end = |k: &str| { let v = &a[k]; if v["selector"].is_string() { js(&v["selector"]) } else { js(v) } }; format!("await {page}.drag({}, {});", end("from"), end("to")) }
        "scroll" => format!("await {page}.scroll({}, {}{});", if has("dx") { get("dx") } else { "0".into() }, if has("dy") { get("dy") } else { "0".into() }, if placed { format!(", {}", place()) } else { String::new() }),
        "waitForSelector" => format!("await {page}.waitForSelector({}{});", get("selector"), options("selector")),
        "waitForFunction" => format!("await {page}.waitForFunction({}{});", get("expression"), options("expression")),
        "waitForLoadState" => format!("await {page}.waitForLoadState({}{});", get("state"), options("state")),
        "waitForTimeout" => format!("await {page}.waitForTimeout({});", get("ms")),
        "setCookie" => format!("await {page}.setCookie({});", js(a)),
        "callPageTool" if !last => format!("await {page}.callPageTool({}, {});", get("name"), if has("arguments") { get("arguments") } else { "{}".into() }),
        "callPageTool" => format!("return await {page}.callPageTool({}, {});", get("name"), if has("arguments") { get("arguments") } else { "{}".into() }),
        _ => {
            let arg = match op { "evaluate" => get("expression"), "extract" => get("schema"), "cookieBanner" => get("action"), _ if has("selector") => get("selector"), _ => String::new() };
            let call = format!("await {page}.{op}({arg})");
            match op {
                "back" | "forward" | "reload" => format!("await {page}.{op}({});", options("").trim_start_matches(", ")),
                "clearCookies" | "close" | "cookieBanner" => format!("{call};"),
                _ if last => format!("return {call};"),
                _ => format!("console.log({call});"),
            }
        }
    }
}
pub(crate) fn js(v: &Value) -> String { v.to_string().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029") }

/// Actions that change or read the page in a way worth replaying.
pub(crate) fn recordable(op: &str) -> bool { !matches!(op, "tree" | "pageTools" | "url" | "title" | "html" | "screenshot" | "cookies" | "structured" | "search" | "download" | "classify") }

async fn run_shown(page: &Page, op: &str, a: &Value) -> Result<Value> {
    if !matches!(op, "markdown" | "text") {
        let v = run_op(page, op, a).await?;
        if v.is_null() && matches!(op, "back" | "forward") { bail!("there is no page to go {op} to, nothing happened") }
        return Ok(v);
    }
    let (s, w) = page.dump_with_warnings(if op == "text" { DumpFormat::Text } else { DumpFormat::Markdown }, dump_options(a)?).await?;
    Ok(with_warnings(s, &w).into())
}
/// So many frames are named one by one; a page can hold thousands.
pub const MANY: usize = 20;
/// Links and trees are read from the document of the page only.
pub fn page_only(f: DumpFormat) -> bool { matches!(f, DumpFormat::Links | DumpFormat::SemanticTree | DumpFormat::SemanticTreeText) }
/// Says so when the page has frames that such an answer leaves out. `how` names what shows the rest.
pub fn without_frames(frames: usize, how: &str) -> Option<String> {
    (frames > 0).then(|| format!("What {} on this page is not in this answer; {how} shows it.", if frames == 1 { "the frame shows".into() } else { format!("the {frames} frames show") }))
}
/// Text for a reader, and below it the child frames that are missing in it.
pub fn with_warnings(mut s: String, w: &[rl_engine::FrameWarning]) -> String {
    if !w.is_empty() { s.truncate(s.trim_end().len()); s.push_str("\n\nNot everything of this page could be read:\n"); for w in w.iter().take(MANY) { s.push_str(&format!("- {w}\n")); } if w.len() > MANY { s.push_str(&format!("- and {} more frames\n", w.len() - MANY)); } }
    s
}
/// The same for a page whose timers still run.
pub fn with_note(mut s: String, now: &NavResult) -> String {
    if let Some(n) = now.unfinished(WAIT) { s.truncate(s.trim_end().len()); s.push_str(&format!("\n\nNote: {n}.\n")) }
    s
}
pub const WAIT: &str = "wait_for with a CSS selector when you open or reload the page";
/// Runs an action for a person or a model, and remembers it when it worked.
pub(crate) async fn run_recorded(page: &Page, op: &str, mut a: Value, rec: &mut Recorder) -> Result<Value> {
    if let Some(n) = a.get("node").and_then(Value::as_u64).and_then(|n| NodeId::try_from(n).ok()) {
        if let Some(css) = page.with_view(move |v| css_path(v.doc, n)).await? {
            let result = run_shown(page, op, &a).await?;
            if let Some(o) = a.as_object_mut() { o.remove("node"); o.insert("selector".into(), css.into()); }
            if recordable(op) { rec.push(op, a); }
            return Ok(result);
        }
    }
    let result = run_shown(page, op, &a).await?;
    // The number of a node says nothing on the page of a replay, and no selector reaches this one
    if recordable(op) { if a["node"].is_null() { rec.push(op, a) } else { rec.push(REFUSED, json!({"why": format!("{op} on an element inside a shadow tree or a frame cannot be replayed: no selector finds it again")})) } }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn files_are_written_with_care() {
        let d = std::env::temp_dir().join(format!("rlight-ops-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a");
        assert!(image_target(&f).is_ok());
        for (data, ok) in [(&b""[..], true), (b"\x89PNG\r\n\x1a\nrest", true), (b"export PATH", false), (b"x", false)] {
            std::fs::write(&f, data).unwrap();
            assert_eq!(image_target(&f).is_ok(), ok);
        }
        write_script(&f, "secret").unwrap();
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600); }
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "secret");
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn css_path_uses_ids_and_positions() {
        let mut d = Document::new();
        let html = d.create_element("html");
        d.append(DOC, html);
        let body = d.create_element("body");
        d.append(html, body);
        let (a, b) = (d.create_element("p"), d.create_element("p"));
        d.append(body, a);
        d.append(body, b);
        assert_eq!(css_path(&d, b).unwrap(), "html > body > p:nth-of-type(2)");
        d.set_attr(body, "id", "main");
        assert_eq!(css_path(&d, a).unwrap(), "#main > p:nth-of-type(1)");
        d.set_attr(body, "id", "1 bad\"id");
        assert_eq!(css_path(&d, a).unwrap(), "html > body > p:nth-of-type(1)");
        let loose = d.create_element("p");
        assert_eq!(css_path(&d, loose), None);
        assert_eq!(css_path(&d, 9999), None);
    }
}
