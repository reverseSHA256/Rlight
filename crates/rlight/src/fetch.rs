//! `fetch` and `scrape`: one URL prints its dump, many URLs stream JSON lines.
use crate::{challenge, render};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use clap::{Args, ValueEnum};
use rl_engine::{Browser, BrowserConfig, DumpFormat, DumpOptions, FrameWarning, NavOptions, NavResult, NoMatch, Page, PageEvent, PageOptions, PendingTimers, Short, WaitUntil};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, io::{BufRead, BufWriter, Write}, path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};
use tokio::sync::{Mutex, mpsc};

#[derive(Clone, Copy, PartialEq, Debug, ValueEnum)]
#[value(rename_all = "snake_case")]
pub enum Dump { Html, Text, #[value(alias = "md")] Markdown, Links, StructuredData, SemanticTree, SemanticTreeText, Assets, Original, Cookies, Png, Pdf, Wpt }
#[derive(Clone, Copy, PartialEq, Debug, ValueEnum)]
pub enum PngMode { Layout, Reader }

#[derive(Args, Clone)]
pub struct FetchArgs {
    /// Pages to load; https:// is added when the scheme is missing
    pub urls: Vec<String>,
    /// Read URLs from a file, one per line, or - for stdin
    #[arg(long, short, value_name = "FILE")]
    pub file: Option<String>,
    /// What to print for each page
    #[arg(long, short, value_enum, default_value = "html", ignore_case = true)]
    pub dump: Dump,
    /// Print the value of this JavaScript expression instead of a dump
    #[arg(long, short, value_name = "JS", allow_hyphen_values = true)]
    pub eval: Option<String>,
    /// Print a JSON record also for a single URL
    #[arg(long)]
    pub json: bool,
    /// Pages in flight at once, at most 256 [default: 2 x cores]
    #[arg(long, short, value_parser = clap::value_parser!(u16).range(1..=256), value_name = "N")]
    pub concurrency: Option<u16>,
    /// commit, domcontentloaded, load, networkalmostidle, networkidle, settled (the content is there and no request is open)
    /// or done (also every timer)
    #[arg(long, default_value = "settled", value_parser = wait_until, value_name = "EVENT")]
    pub wait_until: WaitUntil,
    /// Fixed extra wait after the page is ready: 2, 2s or 500ms
    #[arg(long, value_name = "TIME", value_parser = duration)]
    pub wait: Option<Duration>,
    /// Wait at most this long for --wait-until, then take the page as it is
    #[arg(long, value_name = "MS")]
    pub wait_ms: Option<u64>,
    /// Wait until an element matches, however long its timers take; none before --timeout is an error
    #[arg(long, visible_alias = "wait-selector", value_name = "CSS", value_parser = selector)]
    pub wait_for: Option<String>,
    /// Wait until this JavaScript expression is truthy
    #[arg(long, value_name = "JS", allow_hyphen_values = true)]
    pub wait_script: Option<String>,
    #[arg(long, value_name = "FILE", conflicts_with = "wait_script")]
    pub wait_script_file: Option<PathBuf>,
    /// Limit for each page: 30, 30s, 500ms or 2m
    #[arg(long, short, default_value = "30", value_parser = duration)]
    pub timeout: Duration,
    /// Stop all scripts of the page this long after the start
    #[arg(long, value_name = "MS")]
    pub terminate_ms: Option<u64>,
    /// Time each module script may run without a pause [default: 30]
    #[arg(long, value_name = "TIME", value_parser = duration)]
    pub module_timeout: Option<Duration>,
    /// Run this JavaScript before the scripts of the page
    #[arg(long, value_name = "JS", allow_hyphen_values = true)]
    pub inject_script: Vec<String>,
    #[arg(long, value_name = "FILE")]
    pub inject_script_file: Vec<PathBuf>,
    /// Leave parts out of the dump: js, css, ui (pictures, media, css), invisible, shell (navigation, header, footer),
    /// clutter (all but the main content), full (js and ui)
    #[arg(long, value_delimiter = ',', value_parser = ["js", "css", "ui", "invisible", "shell", "clutter", "full"], value_name = "PART")]
    pub strip_mode: Vec<String>,
    /// Dump only the elements that match
    #[arg(long, value_name = "CSS")]
    pub dump_selector: Option<String>,
    /// Cut the dump after this many bytes
    #[arg(long, value_name = "N")]
    pub dump_max_bytes: Option<usize>,
    /// Add a <base> element to the HTML dump
    #[arg(long)]
    pub with_base: bool,
    /// Include the content of child frames
    #[arg(long)]
    pub with_frames: bool,
    /// Add the link text after a tab in `--dump links`
    #[arg(long)]
    pub link_text: bool,
    /// For `--dump markdown`: use the Markdown version that the page links to, if there is one
    #[arg(long)]
    pub markdown_alternate: bool,
    /// layout = the page as it looks, reader = only its main text
    #[arg(long, value_enum, default_value = "layout")]
    pub png_mode: PngMode,
    /// The same for `--dump pdf`: reader = only the text of the page
    #[arg(long, value_enum, default_value = "layout")]
    pub pdf_mode: PngMode,
    /// Print nothing for a page with status 400 or above, only the error
    #[arg(long, conflicts_with = "allow_http_error")]
    pub fail_on_http_error: bool,
    /// Take pages with status 400 and above like any other: no message and exit code 0 instead of 22
    #[arg(long)]
    pub allow_http_error: bool,
    /// Also save a PNG; with many URLs this is a folder
    #[arg(long, short, value_name = "PATH")]
    pub screenshot: Option<PathBuf>,
    /// Write to this file instead of stdout
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Do not print errors on stderr
    #[arg(long, short)]
    pub quiet: bool,
    /// Print totals and timings on stderr at the end (Prometheus text)
    #[arg(long)]
    pub metrics: bool,
    /// Keep the input order when there are many URLs
    #[arg(long)]
    pub ordered: bool,
    #[arg(skip)]
    pub lines: Option<Lines>,
}
/// Forced record format (`scrape`).
#[derive(Clone, Copy, PartialEq, Debug, ValueEnum)]
pub enum Lines { Json, Text }

#[derive(Args)]
pub struct ScrapeArgs {
    pub urls: Vec<String>,
    /// Read URLs from a file, one per line, or - for stdin
    #[arg(long, short, value_name = "FILE")]
    pub file: Option<String>,
    /// JavaScript expression to print for each page [default: the page text]
    #[arg(long, short, value_name = "JS", allow_hyphen_values = true)]
    pub eval: Option<String>,
    /// json = one record per line, text = the bare values
    #[arg(long, value_enum, default_value = "json")]
    pub format: Lines,
    #[arg(long, short, value_parser = clap::value_parser!(u16).range(1..=256), value_name = "N")]
    pub concurrency: Option<u16>,
    #[arg(long, default_value = "settled", value_parser = wait_until, value_name = "EVENT")]
    pub wait_until: WaitUntil,
    /// Wait until an element matches; none before --timeout is an error
    #[arg(long, visible_alias = "wait-selector", value_name = "CSS", value_parser = selector)]
    pub wait_for: Option<String>,
    /// Limit for each page: 30, 30s, 500ms or 2m
    #[arg(long, short, default_value = "30", value_parser = duration)]
    pub timeout: Duration,
    #[arg(long, short, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Print results as they arrive, not in input order
    #[arg(long)]
    pub unordered: bool,
    #[arg(long, short)]
    pub quiet: bool,
    #[arg(long)]
    pub metrics: bool,
}
impl ScrapeArgs {
    pub fn into_fetch(self) -> FetchArgs {
        FetchArgs {
            urls: self.urls, file: self.file, dump: Dump::Text, eval: self.eval, json: true, concurrency: self.concurrency,
            wait_until: self.wait_until, wait: None, wait_ms: None, wait_for: self.wait_for, wait_script: None, wait_script_file: None,
            timeout: self.timeout, terminate_ms: None, module_timeout: None, link_text: false, markdown_alternate: false, png_mode: PngMode::Layout, pdf_mode: PngMode::Layout, inject_script: vec![], inject_script_file: vec![], strip_mode: vec![],
            dump_selector: None, dump_max_bytes: None, with_base: false, with_frames: false, fail_on_http_error: false, allow_http_error: true, screenshot: None,
            output: self.output, quiet: self.quiet, metrics: self.metrics, ordered: !self.unordered, lines: Some(self.format),
        }
    }
}

pub fn wait_until(s: &str) -> Result<WaitUntil, String> {
    Ok(match s.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
        "commit" => WaitUntil::Commit, "domcontentloaded" => WaitUntil::DomContentLoaded, "load" => WaitUntil::Load,
        "networkalmostidle" | "networkidle2" => WaitUntil::NetworkAlmostIdle, "networkidle" | "networkidle0" => WaitUntil::NetworkIdle,
        "settled" => WaitUntil::Settled, "done" => WaitUntil::Done,
        _ => return Err("use commit, domcontentloaded, load, networkalmostidle, networkidle, settled or done".into()),
    })
}
fn selector(s: &str) -> Result<String, String> { rl_dom::Document::new().query(rl_dom::DOC, s).map(|_| s.to_string()).map_err(|e| format!("not a CSS selector: {e}")) }
pub fn duration(s: &str) -> Result<Duration, String> {
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let mul = match &s[split..] { "ms" => 0.001, "" | "s" => 1.0, "m" => 60.0, _ => return Err("use a number with ms, s or m".into()) };
    let n: f64 = s[..split].parse().map_err(|_| "not a number".to_string())?;
    Duration::try_from_secs_f64(n * mul).map_err(|e| e.to_string())
}
pub fn normalize(u: &str) -> String {
    let u = u.trim();
    if u.contains("://") || ["data:", "about:", "blob:"].iter().any(|p| u.starts_with(p)) { return u.into() }
    let host = u.split(['/', ':', '?']).next().unwrap_or("");
    let local = host == "localhost" || host.parse::<std::net::Ipv4Addr>().is_ok() || u.starts_with('[');
    format!("{}://{u}", if local { "http" } else { "https" })
}

