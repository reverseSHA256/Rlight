//! What worked for a site the last time: product-sites.json in the configuration folder.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site { pub engine: String, pub source: String }
type Sites = BTreeMap<String, Site>;
fn file() -> anyhow::Result<PathBuf> { Ok(crate::identity::config_dir()?.join("product-sites.json")) }
fn all() -> Sites { file().ok().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
pub fn get(host: &str) -> Option<Site> { all().remove(host) }
pub fn put(host: &str, s: Site) -> anyhow::Result<()> {
    let f = file()?; let mut m = all(); if m.get(host) == Some(&s) { return Ok(()) }
    m.insert(host.into(), s); if let Some(d) = f.parent() { std::fs::create_dir_all(d)? }
    // Another process must never see half a file.
    let t = f.with_extension(format!("{}.tmp", std::process::id())); std::fs::write(&t, serde_json::to_vec_pretty(&m)?)?; Ok(std::fs::rename(t, f)?)
}
