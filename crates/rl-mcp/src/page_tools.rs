//! Tools beyond the basic page actions: finding things, forms, cookies, tabs, files, search.
use crate::recording::{place, plain};
use crate::{bridge, snapshot, tools::{BrowserHost, Group, flag, Session, find, full_url, limit, millis, need, pretty, text, wait_until}};
use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use rl_dom::{DOC, NodeId};
use rl_engine::{Cookie, DumpFormat, DumpOptions, FieldState, FieldValue, NavOptions, NavResult, Page, RawResponse, Target};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

type Out = Result<Vec<Value>>;
const STRIP: [&str; 6] = ["js", "css", "ui", "invisible", "shell", "clutter"];

/// Live state of the fields of one frame, by the number its nodes start at. Without it the outline falls back to the attributes.
async fn fields(p: &Page, base: NodeId) -> Vec<FieldState> { p.fields(base).await.unwrap_or_default() }
async fn node(p: &Page, t: Target) -> Result<NodeId> {
    match t { Target::Node(n) => Ok(n), Target::Selector(c) => find(p, &c).await, Target::Point(..) => bail!("say which element: ref or selector") }
}

/// A new file below the output folder. Never replaces one. `own`: only the user may read it.
async fn store(h: &BrowserHost, name: &str, data: &[u8], own: bool) -> Result<PathBuf> {
    if !h.local { bail!("files are only saved when the server listens on this machine") }
    rl_agent::store(&h.opts.output_dir, name, data, own).await
}
fn file_name(r: &RawResponse) -> String {
    let head = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-disposition")).map(|h| h.1.as_str()).unwrap_or("");
    let given = head.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename=")).map(|s| s.trim_matches('"').to_string());
    let from_url = || url::Url::parse(&r.url).ok().and_then(|u| u.path_segments()?.next_back().map(String::from));
    let n: String = given.or_else(from_url).unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control()).take(150).collect();
    let n = n.trim_start_matches('.').to_string();
    if n.is_empty() { "download".into() } else { n }
}

fn cookie_json(c: &Cookie) -> Value {
    json!({"name": c.name, "value": c.value, "domain": c.domain, "path": c.path, "expires": c.expires.unwrap_or(-1.0), "httpOnly": c.http_only, "secure": c.secure, "sameSite": c.same_site.as_deref().unwrap_or("Lax")})
}
/// The three words of SameSite, also as browser extensions write them. None = the cookie does not say.
fn same_site(s: Option<String>) -> Result<Option<String>> {
    Ok(match s.as_deref().map(str::to_ascii_lowercase).as_deref() { None | Some("" | "unspecified") => None, Some("strict") => Some("Strict".into()), Some("lax") => Some("Lax".into()), Some("none" | "no_restriction") => Some("None".into()), Some(x) => bail!("unknown same_site \"{x}\"; known: Strict, Lax, None") })
}
fn expired(c: &Cookie) -> bool { c.expires.is_some_and(|e| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).is_ok_and(|n| e <= n.as_secs_f64())) }
fn has_cookie(g: &Group, x: &Cookie) -> bool { let d = |s: &str| s.trim_start_matches('.').to_ascii_lowercase(); g.ctx.cookies().iter().any(|c| c.name == x.name && c.value == x.value && d(&c.domain) == d(&x.domain)) }
fn cookie_from(v: &Value) -> Result<Cookie> {
    let c = read_cookie(v)?;
    rl_agent::cookie_fits(&c)?;
    Ok(c)
}
fn read_cookie(v: &Value) -> Result<Cookie> {
    let s = |k: &str| v[k].as_str().map(String::from);
    let b = |a: &str, b: &str| v[a].as_bool().or(v[b].as_bool()).unwrap_or(false);
    Ok(Cookie { name: s("name").context("a cookie has no name")?, value: s("value").context("a cookie has no value")?, domain: s("domain").filter(|d| !d.is_empty()).context("a cookie has no domain")?,
        path: s("path").unwrap_or("/".into()), expires: v["expires"].as_f64().filter(|e| *e >= 0.0), http_only: b("httpOnly", "http_only"), secure: b("secure", "secure"), same_site: same_site(s("sameSite").or(s("same_site")))? })
}
pub fn on_domain(cookie: &str, d: &str) -> bool { let (c, d) = (cookie.trim_start_matches('.'), d.trim_start_matches('.')); c.eq_ignore_ascii_case(d) || d.to_lowercase().ends_with(&format!(".{}", c.to_lowercase())) }