#[derive(Serialize)]
struct Record {
    url: String,
    status: u16,
    settled: bool,
    #[serde(skip_serializing_if = "Option::is_none")] reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] next_timer_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")] pending_timers: Option<PendingTimers>,
    ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")] content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] encoding: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")] eval: Option<Value>,
    /// Bot protection service whose challenge page came instead of the content
    #[serde(skip_serializing_if = "Option::is_none")] challenge: Option<&'static str>,
    /// Child frames that are missing in the content, or not complete
    #[serde(skip_serializing_if = "Vec::is_empty")] warnings: Vec<FrameWarning>,
    /// What else the content leaves out
    #[serde(skip_serializing_if = "Option::is_none")] note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] error: Option<String>,
}
/// A page that answered 400 or above; exit code 22, as curl does.
#[derive(Debug)]
struct HttpStatus(u16);
impl std::fmt::Display for HttpStatus { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "HTTP status {}", self.0) } }
impl std::error::Error for HttpStatus {}
/// A page that did not come whole is a failure too, also when a part of it is printed.
fn exit_code(r: &Result<Out>, refused: Option<HttpStatus>, cut: bool) -> i32 { match r { Ok(_) if cut => 1, Ok(_) if refused.is_some() => 22, Ok(_) => 0, Err(e) if e.is::<HttpStatus>() => 22, Err(_) => 1 } }
/// What is known about a page besides its content.
#[derive(Default)]
struct Seen { nav: NavResult, challenge: Option<&'static str>, frames: Vec<FrameWarning>, note: Option<String> }
enum Out { Text(String), Bytes(Vec<u8>), Json(Value) }

/// One line on stderr about a page.
/// One line about an address. A text that begins with "bad URL" names the address itself.
fn say(url: &str, what: impl std::fmt::Display) { let t = what.to_string(); eprintln!("rlight: {}", rl_net::hide_passwords(&if t.starts_with("bad URL ") { t } else { format!("{url}: {t}") })) }

/// An error for a line that begins with the address: without the same address in it. Another one stays, a redirect may have led there.
fn once(url: &str, e: &anyhow::Error) -> String {
    let mut m = format!("{e:#}");
    let mut names = vec![url.to_string(), rl_net::hide_passwords(url).into_owned()];
    if let Ok(mut u) = url.parse::<url::Url>() { names.push(u.to_string()); let _ = (u.set_username(""), u.set_password(None)); names.push(u.into()); }
    for n in names {
        if let Some(r) = m.strip_prefix(&format!("{n}: ")) { m = r.into() }
        for (a, b) in [(format!(" for url ({n})"), ""), (format!("disallows {n})"), "disallows it)"), (format!(": {n})"), ")")] { m = m.replace(&a, b) }
    }
    m
}
/// The message for a load that failed.
fn say_error(url: &str, e: &anyhow::Error) {
    let m = once(url, e);
    match m.strip_prefix("bad URL: ") { Some(why) => eprintln!("rlight: {}", rl_net::hide_passwords(&format!("bad URL {url}: {why}"))), None => say(url, m) }
}

struct Job { b: Browser, a: FetchArgs, page: PageOptions, wait_js: Option<String>, many: bool }

impl Job {
    async fn load(&self, i: usize, url: &str, seen: &mut Seen) -> Result<Out> {
        // Time limits inside the page need its thread to be free. This one does not.
        let limit = self.a.timeout + self.a.wait.unwrap_or_default() + Duration::from_secs(4);
        let r = tokio::time::timeout(limit, self.load2(i, url, seen)).await.unwrap_or_else(|_| Err(anyhow!("timed out: the page did not answer within {limit:?}")));
        if let (Some(c), false) = (seen.challenge, self.a.quiet) { say(url, format_args!("this is a bot challenge page ({c}), not the content")) }
        if !self.a.quiet { for w in seen.frames.iter().take(rl_agent::MANY) { say(url, w) } if seen.frames.len() > rl_agent::MANY { say(url, format_args!("and {} more frames", seen.frames.len() - rl_agent::MANY)) } }
        if let (Ok(_), Some(n), false) = (&r, &seen.note, self.a.quiet) { say(url, n) }
        if let (Ok(_), Some(n), false) = (&r, seen.nav.unfinished("--wait-for <CSS selector> or --wait-until done").filter(|_| seen.nav.short.is_some() || self.a.wait_until == WaitUntil::Settled && self.a.wait_for.is_none()), self.a.quiet) { say(url, n) }
        // A failed load prints its own error.
        if let (Ok(_), Some(s), false) = (&r, self.refused(&seen.nav), self.a.quiet) { say(url, s) }
        r
    }
    async fn load2(&self, i: usize, url: &str, seen: &mut Seen) -> Result<Out> {
        let a = &self.a;
        if a.dump == Dump::Original && a.eval.is_none() && a.screenshot.is_none() {
            let r = tokio::time::timeout(a.timeout, self.b.fetch_raw(url)).await.map_err(|_| anyhow!("timed out after {:?}", a.timeout))??;
            seen.challenge = challenge::from_headers(r.status, &r.headers);
            seen.nav = NavResult { url: r.url, status: r.status, headers: r.headers, settled: true, ..Default::default() };
            if seen.challenge.is_none() && challenge::suspicious(r.status, &seen.nav.headers) { seen.challenge = challenge::from_body(&String::from_utf8_lossy(&r.body)) }
            self.check(&seen.nav)?;
            return Ok(Out::Bytes(cut(r.body.to_vec(), a.dump_max_bytes)));
        }
        let page = self.b.new_page(self.page.clone()).await?;
        let r = self.visit(&page, i, url, seen).await;
        let _ = tokio::time::timeout(Duration::from_millis(500), page.close()).await;
        r
    }
    fn check(&self, nav: &NavResult) -> Result<()> {
        if self.a.fail_on_http_error && nav.status >= 400 { return Err(HttpStatus(nav.status).into()) }
        Ok(())
    }
    /// The status when it is an error that the user has not allowed. The content is printed all the same.
    fn refused(&self, nav: &NavResult) -> Option<HttpStatus> { (!self.a.allow_http_error && nav.status >= 400).then_some(HttpStatus(nav.status)) }
    async fn visit(&self, page: &Page, i: usize, url: &str, seen: &mut Seen) -> Result<Out> {
        let a = &self.a;
        let mut requests = (a.dump == Dump::Assets && a.eval.is_none()).then(|| page.events());
        let end = Instant::now() + a.timeout;
        let left = || end.saturating_duration_since(Instant::now());
        let ms = |m: Option<u64>| m.map(Duration::from_millis);
        // An error status that ends the run is not worth a wait for the selector.
        let (now, later) = if a.fail_on_http_error { (None, a.wait_for.as_deref()) } else { (a.wait_for.clone(), None) };
        let r = page.goto(url, NavOptions { wait_until: a.wait_until, timeout: a.timeout, wait_cap: ms(a.wait_ms), stop_scripts: ms(a.terminate_ms), wait_for: now, ..Default::default() }).await;
        let missing = match r { Ok(n) => { seen.nav = n; None } Err(e) => { let m = e.downcast::<NoMatch>()?; seen.nav = m.nav.clone(); Some(m) } };
        let nav = &seen.nav;
        seen.challenge = challenge::from_headers(nav.status, &nav.headers);
        if seen.challenge.is_none() && challenge::suspicious(nav.status, &nav.headers) { seen.challenge = challenge::from_body(&page.dump(DumpFormat::Html, DumpOptions::default()).await?) }
        self.check(nav)?;
        if let Some(m) = missing { return Err(m.into()) }
        let mime = nav.mime().unwrap_or_default();
        if !matches!(a.dump, Dump::Original | Dump::Cookies) && a.eval.is_none() && !rl_engine::readable(&mime) { bail!("the address holds {mime}, not a page; --dump original gets the file") }
        if let Some(s) = later { page.wait_for_selector(s, left()).await.with_context(|| format!("waiting for {s}"))?; }
        if let Some(s) = &self.wait_js { page.wait_for_function(s, left()).await.context("waiting for the script")?; }
        if let Some(t) = a.wait { tokio::time::sleep(t).await }
        if let Some(p) = &a.screenshot {
            let p = if self.many { p.join(shot_name(i, url)) } else { p.clone() };
            let png = render::png(page, &self.b, &[]).await?;
            tokio::fs::write(&p, png).await.with_context(|| format!("cannot write {}", p.display()))?;
        }
        if let Some(js) = &a.eval {
            return tokio::time::timeout(left().max(Duration::from_millis(1)), page.eval(js)).await.map_err(|_| anyhow!("eval timed out"))?.map(Out::Json);
        }
        let f = match a.dump {
            Dump::Png if a.png_mode == PngMode::Reader => {
                let text = page.dump(DumpFormat::Html, DumpOptions { selector: a.dump_selector.clone(), strip: ["js", "ui", "invisible", "clutter"].map(String::from).into_iter().chain(a.strip_mode.clone()).collect(), ..Default::default() }).await?;
                let html = format!("<!doctype html><style>body{{max-width:680px;margin:32px auto;font:18px/1.6 serif}}</style>{text}");
                page.goto(&seen.nav.url, NavOptions { html: Some(html), timeout: a.timeout, stop_scripts: Some(Duration::ZERO), ..Default::default() }).await?;
                return render::png(page, &self.b, &[]).await.map(Out::Bytes);
            }
            Dump::Png if a.dump_selector.is_some() => return render::element_png(page, &self.b, a.dump_selector.as_deref().unwrap_or_default(), &a.strip_mode).await.map(Out::Bytes),
            Dump::Png => return render::png(page, &self.b, &a.strip_mode).await.map(Out::Bytes),
            Dump::Wpt => return self.wpt(page, left()).await.map(Out::Text),
            Dump::Links if a.link_text => {
                let sel = a.dump_selector.clone();
                let l = page.with_view(move |v| {
                    let root = match sel { Some(s) => v.doc.query(rl_dom::DOC, &s).ok().flatten()?, None => rl_dom::DOC };
                    let v: &rl_engine::PageView = v; let veil = rl_engine::layout_provider().and_then(|l| l.veil(v, false));
                    Some(rl_dom::output::links_with(v.doc, root, v.url.parse().ok().as_ref(), veil.as_ref()))
                }).await?.ok_or_else(|| anyhow!("nothing matches {}", a.dump_selector.as_deref().unwrap_or("")))?;
                seen.note = rl_agent::without_frames(page.frames().await?.len().saturating_sub(1), "--with-frames without --link-text");
                return Ok(Out::Text(cap(l.iter().map(|(u, t)| format!("{u}\t{t}")).collect::<Vec<_>>().join("\n"), a.dump_max_bytes)));
            }
            Dump::Markdown if mime == "text/markdown" => return Ok(Out::Text(cap(page.with_view(|v| v.doc.text_content(rl_dom::DOC)).await?, a.dump_max_bytes))),
            Dump::Markdown if a.markdown_alternate && a.dump_selector.is_none() => {
                let alt = page.with_view(|v| {
                    let n = v.doc.query(rl_dom::DOC, "link[rel~=alternate i][type='text/markdown' i][href]").ok().flatten()?;
                    v.url.parse::<url::Url>().ok()?.join(v.doc.attr(n, "href")?).ok()
                }).await?;
                if let Some(u) = alt {
                    let r = tokio::time::timeout(left(), self.b.fetch_raw(u.as_str())).await.map_err(|_| anyhow!("timed out"))?.with_context(|| format!("the Markdown version {u}"))?;
                    if r.status < 400 { return Ok(Out::Text(cap(String::from_utf8_lossy(&r.body).into_owned(), a.dump_max_bytes))) }
                }
                DumpFormat::Markdown
            }
            Dump::Pdf => return render::pdf(page, &self.b, a.pdf_mode == PngMode::Reader, &a.strip_mode).await.map(Out::Bytes),
            Dump::Html => DumpFormat::Html, Dump::Text => DumpFormat::Text, Dump::Markdown => DumpFormat::Markdown, Dump::Links => DumpFormat::Links,
            Dump::StructuredData => DumpFormat::StructuredData, Dump::SemanticTree => DumpFormat::SemanticTree,
            Dump::SemanticTreeText => DumpFormat::SemanticTreeText, Dump::Assets => DumpFormat::Assets,
            Dump::Cookies => return Ok(Out::Text(serde_json::to_string(&page.context().cookies())?)),
            Dump::Original => return Ok(Out::Bytes(cut(self.b.fetch_raw(url).await?.body.to_vec(), a.dump_max_bytes))),
        };
        let (s, frames) = page.dump_with_warnings(f, DumpOptions { node: None, selector: a.dump_selector.clone(), strip: a.strip_mode.clone(), with_base: a.with_base, with_frames: a.with_frames, max_bytes: a.dump_max_bytes, ..Default::default() }).await?;
        seen.frames = frames;
        if rl_agent::page_only(f) && !a.with_frames { seen.note = rl_agent::without_frames(page.frames().await?.len().saturating_sub(1), "--with-frames") }
        Ok(Out::Text(match &mut requests { Some(ev) => with_requests(s, ev), None => s }))
    }
    /// Results of a testharness.js page. INJECT_WPT collects them.
    async fn wpt(&self, page: &Page, left: Duration) -> Result<String> {
        if page.eval("typeof add_completion_callback!=='function'").await? == true { bail!("the page does not use testharness.js") }
        let r = page.wait_for_function("window.__wpt_results", left).await.context("waiting for the test results")?;
        let tests = r["tests"].as_array().cloned().unwrap_or_default();
        let note = |v: &Value| v.as_str().map(|m| format!(": {m}")).unwrap_or_default();
        let mut s = String::new();
        for t in &tests { s += &format!("{} {}{}\n", ["PASS", "FAIL", "TIMEOUT", "NOTRUN", "PRECONDITION_FAILED"].get(t[1].as_u64().unwrap_or(9) as usize).unwrap_or(&"UNKNOWN"), t[0].as_str().unwrap_or(""), note(&t[2])) }
        let ok = tests.iter().filter(|t| t[1] == 0).count();
        Ok(s + &format!("Harness {}: {ok} of {} passed{}\n", ["OK", "ERROR", "TIMEOUT", "PRECONDITION_FAILED"].get(r["status"].as_u64().unwrap_or(9) as usize).unwrap_or(&"UNKNOWN"), tests.len(), note(&r["message"])))
    }
}
const INJECT_WPT: &str = "document.addEventListener('DOMContentLoaded',()=>{if(typeof add_completion_callback==='function')add_completion_callback((t,s)=>{window.__wpt_results={tests:t.map(x=>[x.name,x.status,x.message]),status:s.status,message:s.message}})})";
/// Adds the requests that scripts made to the assets found in the DOM.
fn with_requests(mut s: String, ev: &mut rl_engine::events::Receiver<Arc<PageEvent>>) -> String {
    let mut known: std::collections::HashSet<String> = s.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()?["url"].as_str().map(String::from)).collect();
    loop {
        match ev.try_recv() {
            Ok(e) => if let PageEvent::Request { url, method, resource_type, .. } = &*e {
                if resource_type == "Document" || !known.insert(url.clone()) { continue }
                if !s.is_empty() { s.push('\n') }
                s += &serde_json::json!({"url": url, "type": resource_type.to_ascii_lowercase(), "method": method, "source": "script"}).to_string();
            },
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => return s,
        }
    }
}
fn cap(mut s: String, max: Option<usize>) -> String {
    if let Some(m) = max.filter(|m| s.len() > *m) { s.truncate((0..=m).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0)); s.push_str("\n[truncated]") }
    s
}
fn cut(mut b: Vec<u8>, max: Option<usize>) -> Vec<u8> { if let Some(m) = max { b.truncate(m) } b }
fn shot_name(i: usize, url: &str) -> String {
    let u = url.split("://").last().unwrap_or(url);
    let s: String = u.chars().take(80).map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    format!("{:05}-{s}.png", i + 1)
}

