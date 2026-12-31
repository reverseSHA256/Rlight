//! LP commands that read or act on single nodes: dump, semantic tree, interactive elements, fill and scroll.
use super::*;
use rl_dom::output::{self as out, Containers, TreeOptions};

/// The node named in the parameters, checked against the page: a made-up number must not reach the DOM.
pub async fn node(t: &Tgt, p: &Value) -> Res<NodeId> {
    let n = t.node_of(p).await?;
    t.page.with_node(n, move |_, _| n).await.map_err(|_| err("Could not find node with given id"))
}
async fn maybe_node(t: &Tgt, p: &Value) -> Res<Option<NodeId>> { if has_node(p) { node(t, p).await.map(Some) } else { Ok(None) } }
fn given<'a>(p: &'a Value, k: &str) -> Option<&'a Value> { p.get(k).filter(|v| !v.is_null()) }
fn flag(p: &Value, k: &str, or: bool) -> Res<bool> { given(p, k).map_or(Ok(or), |v| v.as_bool().ok_or_else(|| bad(format!("{k}: boolean value expected")))) }
fn count(p: &Value, k: &str) -> Res<Option<usize>> { given(p, k).map(|v| v.as_u64().map(|n| n as usize).ok_or_else(|| bad(format!("{k}: positive integer expected")))).transpose() }
fn number(p: &Value, k: &str) -> Res<Option<f64>> { given(p, k).map(|v| v.as_f64().ok_or_else(|| bad(format!("{k}: number expected")))).transpose() }
/// `{ "js": true, "ui": false }` -> ["js"]
fn strip_modes(p: &Value) -> Res<Vec<String>> {
    let Some(v) = given(p, "strip") else { return Ok(vec![]) };
    let mut l = vec![];
    for (k, on) in v.as_object().ok_or_else(|| bad("strip: object expected"))? {
        if !out::STRIP_MODES.contains(&k.as_str()) { return Err(bad(format!("strip: {k} is not known; use {}", out::STRIP_MODES.join(", ")))); }
        if on.as_bool().ok_or_else(|| bad(format!("strip.{k}: boolean value expected")))? { l.push(k.clone()); }
    }
    if l.iter().any(|m| m == "clutter") && !l.iter().any(|m| m == "invisible") { l.push("invisible".into()); }
    Ok(l)
}

pub async fn dump(srv: &Server, t: &Tgt, p: &Value, kind: &str) -> Res<String> {
    let format = match kind {
        "html" => DumpFormat::Html, "text" => DumpFormat::Text, "markdown" => DumpFormat::Markdown, "links" => DumpFormat::Links, "structured_data" => DumpFormat::StructuredData,
        "semantic_tree" => DumpFormat::SemanticTree, "semantic_tree_text" => DumpFormat::SemanticTreeText, "png" | "pdf" => return picture(srv, t, p, kind).await,
        x => return Err(bad(format!("format {x} is not supported"))),
    };
    let with_frames = flag(p, "withFrames", false)?;
    if with_frames && kind != "html" { return Err(bad("withFrames works only with the format html")); }
    let o = DumpOptions { node: maybe_node(t, p).await?, selector: s(p, "selector").map(str::to_string), strip: strip_modes(p)?, max_bytes: count(p, "maxBytes")?, with_frames, ..Default::default() };
    Ok(t.page.dump(format, o).await?)
}
async fn picture(srv: &Server, t: &Tgt, p: &Value, kind: &str) -> Res<String> {
    for k in ["maxBytes", "withFrames"] { if given(p, k).is_some_and(|v| *v != json!(false)) { return Err(bad(format!("{k} does not work with the format {kind}"))); } }
    let strip = strip_modes(p)?;
    let node = match (maybe_node(t, p).await?, s(p, "selector")) {
        (None, Some(q)) => { let c = q.to_string(); Some(t.page.with_view(move |v| v.doc.query(DOC, &c)).await?.map_err(|e| bad(e.to_string()))?.ok_or_else(|| bad(format!("nothing matches {q}")))?) }
        (n, _) => n,
    };
    let b = srv.browser()?;
    let d = if kind == "png" { rl_layout::screenshot(&t.page, b, rl_layout::ScreenshotOptions { node, strip, full_page: node.is_none(), ..Default::default() }).await? }
        else { rl_layout::pdf(&t.page, b, rl_layout::PdfOptions { node, strip, print_background: true, ..Default::default() }).await? };
    Ok(B64.encode(d))
}

