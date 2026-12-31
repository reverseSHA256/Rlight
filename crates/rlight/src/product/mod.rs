//! `rlight product <url>`: name, price, currency, stock and variants of a product page as JSON.
//!
//! Sources, in order: JSON-LD, JSON inside the page, JSON the page loads, HTML. The document alone is tried first, then the
//! page with its scripts, then the same in Chromium. A field that no source gives for certain is null, with the reason.
mod chromium;
mod json;
mod money;
mod page;
mod sites;
use anyhow::Result;
use rl_engine::{Browser, BrowserConfig, DumpFormat, DumpOptions, NavOptions, PageEvent, PageOptions, WaitUntil};
use serde::Serialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};

#[derive(clap::Args)]
pub struct ProductArgs {
    /// Address of the product page
    pub url: String,
    /// auto: Rlight, then Chromium when Rlight fails or fields are missing
    #[arg(long, default_value = "auto", value_parser = ["auto", "rlight", "chromium"])]
    engine: String,
    /// Chrome or Chromium program; without it the usual places are searched
    #[arg(long, value_name = "PATH")]
    chrome: Option<PathBuf>,
    /// Do not start with what worked for this site the last time
    #[arg(long)]
    fresh: bool,
    /// Longest time for each engine
    #[arg(long, default_value = "30s", value_parser = crate::fetch::duration)]
    timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source { JsonLd, EmbeddedJson, NetworkJson, Html }
const ORDER: [Source; 4] = [Source::JsonLd, Source::EmbeddedJson, Source::NetworkJson, Source::Html];
impl Source { fn name(self) -> &'static str { match self { Source::JsonLd => "json-ld", Source::EmbeddedJson => "embedded-json", Source::NetworkJson => "network-json", Source::Html => "html" } } }

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Variant { pub name: Option<String>, pub sku: Option<String>, pub price: Option<f64>, pub currency: Option<String>, pub stock: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] pub url: Option<String> }
/// A price that a source gives. `at` = the place in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim { pub value: f64, pub currency: Option<String>, pub source: Source, pub at: String }
/// What one source says. Err = why it does not say.
#[derive(Clone, Debug)]
pub struct Found {
    source: Source, name: Result<String, String>, price: Vec<Claim>, why_price: String, currency: Result<String, String>, stock: Result<String, String>, variants: Result<Vec<Variant>, String>,
    /// Lowest and highest price, and those of the variants: another source that shows one of them does not disagree.
    span: Option<(f64, f64)>, variant_prices: Vec<f64>,
}
impl Found {
    fn new(source: Source) -> Self { Found { source, name: Err(String::new()), price: vec![], why_price: String::new(), currency: Err(String::new()), stock: Err(String::new()), variants: Err(String::new()), span: None, variant_prices: vec![] } }
    fn all(&mut self, why: &str) { self.name = Err(why.into()); self.why_price = why.into(); self.currency = Err(why.into()); self.stock = Err(why.into()); self.variants = Err(why.into()) }
    fn claim(&mut self, value: f64, currency: Option<String>, at: &str) { if value > 0.0 && value.is_finite() { self.price.push(Claim { value, currency, source: self.source, at: at.into() }) } }
    fn score(&self) -> usize { [self.name.is_ok(), !self.price.is_empty(), self.currency.is_ok(), self.stock.is_ok(), self.variants.is_ok()].iter().filter(|x| **x).count() }
    fn covers(&self, v: f64) -> bool { self.variant_prices.len() > 1 && self.variant_prices.iter().any(|p| money::same(*p, v)) || self.price.is_empty() && self.span.is_some_and(|(a, b)| v >= a - 0.005 && !(v > b + 0.005)) }
}
/// schema.org names and the usual words for stock.
pub fn stock_word(s: &str) -> Option<&'static str> {
    let w = page::plain(s.trim().trim_end_matches('/').rsplit(['/', '#']).next().unwrap_or(s));
    Some(match &*w {
        "instock" | "onlineonly" | "limitedavailability" | "available" | "lowstock" | "availableforsale" => "in_stock",
        "outofstock" | "soldout" | "unavailable" | "notavailable" | "oos" => "out_of_stock",
        "preorder" | "presale" => "preorder", "backorder" | "backordered" => "backorder", "discontinued" => "discontinued", "instoreonly" => "in_store_only", "madetoorder" => "made_to_order", _ => return None,
    })
}

/// Longest waits for `load`, and after it for requests and for timers. Then the page is taken as it is.
const LOAD: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_secs(4);