type Sink = Box<dyn Write + Send>;
fn sink(o: Option<&Path>) -> Result<Sink> {
    Ok(match o {
        Some(p) => Box::new(std::fs::File::create(p).with_context(|| format!("cannot write {}", p.display()))?),
        None => Box::new(std::io::stdout()),
    })
}
/// A closed pipe (`rlight ... | head`) is a normal end.
fn pipe_ok(e: std::io::Error) -> Result<()> {
    if e.kind() == std::io::ErrorKind::BrokenPipe { std::process::exit(0) }
    Err(e).context("cannot write the output")
}

pub async fn run(cfg: BrowserConfig, mut a: FetchArgs) -> Result<i32> {
    let t0 = Instant::now();
    if a.urls.is_empty() && a.file.is_none() { bail!("give at least one URL, or --file") }
    let many = a.urls.len() > 1 || a.file.is_some();
    let wait_js = match &a.wait_script_file { Some(f) => Some(read(f)?), None => a.wait_script.clone() };
    let mut init_scripts = std::mem::take(&mut a.inject_script);
    for f in &a.inject_script_file { init_scripts.push(read(f)?) }
    // In a page nobody would hear of it: the page would only miss what the script adds.
    for (i, s) in init_scripts.iter().enumerate() { if let Some(e) = rl_engine::syntax_error(s) { bail!("injected script {} is no JavaScript: {e}", i + 1) } }
    if a.dump == Dump::Wpt { init_scripts.push(INJECT_WPT.into()) }
    if a.strip_mode.iter().any(|m| m == "full") { a.strip_mode.extend(["js".into(), "ui".into()]) }
    if a.dump_selector.is_some() && !matches!(a.dump, Dump::Html | Dump::Text | Dump::Markdown | Dump::Links | Dump::Png) { bail!("--dump-selector works with html, text, markdown and links") }
    if a.wait_for.is_some() && a.dump == Dump::Original && a.eval.is_none() && a.screenshot.is_none() { bail!("--wait-for looks at the page, and --dump original takes the answer of the server without opening it") }
    if let (true, Some(d)) = (many, &a.screenshot) { std::fs::create_dir_all(d).with_context(|| format!("cannot create {}", d.display()))? }
    let urls = std::mem::take(&mut a.urls);
    let file = match a.file.as_deref() {
        None => None,
        Some("-") => Some(Box::new(std::io::BufReader::new(std::io::stdin())) as Box<dyn BufRead + Send>),
        Some(f) => Some(Box::new(std::io::BufReader::new(std::fs::File::open(f).with_context(|| format!("cannot open {f}"))?)) as _),
    };
    let mut out = BufWriter::with_capacity(256 << 10, sink(a.output.as_deref())?);
    let job = Arc::new(Job { b: crate::browser(cfg)?, page: PageOptions { init_scripts, ..Default::default() }, wait_js, many, a });
    let a = &job.a;

    if !many {
        let url = normalize(&urls[0]);
        let mut seen = Seen::default();
        let r = job.load(0, &url, &mut seen).await;
        let ms = t0.elapsed().as_millis() as u64;
        let code = exit_code(&r, job.refused(&seen.nav), seen.nav.short == Some(Short::Document));
        if a.metrics { eprintln!("{}", totals(&mut vec![ms], usize::from(code != 0), t0)) }
        let bytes = if a.json { line(a, record(url, &seen, ms, r)) } else {
            match r {
                Ok(o) => { let mut b = plain(o); if a.output.is_none() && !matches!(a.dump, Dump::Png | Dump::Pdf | Dump::Original) && b.last() != Some(&b'\n') { b.push(b'\n') } b }
                Err(e) => { if !a.quiet { say_error(&url, &e) } return Ok(code) }
            }
        };
        out.write_all(&bytes).and_then(|_| out.flush()).or_else(pipe_ok)?;
        return Ok(code);
    }

    let n = a.concurrency.map_or_else(|| (std::thread::available_parallelism().map_or(4, |n| n.get()) * 2).min(256), usize::from);
    // Input is read by its own thread, so a slow producer on stdin does not hold up pages.
    let (tx, rx) = mpsc::channel::<(usize, String)>(n * 2);
    let quiet = a.quiet;
    std::thread::spawn(move || {
        let lines = file.into_iter().flat_map(|f| f.lines()).map_while(move |l| l.map_err(|e| if !quiet { eprintln!("rlight: reading URLs: {e}") }).ok());
        let all = urls.into_iter().chain(lines).map(|l| l.strip_prefix('\u{feff}').map(String::from).unwrap_or(l)).filter(|l| { let l = l.trim(); !l.is_empty() && !l.starts_with('#') });
        for (i, u) in all.enumerate() { if tx.blocking_send((i, normalize(&u))).is_err() { break } }
    });
    let rx = Arc::new(Mutex::new(rx));
    let (done, results) = std::sync::mpsc::channel::<(usize, Vec<u8>, u64, i32)>();
    let ordered = a.ordered;
    let writer = std::thread::spawn(move || write_all(results, out, ordered));
    let tasks: Vec<_> = (0..n).map(|_| {
        let (job, rx, done) = (job.clone(), rx.clone(), done.clone());
        tokio::spawn(async move {
            loop {
                let Some((i, url)) = rx.lock().await.recv().await else { break };
                let t = Instant::now();
                let mut seen = Seen::default();
                let r = job.load(i, &url, &mut seen).await;
                let ms = t.elapsed().as_millis() as u64;
                if let (Err(e), false) = (&r, job.a.quiet || job.a.lines != Some(Lines::Text)) { say_error(&url, &e) }
                let code = exit_code(&r, job.refused(&seen.nav), seen.nav.short == Some(Short::Document));
                if done.send((i, line(&job.a, record(url, &seen, ms, r)), ms, code)).is_err() { break }
            }
        })
    }).collect();
    drop(done);
    let mut lost = 0;
    for t in tasks { if t.await.is_err() { lost += 1 } }
    let (mut ms, failed, code) = tokio::task::spawn_blocking(move || writer.join()).await?.map_err(|_| anyhow!("the writer thread failed"))??;
    if job.a.metrics { eprintln!("{}", totals(&mut ms, failed, t0)) }
    if lost > 0 { bail!("{lost} page tasks crashed; the output is incomplete") }
    Ok(code)
}
fn read(f: &Path) -> Result<String> { std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display())) }