pub fn record(g: &Group, tab: u64, l: Vec<(&str, Value)>) {
    let mut r = g.steps.lock().unwrap();
    for (op, v) in l { if r.len() < 10_000 { if op == "note" { r.note(v.as_str().unwrap_or("")) } else { r.push_on(tab, op, v) } } }
}
async fn fill_form(h: &BrowserHost, s: &Session, a: &Value) -> Out {
    let (p, before) = (&s.page, s.log(|l| l.nav));
    let list = a["fields"].as_array().context("argument \"fields\" is missing or not a list")?;
    let mut seen = vec![];
    for f in list {
        let at = f["ref"].as_str().or(f["selector"].as_str()).context("a field needs ref or selector")?;
        let work = async {
            let n = node(p, h.must(s, f).await?).await?;
            let (tag, kind) = p.with_node(n, |v, n| (v.doc.tag(n).to_string(), v.doc.attr(n, "type").unwrap_or("").to_ascii_lowercase())).await?;
            let (v, secret) = match &f["value"] {
                Value::Null => bail!("value is missing"),
                Value::Bool(b) if matches!(kind.as_str(), "checkbox" | "radio") => (FieldValue::Tick(*b), false),
                Value::Array(l) if tag == "select" => (FieldValue::Choose(l.iter().map(plain).collect()), false),
                v => { let (v, secret) = h.given(&plain(v))?; (if tag == "select" { FieldValue::Choose(vec![v]) } else { FieldValue::Text(v) }, secret) }
            };
            Ok((n, p.fill_checked(Target::Node(n), v, secret).await?))
        };
        seen.push(limit(h.opts.timeout, "fill", work).await.with_context(|| format!("field {at}"))?);
    }
    // A field that holds the value already is as good as a filled one. One that did not take it, or lost it when a later one was filled, must not be sent.
    let (all, mut taken, changed, mut what) = (seen.len(), 0, seen.iter().any(|c| c.1.changed()), vec![]); let mut other = false;
    for (n, c) in &seen {
        let later = if c.matches() && all > 1 { p.checked_again(*n, c).await.ok().flatten().filter(|x| !x.matches()) } else { None };
        taken += (later.is_none() && (c.done() || c.matches())) as usize; other |= later.is_some() || c.status() == "different";
        what.push(match later { Some(x) => format!("{} (it held the value until another field was filled)", x.seen()), None => c.seen() });
    }
    let what = what.join("; ");
    let mut done = if taken < all { format!("Filled {taken} of {all} fields. {what}") } else { format!("Filled {all} fields. {what}") };
    if !changed { done = format!("no_effect: {what}") } else if other { done = format!("different: {done}") }
    if let Some(b) = a["submit"].as_str() {
        if taken < all { done.push_str("; the button was not pressed") } else { let t = h.must(s, &place(b)).await?; let o = limit(h.opts.timeout, "click", p.click_checked(t, 0, 1)).await?; if o.changed() { done.push_str("; then clicked the button") } else { done = format!("failed: {done}; then clicked the button, but it did nothing ({})", o.told()) } }
    }
    flag(h.after(s, before, &done).await, taken < all)
}
async fn open_tab(h: &BrowserHost, g: &Group, url: Option<&str>) -> Out {
    if g.tabs.lock().unwrap().list.len() >= h.opts.max_sessions { bail!("too many tabs; close one with tab_close") }
    let t = h.tab(&g.ctx).await?;
    let mut answer = None;
    if let Some(u) = url {
        let o = NavOptions { timeout: h.opts.timeout, ..Default::default() };
        match limit(h.opts.timeout + Duration::from_secs(5), "navigation", t.page.goto(&full_url(u), o)).await { Ok(r) => answer = Some(r), Err(e) => { crate::tools::close_page(&t.page).await; return Err(e); } }
    }
    let (at, title) = (t.page.url().await?, t.page.title().await.unwrap_or_default());
    let id = g.tabs.lock().unwrap().add(t);
    if let Some(u) = url { record(g, id, vec![("goto", json!({"url": full_url(u)}))]); }
    let mut v = json!({"tab": id, "url": at, "title": title}); let mut bad = false;
    if let Some(r) = answer { bad = bad_page(&r); v["status"] = r.status.into(); if let Some(n) = no_page(&r).or_else(|| r.unfinished(rl_agent::WAIT)) { v["note"] = n.into() } }
    flag(pretty(&v), bad)
}
/// A picture, a PDF or an archive opens as an empty page: nothing of it can be read.
pub fn no_page(r: &NavResult) -> Option<String> { r.mime().filter(|m| !rl_engine::readable(m)).map(|m| format!("the address holds {m}, not a page: there is nothing to read here. The tool download gets the file")) }
/// Is this answer no success? An error status, nothing to read, or a page that is not whole.
pub fn bad_page(r: &NavResult) -> bool { r.status >= 400 || no_page(r).is_some() || r.short == Some(rl_engine::Short::Document) }
async fn search(h: &BrowserHost, a: &Value) -> Out {
    let (q, n) = (need(a, "query")?, a["limit"].as_u64().unwrap_or(10));
    if q.trim().is_empty() { bail!("the query is empty, nothing was sent") }
    let u = url::Url::parse_with_params("https://html.duckduckgo.com/html/", [("q", q)])?;
    // Its own context: the search page does not see the cookies of the session.
    let page = h.browser.new_context(h.opts.context.clone())?.new_page(h.opts.page.clone()).await?;
    let work = async {
        let r = page.goto(u.as_str(), NavOptions { timeout: h.opts.timeout, ..Default::default() }).await?;
        let js = "Array.from(document.querySelectorAll('.result:not(.result--ad)'), r => { const a = r.querySelector('.result__a'); if (!a) return null; let u = a.href; try { u = new URL(u).searchParams.get('uddg') || u } catch {} return { title: a.textContent.trim(), url: u, snippet: (r.querySelector('.result__snippet')?.textContent ?? '').trim() } }).filter(Boolean)";
        let v = page.eval(js).await?;
        anyhow::Ok((r.status, v))
    };
    let r = limit(h.opts.timeout + Duration::from_secs(5), "the search", work).await;
    let _ = page.close().await;
    let (status, v) = r?;
    let l: Vec<Value> = v.as_array().into_iter().flatten().take(n as usize).cloned().collect();
    if l.is_empty() { bail!("the search page gave no results (HTTP status {status}); it may be asking for a human check") }
    pretty(&json!({"query": q, "results": l}))
}