/// XPaths of many nodes. Positions among siblings are counted once per parent.
#[derive(Default)]
struct Paths { index: HashMap<NodeId, usize>, done: HashSet<NodeId>, known: HashMap<NodeId, String> }
impl Paths {
    /// "" for what XPath cannot reach: the inside of shadow trees
    fn of(&mut self, d: &Document, id: NodeId) -> String {
        let (mut chain, mut at, mut path) = (vec![], id, String::new());
        while at != DOC {
            if let Some(k) = self.known.get(&at) { path = k.clone(); break; }
            if !matches!(d.node(at).data, NodeData::Element { .. } | NodeData::Text(_)) || d.node(at).parent == NIL { return String::new(); }
            chain.push(at); at = d.node(at).parent;
        }
        for n in chain.into_iter().rev() {
            let parent = d.node(n).parent;
            if self.done.insert(parent) {
                let mut seen: HashMap<&str, usize> = HashMap::new();
                for c in d.children(parent) { let k = if d.is_text(c) { "text()" } else { d.tag(c) }; let i = seen.entry(k).or_default(); *i += 1; self.index.insert(c, *i); }
            }
            let html = d.qual_name(n).is_some_and(|q| &*q.ns == "http://www.w3.org/1999/xhtml");
            path += &match d.tag(n) { "" => "/text()".to_string(), t if html => format!("/{t}"), t => format!("/*[name()='{t}']") };
            path += &format!("[{}]", self.index.get(&n).copied().unwrap_or(1));
            self.known.insert(n, path.clone());
        }
        path
    }
}
/// The tree of rl-dom with the field names of the LP domain.
fn lp_tree(d: &Document, offset: NodeId, ep: u64, v: Value, paths: &mut Paths) -> Value {
    let Value::Object(mut v) = v else { return Value::Null };
    let n = v.remove("nodeId").and_then(|n| n.as_u64()).unwrap_or(0) as NodeId;
    let (id, text, active) = (enc_node(ep, offset + n), d.is_text(n), v.remove("interactive").is_some());
    let (kids, role, name) = (v.remove("children"), v.remove("role").unwrap_or_default(), v.remove("name"));
    v.remove("href"); // among the attributes
    let mut o = Map::new();
    o.insert("nodeId".into(), json!(id.to_string())); o.insert("backendDOMNodeId".into(), json!(id));
    o.insert("nodeName".into(), json!(match &d.node(n).data { NodeData::Text(_) => "text", NodeData::Element { .. } => d.tag(n), _ => "root" }));
    o.insert("nodeType".into(), json!(match &d.node(n).data { NodeData::Text(_) => 3, NodeData::Element { .. } => 1, _ => 9 }));
    o.insert("xpath".into(), json!(paths.of(d, n)));
    o.insert("role".into(), if n == DOC { json!("RootWebArea") } else if text { json!("StaticText") } else if role == "generic" && !active && name.is_none() { json!("none") } else { role });
    if !text { o.insert("isInteractive".into(), json!(active)); }
    if let Some(x) = name { o.insert(if text { "nodeValue" } else { "name" }.into(), x); }
    if !d.attrs(n).is_empty() { o.insert("attributes".into(), d.attrs(n).iter().map(|a| (a.name.local.to_string(), json!(&*a.value))).collect::<Map<_, _>>().into()); }
    o.append(&mut v); // value, level and states such as checked
    if let Some(Value::Array(l)) = kids { o.insert("children".into(), l.into_iter().map(|c| lp_tree(d, offset, ep, c, paths)).collect()); }
    Value::Object(o)
}
fn quote(o: &mut String, t: &str) { o.push('\''); for c in t.chars() { match c { '\'' | '\\' => { o.push('\\'); o.push(c) } c if c.is_control() => o.push(' '), c => o.push(c) } } o.push('\''); }
/// One node per line: `16 [i] link 'Learn more'`, one space per level.
fn print(v: &Value, depth: usize, o: &mut String) {
    use std::fmt::Write;
    let _ = write!(o, "{:depth$}{} ", "", v["backendDOMNodeId"]);
    if v["isInteractive"] == true { o.push_str("[i] "); }
    o.push_str(s(v, "role").unwrap_or(""));
    if let Some(n) = s(v, "name").or(s(v, "nodeValue")) { o.push(' '); quote(o, n); }
    if let Some(n) = v["level"].as_u64() { let _ = write!(o, " level={n}"); }
    if let Some(n) = s(v, "value") { o.push_str(" value="); quote(o, n); }
    for (k, x) in v.as_object().into_iter().flatten() { if *x == json!(true) && k != "isInteractive" { let _ = write!(o, " {k}"); } }
    o.push('\n');
    for c in v["children"].as_array().into_iter().flatten() { print(c, depth + 1, o); }
}
pub async fn semantic_tree(t: &Tgt, p: &Value) -> Res {
    let text = match s(p, "format") { None | Some("json") => false, Some("text") => true, Some(x) => return Err(bad(format!("format {x} is not supported"))) };
    let (prune, only_interactive, max_depth) = (flag(p, "prune", true)?, flag(p, "interactiveOnly", false)?, count(p, "maxDepth")?);
    let id = maybe_node(t, p).await?.unwrap_or(DOC);
    let (ep, live, offset) = (t.epoch(), t.page.live_for(id).await?, crate::cdp::base_of(id));
    let v = t.page.with_node(id, move |v, root| {
        let o = TreeOptions { root, live: Some(&live), containers: if prune { Containers::Named } else { Containers::All }, only_interactive, max_depth };
        lp_tree(v.doc, offset, ep, out::semantic_tree_of(v.doc, &o), &mut Paths::default())
    }).await?;
    Ok(json!({ "semanticTree": if text { let mut o = String::new(); print(&v, 0, &mut o); json!(o) } else { v } }))
}