/// Flushes only when nothing else is waiting: single results appear at once, bursts share one write.
fn write_all(rx: std::sync::mpsc::Receiver<(usize, Vec<u8>, u64, i32)>, mut out: BufWriter<Sink>, ordered: bool) -> Result<(Vec<u64>, usize, i32)> {
    let mut exit = 0; // 22 only when nothing worse happened
    let (mut times, mut failed, mut held, mut next) = (vec![], 0, BTreeMap::new(), 0);
    loop {
        let m = match rx.try_recv() { Ok(m) => m, Err(_) => { out.flush().or_else(pipe_ok)?; match rx.recv() { Ok(m) => m, Err(_) => break } } };
        let (i, bytes, ms, code) = m;
        times.push(ms);
        failed += (code != 0) as usize;
        if code != 0 && exit != 1 { exit = code }
        if ordered {
            held.insert(i, bytes);
            while let Some(b) = held.remove(&next) { out.write_all(&b).or_else(pipe_ok)?; next += 1 }
        } else { out.write_all(&bytes).or_else(pipe_ok)? }
    }
    for b in held.values() { out.write_all(b).or_else(pipe_ok)? }
    out.flush().or_else(pipe_ok)?;
    Ok((times, failed, exit))
}
fn totals(ms: &mut Vec<u64>, failed: usize, t0: Instant) -> String {
    ms.sort_unstable();
    let n = ms.len();
    let at = |p: usize| ms.get((n * p / 100).min(n.saturating_sub(1))).copied().unwrap_or(0) as f64 / 1000.0;
    let s = t0.elapsed().as_secs_f64();
    format!("# TYPE rlight_pages_total counter\nrlight_pages_total {n}\n# TYPE rlight_pages_failed_total counter\nrlight_pages_failed_total {failed}\n\
        # TYPE rlight_run_seconds gauge\nrlight_run_seconds {s:.3}\n# TYPE rlight_pages_per_second gauge\nrlight_pages_per_second {:.1}\n\
        # TYPE rlight_page_seconds summary\nrlight_page_seconds{{quantile=\"0.5\"}} {}\nrlight_page_seconds{{quantile=\"0.95\"}} {}\nrlight_page_seconds{{quantile=\"1\"}} {}\n\
        rlight_page_seconds_sum {}\nrlight_page_seconds_count {n}", n as f64 / s, at(50), at(95), at(100), ms.iter().sum::<u64>() as f64 / 1000.0)
}
fn record(url: String, seen: &Seen, ms: u64, r: Result<Out>) -> Record {
    let mut rec = Record { url, status: seen.nav.status, settled: seen.nav.settled, reason: seen.nav.reason.clone(), next_timer_ms: seen.nav.next_timer_ms, pending_timers: seen.nav.pending_timers.clone(), ms, content: None, encoding: None, eval: None, challenge: seen.challenge, warnings: seen.frames.clone(), note: seen.note.clone(), error: None };
    match r {
        Ok(Out::Text(s)) => rec.content = Some(s),
        Ok(Out::Bytes(b)) => match String::from_utf8(b) {
            Ok(s) => rec.content = Some(s),
            Err(e) => { rec.content = Some(base64::engine::general_purpose::STANDARD.encode(e.as_bytes())); rec.encoding = Some("base64") }
        },
        Ok(Out::Json(v)) => rec.eval = Some(v),
        Err(e) => rec.error = Some(rl_net::hide_passwords(&format!("{e:#}")).into_owned()),
    }
    rec
}
fn plain(o: Out) -> Vec<u8> {
    match o { Out::Text(s) | Out::Json(Value::String(s)) => s.into_bytes(), Out::Bytes(b) => b, Out::Json(v) => serde_json::to_vec_pretty(&v).unwrap_or_default() }
}
fn line(a: &FetchArgs, r: Record) -> Vec<u8> {
    let mut b = if a.lines == Some(Lines::Text) {
        match (r.content, r.eval) { (Some(s), _) | (_, Some(Value::String(s))) => s.into_bytes(), (_, Some(v)) => v.to_string().into_bytes(), _ => return vec![] }
    } else { serde_json::to_vec(&r).unwrap_or_default() };
    b.push(b'\n');
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn urls() {
        for (a, b) in [("x.com/a", "https://x.com/a"), ("localhost:80", "http://localhost:80"), ("127.0.0.1/a", "http://127.0.0.1/a"), ("http://a", "http://a"), ("data:text/html,a", "data:text/html,a")] { assert_eq!(normalize(a), b) }
    }
    #[test] fn addresses_stand_once_in_an_error() {
        for (url, e, m) in [("http://a.b", "http://a.b: net::ERR_X (error sending request for url (http://a.b/): refused)", "net::ERR_X (error sending request: refused)"),
            ("http://u:p@a.b/", "http://u:***@a.b/: net::ERR_X (error sending request for url (http://a.b/): refused)", "net::ERR_X (error sending request: refused)"),
            ("http://a.b/", "http://a.b/: net::ERR_X (error sending request for url (http://c.d/): refused)", "net::ERR_X (error sending request for url (http://c.d/): refused)"),
            ("http://a.b/", "http://a.b/: net::ERR_X (URL matches a block rule: http://a.b/)", "net::ERR_X (URL matches a block rule)"), ("http://a:x/", "bad URL http://a:x/: invalid port number", "bad URL http://a:x/: invalid port number"),
            ("http://a.b/", "timed out after 5 ms", "timed out after 5 ms")] { assert_eq!(once(url, &anyhow!("{e}")), m) }
    }
    #[test] fn durations() {
        assert_eq!(duration("500ms").unwrap().as_millis(), 500);
        assert_eq!(duration("2m").unwrap().as_secs(), 120);
        assert_eq!(duration("1.5").unwrap().as_millis(), 1500);
        assert!(duration("-1").is_err() && duration("5h").is_err() && duration("").is_err());
    }
    #[test] fn ordered_output() {
        struct S(Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for S { fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend(b); Ok(b.len()) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }
        let buf = Arc::new(std::sync::Mutex::new(vec![]));
        let (tx, rx) = std::sync::mpsc::channel();
        for i in [2usize, 0, 1] { tx.send((i, vec![b'0' + i as u8], i as u64, if i == 1 { 22 } else { 0 })).unwrap() }
        drop(tx);
        let (t, f, code) = write_all(rx, BufWriter::new(Box::new(S(buf.clone()))), true).unwrap();
        assert_eq!((buf.lock().unwrap().as_slice(), t.len(), f, code), (&b"012"[..], 3, 1, 22));
    }
}
