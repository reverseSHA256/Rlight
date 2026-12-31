//! The calls into rl-layout and rl-agent, kept in one place.
use anyhow::{Result, bail};
use rl_engine::{Browser, Page};
use serde_json::{Value, json};
use crate::secrets::Secrets;
use std::{sync::Arc, time::Duration};

pub async fn png(b: &Browser, page: &Page, full_page: bool) -> Result<Vec<u8>> {
    rl_layout::screenshot(page, b, rl_layout::ScreenshotOptions { full_page, ..Default::default() }).await
}
pub async fn pdf(b: &Browser, page: &Page) -> Result<Vec<u8>> { rl_layout::pdf(page, b, rl_layout::PdfOptions::default()).await }
pub async fn extract(page: &Page, schema: &Value) -> Result<Value> { rl_agent::extract(page, schema).await }
pub async fn cookie_banner(page: &Page, accept: bool) -> Result<Value> { rl_agent::cookie_banner(page, accept).await }
pub async fn classify(page: &Page, a: &Value, hide: impl Fn(String) -> String + Send + Sync) -> Result<Value> { rl_agent::classify_page(page, a, &hide).await }
/// The first page of the script is the given one, more pages open next to it and are closed at the end. It writes new files below `files` only.
pub async fn run(b: &Browser, page: &Page, source: &str, timeout: Duration, secrets: Arc<Secrets>, files: std::path::PathBuf) -> Result<Value> {
    let o = rl_agent::RunOptions { timeout, context: Some(page.context().clone()), page: Some(page.clone()), on_secret: Some(Arc::new(move |k, v| secrets.used(k, v))), write_below: Some(files), ..Default::default() };
    match rl_agent::run_script(b, source, o).await {
        Ok(out) => { let mut v = json!({"value": out.value, "console": out.console}); if !out.notes.is_empty() { v["notes"] = json!(out.notes) } Ok(v) }
        Err(e) => match e.downcast_ref::<rl_agent::ScriptError>() {
            Some(s) if !s.console.is_empty() => bail!("{}\nOutput before the failure:\n{}", s.message, s.console.join("\n")),
            _ => Err(e),
        },
    }
}