fn up(d: &Document, n: NodeId) -> NodeId { let p = d.node(n).parent; if p == NIL { return NIL; } match d.node(p).data { NodeData::ShadowRoot { host, .. } => host, _ => p } }
/// (inside a position:fixed box, inside an open dialog or popover)
fn overlay(v: &PageView, n: NodeId, seen: &mut HashMap<NodeId, (bool, bool)>) -> (bool, bool) {
    let d = &*v.doc;
    let (mut chain, mut at, mut r) = (vec![], n, (false, false));
    while at != NIL && d.is_element(at) { if let Some(k) = seen.get(&at) { r = *k; break; } chain.push(at); at = up(d, at); }
    let lay = rl_engine::layout_provider();
    for n in chain.into_iter().rev() {
        r.0 |= lay.as_ref().and_then(|l| l.computed(v, n, "position")).as_deref() == Some("fixed");
        r.1 |= (d.tag(n) == "dialog" && d.attr(n, "open").is_some()) || d.state(n) & rl_dom::state::POPOVER_OPEN != 0;
        seen.insert(n, r);
    }
    r
}
/// Disabled itself or by a fieldset; the first legend of a disabled fieldset stays usable.
fn disabled(d: &Document, n: NodeId) -> bool {
    if !matches!(d.tag(n), "button" | "input" | "select" | "textarea") { return false; }
    if d.attr(n, "disabled").is_some() { return true; }
    let (mut c, mut p) = (n, d.node(n).parent);
    while p != NIL {
        if d.tag(p) == "fieldset" && d.attr(p, "disabled").is_some() && d.children(p).find(|&k| d.tag(k) == "legend") != Some(c) { return true; }
        c = p; p = d.node(p).parent;
    }
    false
}
pub async fn interactive_elements(t: &Tgt, p: &Value) -> Res {
    let id = maybe_node(t, p).await?.unwrap_or(DOC);
    let (ep, live, offset) = (t.epoch(), t.page.live_for(id).await?, crate::cdp::base_of(id));
    let l = t.page.with_node(id, move |v, root| {
        let d = &*v.doc;
        let page = url::Url::parse(&v.url).ok();
        let base = out::base_of(d, page.as_ref());
        let mut seen = HashMap::new();
        out::interactive_elements_in(d, root, Some(&live)).into_iter().map(|e| {
            let a = |k: &str| d.attr(e.id, k).filter(|x| !x.is_empty());
            let field = live.fields.get(&e.id);
            let input = (e.tag == "input").then(|| a("type").unwrap_or("text").to_ascii_lowercase());
            let value = if input.as_deref() == Some("password") { None } else { match field { Some(f) => Some(f.value.clone()), None if e.tag == "textarea" => Some(d.text_content(e.id)), None => a("value").map(str::to_string) } };
            let mut x = json!({ "backendNodeId": enc_node(ep, offset + e.id), "tagName": e.tag, "role": e.role, "name": e.name, "type": e.kind,
                "tabIndex": a("tabindex").and_then(|i| i.trim().parse::<i32>().ok()).unwrap_or(if matches!(e.kind, "native" | "contenteditable") { 0 } else { -1 }) });
            let o = x.as_object_mut().unwrap();
            for (k, v) in [("id", a("id").map(str::to_string)), ("class", a("class").map(str::to_string)), ("href", e.href.as_deref().map(|h| out::absolute(base.as_ref(), h))), ("inputType", input), ("value", value.filter(|v| !v.is_empty())),
                ("elementName", a("name").map(str::to_string)), ("placeholder", a("placeholder").map(str::to_string))] { if let Some(v) = v { o.insert(k.into(), json!(v)); } }
            if let Some(c) = field.and_then(|f| f.checked) { o.insert("checked".into(), json!(c)); }
            if disabled(d, e.id) { o.insert("disabled".into(), json!(true)); }
            if !e.listeners.is_empty() { o.insert("listeners".into(), json!(e.listeners)); }
            let over = overlay(v, e.id, &mut seen);
            if over.0 || over.1 { o.insert("overlay".into(), json!({ "fixed": over.0, "dialog": over.1 })); }
            x
        }).collect::<Vec<_>>()
    }).await?;
    Ok(json!({ "elements": l }))
}

