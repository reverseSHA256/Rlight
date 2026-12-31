//! Saved identities: one JSON file per name.
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use std::{io::Write, path::{Path, PathBuf}};

#[derive(Subcommand)]
pub enum IdentityCmd {
    /// Save the browser options given (--proxy, --user-agent, --platform, --profile, --fingerprint-seed, --timezone, --locale, --geolocation, --stealth, --storage-dir) under a name
    Add { name: String, /// Replace an existing identity
        #[arg(long)] force: bool },
    /// Print the saved identities, one JSON object per line
    List,
    /// Print one saved identity; proxy passwords are masked
    Show { name: String },
    /// Print the built-in browser profiles, one JSON object per line
    Profiles,
    /// Delete an identity (its storage folder is kept)
    Remove { name: String },
}
#[derive(Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Identity {
    #[serde(skip_serializing_if = "Option::is_none")] pub proxy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub user_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub platform: Option<String>,
    pub stealth: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub storage_dir: Option<PathBuf>,
    #[serde(flatten)] pub options: rl_engine::IdentityOptions,
}
/// Latitude, longitude, accuracy in metres
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place(pub [f64; 3]);
pub fn place(s: &str) -> Result<Place, String> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>().map_err(|_| "use LAT,LON or LAT,LON,METRES")?;
    match v[..] { [a, b] => Ok(Place([a, b, 10.0])), [a, b, c] => Ok(Place([a, b, c])), _ => Err("use LAT,LON or LAT,LON,METRES".into()) }
}
fn dir() -> Result<PathBuf> { Ok(config_dir()?.join("identities")) }
pub fn config_dir() -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("RLIGHT_CONFIG_DIR") { return Ok(PathBuf::from(d)) }
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".config")));
    Ok(base.context("no home folder; set RLIGHT_CONFIG_DIR")?.join("rlight"))
}
fn file(dir: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.starts_with('.') || !name.chars().all(|c| c.is_alphanumeric() || "-_.@".contains(c)) {
        bail!("bad identity name {name:?}: use letters, digits, '-', '_', '.' and '@'")
    }
    Ok(dir.join(format!("{name}.json")))
}
pub fn load(name: &str) -> Result<Identity> {
    let f = file(&dir()?, name)?;
    let s = std::fs::read_to_string(&f).with_context(|| format!("identity {name:?} not found ({})", f.display()))?;
    serde_json::from_str(&s).with_context(|| format!("broken identity file {}", f.display()))
}
fn save(f: &Path, id: &Identity, force: bool) -> Result<()> {
    if f.exists() && !force { bail!("{} exists; use --force to replace it", f.display()) }
    if let Some(d) = f.parent() { std::fs::create_dir_all(d)? }
    let tmp = f.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); } // may hold proxy passwords
    o.open(&tmp)?.write_all(&serde_json::to_vec_pretty(id)?)?;
    std::fs::rename(&tmp, f)?;
    Ok(())
}
fn masked(p: &str) -> String {
    match url::Url::parse(p) { Ok(mut u) if u.password().is_some() => { let _ = u.set_password(Some("***")); u.to_string() } _ => p.to_string() }
}
pub fn run(cmd: IdentityCmd, g: &crate::Global) -> Result<()> {
    let dir = dir()?;
    match cmd {
        IdentityCmd::Add { name, force } => {
            let storage_dir = g.storage_dir.as_ref().map(std::path::absolute).transpose()?;
            // a broken identity must fail now, not at its first use
            let id = Identity { proxy: g.proxy.clone(), user_agent: g.user_agent.clone(), platform: g.platform.clone(), stealth: g.stealth, storage_dir, options: g.identity_options(Default::default()) };
            rl_engine::identity::resolve(&rl_engine::BrowserConfig { user_agent: id.user_agent.clone(), platform: id.platform.clone(), stealth: id.stealth, identity: id.options.clone(), ..Default::default() })?;
            if let Some(z) = &id.options.timezone { rl_engine::check_timezone(z)?; }
            save(&file(&dir, &name)?, &id, force)
        }
        IdentityCmd::List => {
            let mut names: Vec<String> = match std::fs::read_dir(&dir) {
                Ok(d) => d.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(String::from)).collect(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
                Err(e) => return Err(e.into()),
            };
            names.sort();
            for n in names {
                let mut v = match load(&n) { Ok(mut i) => { i.proxy = i.proxy.as_deref().map(masked); serde_json::to_value(i)? } Err(e) => serde_json::json!({"error": format!("{e:#}")}) };
                v["name"] = n.into();
                println!("{v}");
            }
            Ok(())
        }
        IdentityCmd::Show { name } => {
            let mut i = load(&name)?;
            i.proxy = i.proxy.as_deref().map(masked);
            let mut v = serde_json::to_value(i)?;
            v["name"] = name.into();
            println!("{v:#}");
            Ok(())
        }
        IdentityCmd::Profiles => { for p in rl_engine::profiles() { println!("{}", serde_json::to_string(p)?) } Ok(()) }
        IdentityCmd::Remove { name } => std::fs::remove_file(file(&dir, &name)?).with_context(|| format!("cannot remove identity {name:?}")),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn names_stay_in_the_folder() {
        for n in ["", "../a", "a/b", ".x", "a b"] { assert!(file(Path::new("/d"), n).is_err(), "{n}") }
        assert_eq!(file(Path::new("/d"), "work-1").unwrap(), Path::new("/d/work-1.json"));
    }
    #[test] fn options_survive_the_file() {
        let i = Identity { stealth: true, options: rl_engine::IdentityOptions { seed: Some(7), locale: Some("de-DE".into()), geolocation: Some([1.5, 2.0, 3.0]), ..Default::default() }, ..Default::default() };
        assert_eq!(serde_json::from_str::<Identity>(&serde_json::to_string(&i).unwrap()).unwrap(), i);
        assert_eq!(serde_json::from_str::<Identity>(r#"{"stealth":true}"#).unwrap().options, Default::default());
    }
    #[test] fn places() { assert_eq!(place("52.5, 13.4").unwrap().0, [52.5, 13.4, 10.0]); assert!(place("52.5").is_err() && place("a,b").is_err()) }
    #[test] fn passwords_are_masked() { assert_eq!(masked("http://u:secret@h:1/"), "http://u:***@h:1/") }
}