struct Evidence { url: String, html: String, rendered: bool, responses: Vec<Value> }
/// The fields put together from all sources of one load.
struct Answer { fields: serde_json::Map<String, Value>, missing: Vec<&'static str>, conflict: bool, best: Option<Source>, tried: Vec<Source> }
fn answer(e: &Evidence, first: Option<Source>) -> Result<Answer> {
    let f = page::Facts::new(&e.html, url::Url::parse(&e.url)?, e.rendered);
    let mut found = vec![json::json_ld(&f), json::data(&json::embedded(&f), &f, Source::EmbeddedJson), json::data(&e.responses, &f, Source::NetworkJson), f.html()];
    if let Some(s) = first { let i = ORDER.iter().position(|x| *x == s).unwrap(); let x = found.remove(i); found.insert(0, x) }
    if let Some(c) = json::shop_currency(&f) { for x in &mut found { if x.source == Source::EmbeddedJson && x.currency.is_err() && !x.price.is_empty() { x.currency = Ok(c.clone()) } } }
    Ok(join(found, e.rendered, f.address_names_it()))
}
fn join(found: Vec<Found>, rendered: bool, named: bool) -> Answer {
    let mut fields = serde_json::Map::new(); let mut missing = vec![];
    let why = |f: &dyn Fn(&Found) -> Option<String>| -> String {
        let mut l: Vec<String> = vec![]; for r in &found { if let Some(w) = f(r).filter(|w| !w.is_empty()) { let w = format!("{}: {w}", r.source.name()); if !l.contains(&w) { l.push(w) } } }
        if l.is_empty() { "not found in JSON-LD, embedded JSON, network JSON or HTML".into() } else { l.join("; ") }
    };
    let null = |why: String| json!({"value": null, "source": null, "reason": why});
    macro_rules! field { ($k:literal, $f:ident) => { match found.iter().find_map(|r| r.$f.as_ref().ok().map(|v| (v, r.source))) { Some((v, s)) => { fields.insert($k.into(), json!({"value": v, "source": s})); } None => { missing.push($k); fields.insert($k.into(), null(why(&|r| r.$f.as_ref().err().cloned()))); } } } }
    field!("name", name);
    // Every price that some source gives, unless it is only another variant's.
    let claims: Vec<&Claim> = found.iter().flat_map(|r| &r.price).collect(); let mut conflict = false; let mut best = None;
    let differ = |a: &Claim, b: &Claim| !money::same(a.value, b.value) && !found.iter().any(|r| (r.source == a.source || r.source == b.source) && r.covers(a.value) && r.covers(b.value)) || matches!((&a.currency, &b.currency), (Some(x), Some(y)) if x != y);
    let mut kinds: Vec<&Claim> = vec![]; for c in &claims { if !kinds.iter().any(|k| !differ(k, c)) { kinds.push(c) } }
    match kinds[..] {
        [] => { missing.push("price"); fields.insert("price".into(), null(why(&|r| Some(r.why_price.clone())))); }
        [c] => { best = Some(c.source); fields.insert("price".into(), json!({"value": c.value, "source": c.source})); }
        _ => { conflict = true; best = Some(kinds[0].source); fields.insert("price".into(), json!({"value": null, "source": null, "status": "conflict", "reason": "sources disagree", "values": kinds.iter().map(|c| { let mut v = json!({"value": c.value, "currency": c.currency, "source": c.source}); if !c.at.is_empty() { v["at"] = json!(c.at) } v }).collect::<Vec<_>>()})); }
    }
    // The currency belongs to the price: the same source first, then what the others say, if they agree.
    let own = kinds.first().and_then(|c| c.currency.clone().or_else(|| found.iter().find(|r| r.source == c.source).and_then(|r| r.currency.clone().ok())).map(|v| (v, c.source)));
    let all: std::collections::BTreeSet<&String> = found.iter().filter_map(|r| r.currency.as_ref().ok()).collect();
    match own.or_else(|| if all.len() == 1 { found.iter().find_map(|r| Some((r.currency.clone().ok()?, r.source))) } else { None }) {
        Some((v, s)) if !conflict || all.len() < 2 => { fields.insert("currency".into(), json!({"value": v, "source": s})); }
        _ => { missing.push("currency"); fields.insert("currency".into(), null(if all.len() > 1 { format!("sources disagree: {}", all.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) } else { why(&|r| r.currency.as_ref().err().cloned()) })); }
    }
    field!("stock", stock);
    // A list with names says more than one with numbers only.
    let listed = |r: &&Found| r.variants.as_ref().is_ok_and(|v| json::distinct(v.iter().map(|v| &v.name)));
    match found.iter().find(listed).or_else(|| found.iter().find(|r| r.variants.is_ok())) { Some(r) => { fields.insert("variants".into(), json!({"value": r.variants.as_ref().unwrap(), "source": r.source})); } None => { missing.push("variants"); fields.insert("variants".into(), null(why(&|r| r.variants.as_ref().err().cloned()))); } }
    // A heading alone does not make a product: error pages and lists have one too.
    if missing.len() == 4 && !named && fields["name"]["source"] == json!(Source::Html) { let h = fields["name"]["value"].clone(); missing.push("name"); fields.insert("name".into(), null(format!("nothing on this page is about a product; its heading is {h}"))); }
    let mut tried = vec![]; for r in &found { if r.source == Source::NetworkJson && !rendered { continue } tried.push(r.source); if r.score() == 5 { break } }
    Answer { fields, missing, conflict, best, tried }
}

struct Run { cfg: BrowserConfig, a: ProductArgs, url: String, rlight: Arc<AtomicU64>, chromium: u64, notes: Vec<String>, tried: Vec<String>, refused: bool }
/// How a load ended.
struct Seen { url: String, status: u16, challenge: Option<&'static str>, answer: Option<Answer>, engine: &'static str }
impl Seen {
    fn done(&self) -> bool { self.answer.as_ref().is_some_and(|a| a.missing.is_empty()) }
    /// The price counts more than the rest.
    fn worth(&self) -> usize { self.answer.as_ref().map_or(0, |a| 8 - a.missing.len() - 2 * a.missing.contains(&"price") as usize) }
    fn gone(&self) -> bool { matches!(self.status, 404 | 410) }
}
impl Run {
    fn judge(&mut self, engine: &'static str, url: &str, status: u16, headers: &[(String, String)], e: &Evidence, first: Option<Source>) -> Result<Seen> {
        let challenge = crate::challenge::from_headers(status, headers).or_else(|| if crate::challenge::suspicious(status, headers) { crate::challenge::from_body(&e.html) } else { None });
        let mut answer = None;
        if status < 400 && challenge.is_none() { let a = self::answer(e, first)?; for s in &a.tried { let t = format!("{engine}: {}", s.name()); if !self.tried.contains(&t) { self.tried.push(t) } } answer = Some(a) }
        else { self.notes.push(format!("{engine}: HTTP status {status}{}", challenge.map(|c| format!(", bot protection by {c}")).unwrap_or_default())) }
        Ok(Seen { url: url.into(), status, challenge, answer, engine })
    }
    async fn rlight(&mut self, first: Option<Source>) -> Result<Seen> {
        let b: Browser = crate::browser(self.cfg.clone())?; let cx = b.default_context(); let end = Instant::now() + self.a.timeout;
        let r = tokio::time::timeout(self.a.timeout, cx.fetch_raw(&self.url)).await.map_err(|_| anyhow::anyhow!("no answer in time"))??;
        let mime = r.headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-type")).map(|h| h.1.to_ascii_lowercase()).unwrap_or_default();
        if !mime.is_empty() && !mime.contains("html") && r.status < 400 { anyhow::bail!("not an HTML page: {mime}") }
        let html = rl_net::decoder_for(&r.headers, &r.body[..r.body.len().min(1024)]).decode(&r.body).0.into_owned();
        let mut e = Evidence { url: r.url.clone(), html, rendered: false, responses: vec![] };
        let seen = self.judge("rlight", &r.url, r.status, &r.headers, &e, first)?;
        if seen.done() || seen.answer.is_none() { return Ok(seen) }
        // The same document with its scripts; it is not loaded a second time.
        let p = b.new_page(PageOptions::default()).await?; let mut ev = p.events();
        p.goto(&r.url, NavOptions { html: Some(e.html.clone()), wait_until: WaitUntil::Load, stop_scripts: Some(LOAD + QUIET), timeout: self.a.timeout, wait_cap: Some(end.saturating_duration_since(Instant::now()).min(LOAD)), ..Default::default() }).await?;
        let (mut ids, mut last) = (vec![], seen); e.rendered = true;
        for step in 0..3 {
            // Each wait is longer: most pages have everything after `load`, some only when they are quiet.
            let left = end.saturating_duration_since(Instant::now()).min(b.config().settle_limit).min(QUIET); if step > 0 && left.is_zero() { break }
            // Time that runs out is no failure: what is there is read.
            if step > 0 { let _ = p.wait_until(if step == 1 { WaitUntil::NetworkIdle } else { WaitUntil::Settled }, left).await; }
            loop { match ev.try_recv() { Ok(x) => if let PageEvent::Response { id, mime, .. } = &*x { if mime.contains("json") { ids.push(*id) } }, Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {} Err(_) => break } }
            e.responses.clear(); for id in ids.iter().take(200) { if let Ok(b) = p.response_body(*id).await { e.responses.extend(serde_json::from_slice::<Value>(&b).ok()) } }
            e.html = p.dump(DumpFormat::Html, DumpOptions::default()).await?; e.url = p.url().await?;
            let now = self.judge("rlight", &e.url, r.status, &r.headers, &e, first)?; if now.worth() >= last.worth() { last = now } if last.done() { break }
        }
        let _ = p.close().await; Ok(last)
    }
    async fn chromium(&mut self, first: Option<Source>) -> Result<Seen> {
        let o = chromium::Options { program: self.a.chrome.clone(), proxy: self.cfg.proxy.clone(), user_agent: self.cfg.user_agent.clone(), private: self.cfg.allow_private_network, insecure: self.cfg.insecure_tls, timeout: self.a.timeout };
        let l = chromium::load(&self.url, &o).await?; self.chromium += l.bytes;
        let e = Evidence { url: l.url.clone(), html: l.html, rendered: true, responses: l.responses };
        self.judge("chromium", &l.url, l.status, &l.headers, &e, first)
    }
    async fn go(&mut self, engine: &str, first: Option<Source>, kept: &mut Option<Seen>) {
        let r = if engine == "chromium" { self.chromium(first).await } else { self.rlight(first).await };
        match r {
            // A later engine wins only when it found more.
            Ok(s) => if kept.as_ref().is_none_or(|k| s.worth() > k.worth() || k.answer.is_none() && s.answer.is_some()) { *kept = Some(s) },
            Err(e) => { let t = format!("{e:#}"); self.refused |= t.contains("blocked by") || t.contains("robots"); self.notes.push(format!("{engine}: {t}")) }
        }
    }
}

pub async fn run(mut cfg: BrowserConfig, a: ProductArgs) -> Result<i32> {
    let t0 = Instant::now(); let url = crate::fetch::normalize(&a.url); let host = url::Url::parse(&url)?.host_str().unwrap_or("").to_string();
    let rlight = Arc::new(AtomicU64::new(0)); cfg.net.received = Some(rlight.clone());
    let known = if a.fresh { None } else { sites::get(&host) };
    let first = known.as_ref().and_then(|k| ORDER.into_iter().find(|s| s.name() == k.source));
    let order: &[&str] = match &*a.engine { "rlight" => &["rlight"], "chromium" => &["chromium"], _ if known.as_ref().is_some_and(|k| k.engine == "chromium") => &["chromium", "rlight"], _ => &["rlight", "chromium"] };
    // Chromium takes any address; one that Rlight's rules refuse must not get to it.
    let mut r = Run { cfg, a, url: url.clone(), rlight, chromium: 0, notes: vec![], tried: vec![], refused: false };
    if order[0] == "chromium" && r.cfg.obey_robots { r.notes.push("chromium: not used with --obey-robots".into()) }
    let mut kept = None;
    for e in order {
        if *e == "chromium" && (r.refused || r.cfg.obey_robots) { continue }
        r.go(e, first, &mut kept).await;
        if kept.as_ref().is_some_and(|k: &Seen| k.done() || k.gone()) { break }
    }
    let bytes = r.rlight.load(Ordering::Relaxed) + r.chromium;
    let status = match &kept { None => "failed", Some(k) if k.gone() => "not_found", Some(k) if k.challenge.is_some() || matches!(k.status, 401 | 403 | 407 | 429 | 451 | 503) => "blocked", Some(k) => match &k.answer { None => "failed", Some(a) if a.conflict => "conflict", Some(a) if a.missing.is_empty() => "ok", Some(a) if a.missing.len() == 5 => "no_product", Some(_) => "partial" } };
    let mut out = serde_json::Map::new();
    out.insert("url".into(), json!(kept.as_ref().map_or(&url, |k| &k.url))); out.insert("status".into(), json!(status));
    let engine = kept.as_ref().map(|k| k.engine);
    match kept.as_ref().and_then(|k| k.answer.as_ref()) {
        Some(a) => out.extend(a.fields.clone()),
        None => { let why = match &kept { Some(k) => format!("HTTP status {}{}", k.status, k.challenge.map(|c| format!(", bot protection by {c}")).unwrap_or_default()), None => format!("the page did not load: {}", r.notes.first().map_or("", |n| n)) }; for k in ["name", "price", "currency", "stock", "variants"] { out.insert(k.into(), json!({"value": null, "source": null, "reason": why})); } }
    }
    out.insert("http_status".into(), json!(kept.as_ref().map(|k| k.status))); out.insert("engine".into(), json!(engine));
    out.insert("mb".into(), json!((bytes as f64 / 100.0).round() / 1e4)); out.insert("ms".into(), json!(t0.elapsed().as_millis() as u64)); out.insert("tried".into(), json!(r.tried)); out.insert("notes".into(), json!(r.notes));
    if let Some((k, s)) = kept.as_ref().and_then(|k| Some((k, k.answer.as_ref()?.best?))) { if let Err(e) = sites::put(&host, sites::Site { engine: k.engine.into(), source: s.name().into() }) { eprintln!("rlight: cannot remember what worked for {host}: {e:#}") } }
    println!("{}", serde_json::to_string_pretty(&Value::Object(out))?);
    Ok(match status { "failed" => 1, "not_found" | "blocked" => 22, _ => 0 })
}