pub async fn fill(t: &Tgt, p: &Value) -> Res {
    let n = node(t, p).await?; let text = need(p, "text")?;
    match t.call_value(n, "function(){return this.localName==='select'?'select':this.type==='checkbox'||this.type==='radio'?'check':'text'}", vec![]).await?.as_str() {
        Some("select") => { if t.page.select_option(rl_engine::Target::Node(n), &[text.to_string()]).await?.is_empty() { return Err(err(format!("No option {text}"))); } }
        Some("check") => t.page.set_checked(rl_engine::Target::Node(n), match text { "true" | "on" | "1" => true, "false" | "off" | "0" | "" => false, _ => return Err(bad("text must be true or false for a checkbox or radio button")) }).await?,
        _ => t.page.fill(rl_engine::Target::Node(n), text).await?,
    }
    Ok(json!({}))
}
pub async fn scroll(t: &Tgt, p: &Value) -> Res {
    let (n, x, y) = (maybe_node(t, p).await?, number(p, "x")?, number(p, "y")?);
    let (x, y, on) = t.page.scroll_to(n, x, y).await?;
    let whole = |v: f64| if v.fract() == 0.0 { json!(v as i64) } else { json!(v) };
    let mut r = json!({ "x": whole(x), "y": whole(y) });
    if let Some(n) = on { r["backendNodeId"] = json!(enc_node(t.epoch(), n)); }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(body: &str) -> Document { rl_dom::parse_document(&format!("<title>T</title><body>{body}"), false) }
    #[test]
    fn tree_as_json_and_text() {
        let d = page("<p>it's</p><ul><li>a<li><a href=/x>go</a></ul>");
        let v = lp_tree(&d, 0, 1, out::semantic_tree_of(&d, &TreeOptions { containers: Containers::Named, ..Default::default() }), &mut Paths::default());
        let a = d.find_tag("a");
        assert_eq!(v["children"][2], json!({ "nodeId": enc_node(1, a).to_string(), "backendDOMNodeId": enc_node(1, a), "nodeName": "a", "nodeType": 1, "xpath": "/html[1]/body[1]/ul[1]/li[2]/a[1]", "role": "link", "isInteractive": true, "name": "go", "attributes": { "href": "/x" } }));
        assert_eq!(v["children"][1]["xpath"], "/html[1]/body[1]/ul[1]/li[1]/text()[1]");
        let mut o = String::new(); print(&v, 0, &mut o);
        let id = |n| enc_node(1, n); let first = |t| d.node(d.find_tag(t)).first;
        assert_eq!(o, format!("1 RootWebArea 'T'\n {} StaticText 'it\\'s'\n {} StaticText 'a'\n {} [i] link 'go'\n", id(first("p")), id(first("li")), id(a)));
    }
    #[test]
    fn paths_count_equal_siblings() {
        let d = page("<div>x<b></b>y<svg><g></g></svg></div><div></div>");
        let mut p = Paths::default();
        let last = d.descendants(DOC).filter(|&n| d.tag(n) == "div").last().unwrap();
        assert_eq!((p.of(&d, last), p.of(&d, d.find_tag("g")), p.of(&d, d.node(d.find_tag("b")).next)), ("/html[1]/body[1]/div[2]".into(), "/html[1]/body[1]/div[1]/*[name()='svg'][1]/*[name()='g'][1]".into(), "/html[1]/body[1]/div[1]/text()[2]".into()));
    }
    #[test]
    fn strip_names() {
        assert_eq!(strip_modes(&json!({ "strip": { "js": true, "css": false } })).unwrap(), ["js"]);
        assert_eq!(strip_modes(&json!({ "strip": { "clutter": true } })).unwrap(), ["clutter", "invisible"]);
        assert!(strip_modes(&json!({ "strip": { "x": true } })).is_err() && strip_modes(&json!({ "strip": ["js"] })).is_err() && strip_modes(&json!({ "strip": { "js": 1 } })).is_err());
    }
    #[test]
    fn fieldsets_disable_fields() {
        let d = page("<fieldset disabled><legend><button>a</button></legend><input></fieldset>");
        assert!(!disabled(&d, d.find_tag("button")) && disabled(&d, d.find_tag("input")));
    }
}