pub async fn call(h: &BrowserHost, g: &Group, s: &Session, name: &str, a: &Value) -> Out {
    let (p, lim) = (&s.page, h.opts.timeout);
    let before = s.log(|l| l.nav);
    let list = |l: Vec<String>, none: &str| text(if l.is_empty() { none.to_string() } else { l.join("\n") });
    match name {
        "back" | "forward" | "reload" => {
            let t = millis(a, lim);
            let o = NavOptions { wait_until: wait_until(a)?, timeout: t, wait_for: rl_agent::wait_for(a, "wait_for")?, ..Default::default() };
            let r: Option<NavResult> = limit(t + Duration::from_secs(5), name, async { match name { "back" => p.go_back(o).await, "forward" => p.go_forward(o).await, _ => p.reload(o).await.map(Some) } }).await?;
            let Some(r) = r else { bail!("there is no page to go {name} to") };
            let mut v = json!({"url": r.url, "status": r.status, "title": p.title().await.unwrap_or_default()});
            if let Some(n) = r.unfinished(rl_agent::WAIT) { v["note"] = n.into() } flag(pretty(&v), bad_page(&r))
        }
        "get_url" => text(p.url().await?),
        "html" => {
            let strip: Vec<String> = match &a["strip"] { Value::Null => vec![], Value::String(x) => x.split(',').map(|s| s.trim().to_string()).collect(), Value::Array(l) => l.iter().map(plain).collect(), _ => bail!("strip must be a list") };
            if let Some(x) = strip.iter().find(|x| !STRIP.contains(&x.as_str())) { bail!("unknown strip mode \"{x}\"; known: {}", STRIP.join(", ")) }
            let mut selector = a["selector"].as_str().map(String::from);
            if !a["ref"].is_null() {
                let n = node(p, h.must(s, a).await?).await?;
                if strip.is_empty() { return text(h.cut(p.with_node(n, |v, n| v.doc.outer_html(n)).await?, a)); }
                if n > 0xff_ffff { bail!("strip does not work for elements inside frames") }
                selector = Some(p.with_view(move |v| rl_agent::css_path(v.doc, n)).await?.context("strip needs a selector for this element")?);
            }
            text(h.cut(limit(lim, "reading the page", p.dump(DumpFormat::Html, DumpOptions { selector, strip, ..Default::default() })).await?, a))
        }
        "find_element" | "find_text" | "interactive_elements" => {
            let arg = |k: &str| a[k].as_str().filter(|s| !s.trim().is_empty()).map(String::from);
            let q = snapshot::Query { role: arg("role"), name: arg("name"), text: if name == "find_text" { Some(arg("text").context("argument \"text\" is missing")?) } else { None },
                only_active: name == "interactive_elements", limit: (a["limit"].as_u64().unwrap_or(if name == "interactive_elements" { 300 } else { 20 }) as usize).saturating_add(1) }; // one more, to know whether there are more
            if name == "find_element" && q.role.is_none() && q.name.is_none() { bail!("say what to find: role, name or both") }
            let (gen_, f) = (s.generation(), fields(p, DOC).await);
            let (most, q) = (q.limit, std::sync::Arc::new(q)); let q2 = q.clone();
            let mut l = limit(lim, name, p.with_view(move |v| snapshot::search(v, gen_, 0, f, &q2))).await?;
            for f in p.frames().await?.into_iter().skip(1) {
                if l.len() >= most { break; }
                let (fields, base, q) = (fields(p, f.base).await, f.base, q.clone());
                if let Ok(more) = limit(lim, name, p.with_frame_view(f.id, move |v| snapshot::search(v, gen_, base, fields, &q))).await { l.extend(more); }
            }
            if l.len() >= most { l.truncate(most - 1); if let Some(x) = l.last_mut() { x.push_str(&format!(" ... cut here: there are more than {}, limit shows more", most - 1)); } }
            let missing = if p.frame_warnings().await?.is_empty() { vec![] } else { p.dump_with_warnings(DumpFormat::Text, DumpOptions::default()).await?.1 };
            if missing.is_empty() { return list(l, "Nothing found."); }
            text(rl_agent::with_warnings(if l.is_empty() { "Nothing found.".into() } else { l.join("\n") }, &missing))
        }
        "count" => {
            let c = need(a, "selector")?.to_string();
            let n = p.with_view(move |v| v.doc.query_all(DOC, &c).map(|l| l.len())).await?.map_err(|e| anyhow::anyhow!("bad selector: {e}"))?;
            text(json!({"count": n}).to_string())
        }
        "get_attribute" => {
            let (n, k) = (node(p, h.must(s, a).await?).await?, need(a, "name")?.to_string());
            let k2 = k.clone(); // names in SVG have capital letters: viewBox
            text(p.with_node(n, move |v, n| v.doc.attr(n, &k2).or_else(|| v.doc.attrs(n).iter().find(|a| str::eq_ignore_ascii_case(&a.name.local, &k2)).map(|a| &*a.value)).map(String::from)).await?.with_context(|| format!("the element has no attribute \"{k}\""))?)
        }
        "node_details" => {
            let n = node(p, h.must(s, a).await?).await?;
            let gen_ = s.generation();
            let f = match p.frames().await?.iter().find(|f| f.base != 0 && f.base == n & 0xff00_0000) { Some(f) => fields(p, f.base).await, None => fields(p, DOC).await };
            let mut d = limit(lim, name, p.with_node(n, move |v, m| snapshot::details(v, gen_, n - m, f, m))).await?;
            if n > 0xff_ffff && !d["box"].is_null() { let r = p.node_rect(n).await?; d["box"] = json!({"x": r[0], "y": r[1], "width": r[2], "height": r[3]}); }
            pretty(&d)
        }
        "detect_forms" => {
            let (gen_, f) = (s.generation(), fields(p, DOC).await);
            let mut l = limit(lim, name, p.with_view(move |v| snapshot::forms(v, gen_, 0, f))).await?;
            for x in p.frames().await?.into_iter().skip(1) {
                let (f, base) = (fields(p, x.base).await, x.base);
                if let Ok(more) = limit(lim, name, p.with_frame_view(x.id, move |v| snapshot::forms(v, gen_, base, f))).await { l.extend(more.into_iter().map(|mut m| { m["frame"] = x.url.as_str().into(); m })); }
            }
            pretty(&json!(l))
        }
        "check" => {
            let (t, on) = (h.must(s, a).await?, a["checked"].as_bool().unwrap_or(true));
            let c = limit(lim, name, p.fill_checked(t, FieldValue::Tick(on), false)).await?;
            h.after(s, before, &crate::tools::told(if on { "Checked" } else { "Unchecked" }, &c)).await
        }
        "fill_form" => fill_form(h, s, a).await,
        "login" => limit(lim * 2, name, crate::login::login(h, g, s, a)).await,
        "cookie_banner" => {
            let accept = match need(a, "action")? { "accept" => true, "reject" => false, x => bail!("action must be accept or reject, not \"{x}\"") };
            let r = limit(lim, "the cookie banner", bridge::cookie_banner(p, accept)).await?;
            let l: Vec<String> = r["clicked"].as_array().into_iter().flatten().map(|c| format!("\"{}\"{}", snapshot::clip(c["label"].as_str().unwrap_or(""), 60), c["frame"].as_str().map(|u| format!(" in the frame {}", snapshot::clip(u, 200))).unwrap_or_default())).collect();
            flag(h.after(s, before, &format!("Clicked {}. The banner is {}", l.join(", then "), if r["gone"] == true { "gone" } else { "still there" })).await, r["gone"] != true)
        }
        "classify" => { let t = millis(a, lim.max(Duration::from_secs(60))); pretty(&limit(t, "the classification", bridge::classify(p, a, |s| h.secrets.hide(s))).await?) }
        "get_cookies" => {
            let d = a["domain"].as_str();
            pretty(&g.ctx.cookies().iter().filter(|c| d.is_none_or(|d| on_domain(&c.domain, d))).map(cookie_json).collect())
        }
        "set_cookie" => {
            let mut v = a.clone();
            if v["domain"].as_str().is_none_or(str::is_empty) {
                let u = match a["url"].as_str() { Some(u) => full_url(u), None => p.url().await? };
                v["domain"] = url::Url::parse(&u).ok().and_then(|u| u.host_str().map(String::from)).context("say which site the cookie is for: url or domain")?.into();
            }
            v["value"] = h.secrets.fill(need(a, "value")?)?.into();
            let c = cookie_from(&v)?;
            let (n, d) = (c.name.clone(), c.domain.clone());
            if expired(&c) { bail!("the cookie {n} was not accepted: expires is in the past. clear_cookies deletes cookies") }
            g.ctx.set_cookie(c.clone())?;
            if !has_cookie(g, &c) { bail!("the cookie {n} was not accepted") }
            text(format!("Set the cookie {n} for {d}."))
        }
        "clear_cookies" => {
            let (n, d) = (a["name"].as_str(), a["domain"].as_str());
            let l: Vec<Cookie> = g.ctx.cookies().into_iter().filter(|c| n.is_none_or(|n| n == c.name) && d.is_none_or(|d| on_domain(&c.domain, d))).collect();
            if n.is_none() && d.is_none() { g.ctx.clear_cookies(); } else { for c in &l { g.ctx.delete_cookie(&c.name, Some(&c.domain), Some(&c.path)); } }
            text(format!("Deleted {} cookies.", l.len()))
        }
        "storage_export" => {
            let origins: Vec<Value> = g.ctx.local_storage().into_iter().map(|(o, l)| json!({"origin": o, "localStorage": l.into_iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>()})).collect();
            pretty(&json!({"cookies": g.ctx.cookies().iter().map(cookie_json).collect::<Vec<_>>(), "origins": origins}))
        }
        "storage_import" => {
            let v = match &a["state"] { Value::String(s) => serde_json::from_str(s).context("state is not JSON")?, v => v.clone() };
            if !v["cookies"].is_array() && !v["origins"].is_array() { bail!("state needs a list \"cookies\" or \"origins\"") }
            // Read all of it before changing anything.
            let cookies = v["cookies"].as_array().into_iter().flatten().map(cookie_from).collect::<Result<Vec<_>>>()?;
            let mut stores = vec![];
            for o in v["origins"].as_array().into_iter().flatten() {
                let items = o["localStorage"].as_array().context("the localStorage of an origin must be a list; nothing was imported")?.iter().map(|i| Some((i["name"].as_str()?.to_string(), i["value"].as_str()?.to_string()))).collect::<Option<Vec<_>>>().context("a localStorage item needs name and value")?;
                let at = o["origin"].as_str().context("an origin has no name")?;
                let k = url::Url::parse(at).ok().map(|u| u.origin()).filter(url::Origin::is_tuple).map(|o| o.ascii_serialization()).filter(|k| k.eq_ignore_ascii_case(at)).with_context(|| format!("\"{}\" is not an origin such as https://example.com, without a slash or path at the end; nothing was imported", snapshot::clip(at, 100)))?;
                stores.push((k, items));
            }
            let (old, cookies): (Vec<_>, Vec<_>) = cookies.into_iter().partition(expired);
            if cookies.is_empty() && stores.is_empty() && !old.is_empty() { bail!("nothing was imported: all {} cookies are expired", old.len()) }
            for x in &cookies { g.ctx.set_cookie(x.clone())?; }
            let (c, o) = (cookies.iter().filter(|x| has_cookie(g, x)).count(), stores.len());
            for (k, i) in stores { g.ctx.set_local_storage(&k, i); }
            let left = if old.is_empty() { String::new() } else { format!(" {} expired cookies were left out.", old.len()) };
            let lost = if c < cookies.len() { format!(" {} cookies were not accepted.", cookies.len() - c) } else { String::new() };
            text(format!("Imported {c} cookies and the localStorage of {o} origins.{left}{lost}"))
        }
        "tab_new" => open_tab(h, g, a["url"].as_str()).await,
        "tab_list" => {
            let (l, on) = { let t = g.tabs.lock().unwrap(); (t.list.clone(), t.active) };
            let mut out = vec![];
            for (id, t) in l { out.push(json!({"tab": id, "active": id == on, "url": limit(Duration::from_secs(2), "reading the URL", t.page.url()).await.ok(), "title": limit(Duration::from_secs(2), "reading the title", t.page.title()).await.ok()})); }
            pretty(&json!(out))
        }
        "tab_switch" => {
            let id = a["tab"].as_u64().context("argument \"tab\" is missing")?;
            let t = { let mut t = g.tabs.lock().unwrap(); let f = t.list.iter().find(|x| x.0 == id).map(|x| x.1.clone()); if f.is_some() { t.active = id; } f }.with_context(|| format!("no tab {id}; tab_list shows them"))?;
            text(format!("Tab {id} is active: {}", t.page.url().await?))
        }
        "tab_close" => {
            let t = { let mut t = g.tabs.lock().unwrap(); let id = a["tab"].as_u64().unwrap_or(t.active); let i = t.list.iter().position(|x| x.0 == id).with_context(|| format!("no tab {id}; tab_list shows them"))?; t.list.remove(i) };
            let done = crate::tools::close_page(&t.1.page).await;
            text(format!("Closed tab {}.{}", t.0, if done { "" } else { " Its script still runs; the page goes when that ends." }))
        }
        "popup_list" | "popup_follow" => {
            let tabs = g.tabs.lock().unwrap().list.clone();
            let l: Vec<(u64, String)> = tabs.iter().flat_map(|(id, t)| t.log(|l| l.popups.clone()).into_iter().map(|u| (*id, u))).collect();
            if name == "popup_list" { return pretty(&l.iter().enumerate().map(|(i, (t, u))| json!({"index": i, "tab": t, "url": u})).collect()); }
            let i = a["index"].as_u64().map_or(l.len().wrapping_sub(1), |i| i as usize);
            let (_, u) = l.get(i).context("no such popup; popup_list shows them")?;
            open_tab(h, g, Some(u)).await
        }
        "download" => {
            let base = p.url().await?;
            let u = need(a, "url")?;
            let full = match url::Url::parse(&base).ok().filter(|b| !b.cannot_be_a_base()).and_then(|b| b.join(u).ok()) { Some(u) => u.to_string(), None => full_url(u) };
            let inline = a["inline"] == true;
            if !inline && !h.local { bail!("files are only saved when the server listens on this machine; use inline") }
            if !inline && h.opts.output_dir.as_os_str().is_empty() { bail!("nothing was downloaded: {}; or use inline", rl_agent::NO_FOLDER) }
            let r = limit(millis(a, lim), name, g.ctx.fetch_raw(&full)).await.with_context(|| full.clone())?;
            if !(200..300).contains(&r.status) { bail!("the server answered with status {}", r.status) }
            let mime = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-type")).map_or("application/octet-stream", |h| h.1.as_str()).to_string();
            if inline {
                if r.body.len() > 10 << 20 { bail!("the file has {} bytes; more than 10 MB are not sent inline", r.body.len()) }
                return Ok(vec![json!({"type":"resource","resource":{"uri":r.url,"mimeType":mime,"blob":base64::engine::general_purpose::STANDARD.encode(&r.body)}})]);
            }
            let to = a["path"].as_str().map_or_else(|| file_name(&r), String::from);
            let to = store(h, &to, &r.body, false).await?;
            pretty(&json!({"url": r.url, "status": r.status, "type": mime, "bytes": r.body.len(), "path": to}))
        }
        "saved_results" => {
            let l = g.saved.lock().unwrap();
            match a["name"].as_str() { Some(n) => pretty(l.get(n).with_context(|| format!("no result named \"{n}\""))?), None => pretty(&json!(l.keys().collect::<Vec<_>>())) }
        }
        "save" => {
            let (what, path) = (a["what"].as_str().unwrap_or("script"), need(a, "path")?);
            let missing = std::sync::Mutex::new(vec![]);
            let dump = async |f| { let (t, w) = limit(lim, "reading the page", p.dump_with_warnings(f, DumpOptions { styles: true, ..Default::default() })).await?; *missing.lock().unwrap() = w; Result::<String>::Ok(t) };
            if what == "script" {
                let (t, note) = match a["script"].as_str() {
                    // Used values too short to look for everywhere are still hidden
                    Some(x) => { let t = h.secrets.hide(rl_agent::mask(x)); let note = if t == x { "" } else { " Secret values in it were replaced with their names (such as $LP_USER)." }; (t, note) }
                    None => { let r = g.steps.lock().unwrap(); if r.is_empty() { bail!("this session has no steps yet") } (r.to_script(), "") }
                };
                return text(format!("Saved {} bytes to {}.{note}", t.len(), store(h, path, t.as_bytes(), true).await?.display()));
            }
            let t = match what {
                "html" => dump(DumpFormat::Html).await?, "markdown" => dump(DumpFormat::Markdown).await?, "text" => dump(DumpFormat::Text).await?,
                "result" => { let n = need(a, "name")?; serde_json::to_string_pretty(g.saved.lock().unwrap().get(n).with_context(|| format!("no result named \"{n}\""))?)? }
                "screenshot" | "pdf" => {
                    let b = limit(lim, what, async { if what == "pdf" { bridge::pdf(&h.browser, p).await } else { bridge::png(&h.browser, p, true).await } }).await?;
                    return text(format!("Saved {} bytes to {}.", b.len(), store(h, path, &b, false).await?.display()));
                }
                _ => bail!("cannot save \"{what}\"; known: script, html, markdown, text, screenshot, pdf, result"),
            };
            let t = h.secrets.hide(t);
            let done = format!("Saved {} bytes to {}.", t.len(), store(h, path, t.as_bytes(), false).await?.display());
            let missing = std::mem::take(&mut *missing.lock().unwrap()); text(rl_agent::with_warnings(done, &missing))
        }
        "web_search" => search(h, a).await,
        _ => bail!("tool \"{name}\" is not supported"),
    }
}
