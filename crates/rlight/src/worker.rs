//! `rlight worker`: one JSON command per line on stdin, one JSON answer per line on stdout.
//! Commands for one page run in order; different pages run side by side.
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use rl_engine::{Browser, BrowserConfig, DumpFormat, DumpOptions, FieldValue, FrameWarning, NavOptions, Page, PageOptions, Target};
use serde_json::{Value, json};
use std::{collections::HashMap, io::{BufRead, Write}, sync::{Arc, Mutex}, time::Duration};
use tokio::sync::mpsc;

type Out = Arc<Mutex<std::io::Stdout>>;
/// `warn`: child frames that are missing in a dump
fn answer(out: &Out, id: &Value, r: Result<Value>, warn: &[FrameWarning], note: Option<String>) {
    let mut v = match r { Ok(v) => json!({"id": id, "ok": true, "result": v}), Err(e) => json!({"id": id, "ok": false, "error": rl_net::hide_passwords(&format!("{e:#}"))}) };
    if !warn.is_empty() { v["warnings"] = json!(warn) }
    if let Some(n) = note { v["note"] = n.into() }
    let mut o = out.lock().unwrap();
    if writeln!(o, "{v}").and_then(|_| o.flush()).is_err() { std::process::exit(0) }
}
fn text<'a>(c: &'a Value, k: &str) -> Result<&'a str> { c[k].as_str().with_context(|| format!("\"{k}\" is missing")) }
fn target(c: &Value) -> Result<Target> { text(c, "selector").map(|s| Target::Selector(s.into())) }
fn maybe(c: &Value) -> Result<Option<Target>> { Ok(rl_agent::selector(c)?.map(|s| Target::Selector(s.into()))) }
fn strip(v: &Value) -> Result<Vec<String>> {
    let l = match v { Value::Null => return Ok(vec![]), Value::Array(l) => l, _ => bail!("\"strip\" must be a list") };
    l.iter().map(|x| match x.as_str() { Some(s) if rl_dom::output::STRIP_MODES.contains(&s) => Ok(s.to_string()), _ => bail!("unknown strip mode {x}; known: {}", rl_dom::output::STRIP_MODES.join(", ")) }).collect()
}

async fn command(b: &Browser, page: &mut Option<Page>, c: &Value, warn: &mut Vec<FrameWarning>, note: &mut Option<String>) -> Result<Value> {
    let limit = Duration::from_millis(c["timeout_ms"].as_u64().unwrap_or(30_000));
    let cmd = text(c, "cmd")?;
    if cmd == "goto" {
        let mut o = NavOptions { timeout: limit, ..Default::default() };
        if let Some(w) = c["wait_until"].as_str() { o.wait_until = crate::fetch::wait_until(w).map_err(|e| anyhow!(e))? }
        o.wait_for = rl_agent::wait_for(c, "wait_for")?;
        if page.is_none() { *page = Some(b.new_page(PageOptions::default()).await?) }
        let r = page.as_ref().unwrap().goto(&crate::fetch::normalize(text(c, "url")?), o).await?;
        return Ok(rl_agent::nav_json(r));
    }
    if !["eval", "dump", "url", "title", "cookies", "click", "drag", "scroll", "hover", "fill", "type", "press", "select", "wait_for_selector", "wait_for_function", "screenshot", "close"].contains(&cmd) { bail!("unknown command {cmd}") }
    let p = page.as_ref().context("no page is open; use goto first")?;
    Ok(match cmd {
        "eval" => p.eval_within(text(c, "js")?, limit).await?,
        "dump" => {
            let f: DumpFormat = serde_json::from_value(c.get("format").cloned().unwrap_or(json!("html"))).map_err(|_| anyhow!("unknown format {}", c["format"]))?;
            let strip = strip(&c["strip"])?;
            let (s, w) = p.dump_with_warnings(f, DumpOptions { node: None, selector: rl_agent::selector(c)?.map(String::from), strip, with_base: c["with_base"] == true, with_frames: c["with_frames"] == true, max_bytes: c["max_bytes"].as_u64().map(|n| n as usize), ..Default::default() }).await?;
            *warn = w;
            if rl_agent::page_only(f) && c["with_frames"] != true { *note = rl_agent::without_frames(p.frames().await?.len().saturating_sub(1), "\"with_frames\": true") }
            json!(s)
        }
        "url" => json!(p.url().await?),
        "title" => json!(p.title().await?),
        "cookies" => json!(p.context().cookies()),
        "click" | "drag" | "scroll" => { let mut a = c.clone(); if cmd == "scroll" && a["dx"].is_null() && a["dy"].is_null() { a["dy"] = 600.into() } rl_agent::run_op(p, cmd, &a).await? }
        "hover" => { p.hover(target(c)?).await?; Value::Null }
        "fill" => p.fill_checked(target(c)?, FieldValue::Text(text(c, "value")?.into()), false).await?.json(),
        "type" => p.type_checked(maybe(c)?, text(c, "text")?, false).await?.json(),
        "press" => { p.press_key(maybe(c)?, text(c, "key")?).await?; Value::Null }
        "select" => json!(p.select_option(target(c)?, &[text(c, "value")?.to_string()]).await?),
        "wait_for_selector" => json!(p.wait_for_selector(text(c, "selector")?, limit).await?),
        "wait_for_function" => p.wait_for_function(text(c, "js")?, limit).await?,
        "screenshot" => json!({"encoding": "base64", "data": base64::engine::general_purpose::STANDARD.encode(crate::render::png(p, b, &[]).await?)}),
        _ => { page.take().unwrap().close().await?; Value::Null } // close
    })
}

pub async fn run(cfg: BrowserConfig) -> Result<i32> {
    let b = crate::browser(cfg)?;
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let (tx, mut rx) = mpsc::channel::<String>(256);
    std::thread::spawn(move || for l in std::io::stdin().lock().split(b'\n').map_while(|l| l.ok()) { if tx.blocking_send(String::from_utf8_lossy(&l).into_owned()).is_err() { break } });
    let mut pages: HashMap<String, mpsc::UnboundedSender<Value>> = HashMap::new();
    let mut tasks = vec![];
    while let Some(l) = rx.recv().await {
        if l.trim().is_empty() { continue }
        let c: Value = match serde_json::from_str(&l) { Ok(c @ Value::Object(_)) => c, Ok(_) => { answer(&out, &Value::Null, Err(anyhow!("a command must be a JSON object")), &[], None); continue } Err(e) => { answer(&out, &Value::Null, Err(anyhow!("bad JSON: {e}")), &[], None); continue } };
        let name = c["page"].as_str().unwrap_or("").to_string();
        let q = pages.entry(name).or_insert_with(|| {
            let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
            let (b, out) = (b.clone(), out.clone());
            tasks.push(tokio::spawn(async move {
                let mut page = None;
                while let Some(c) = rx.recv().await {
                    let limit = Duration::from_millis(c["timeout_ms"].as_u64().unwrap_or(30_000)) + Duration::from_secs(2);
                    let (mut warn, mut note) = (vec![], None);
                    let r = tokio::time::timeout(limit, command(&b, &mut page, &c, &mut warn, &mut note)).await.unwrap_or_else(|_| Err(anyhow!("timed out")));
                    answer(&out, &c["id"], r, &warn, note);
                }
            }));
            tx
        });
        let _ = q.send(c);
    }
    drop(pages);
    for t in tasks { let _ = t.await; }
    Ok(0)
}
