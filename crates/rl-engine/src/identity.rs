//! Who the browser says it is: user agent, client hints, screen, languages, place. One source for requests and page JS.
use crate::api::{BrowserConfig, Viewport};
use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IdentityOptions {
    /// Name from `profiles()`, or "rotate": one is picked for each `Browser` (by the seed, if there is one).
    #[serde(skip_serializing_if = "Option::is_none")] pub profile: Option<String>,
    /// Same seed = same fingerprint values. Without it stealth mode draws new ones for each browser and context.
    #[serde(skip_serializing_if = "Option::is_none")] pub seed: Option<u32>,
    /// IANA name. The first `Browser` makes it the zone of the process, see `claim_process`.
    #[serde(skip_serializing_if = "Option::is_none")] pub timezone: Option<String>,
    /// BCP 47 tag
    #[serde(skip_serializing_if = "Option::is_none")] pub locale: Option<String>,
    /// Latitude, longitude, accuracy in metres
    #[serde(skip_serializing_if = "Option::is_none")] pub geolocation: Option<[f64; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Profile {
    pub name: &'static str, pub platform: &'static str, pub platform_version: &'static str, pub model: &'static str,
    pub viewport: Viewport, pub screen: (u32, u32), pub cores: u32, pub memory_gb: u32,
    #[serde(skip)] system: &'static str, // the part of the user agent in brackets
}
const fn desktop(name: &'static str, platform: &'static str, platform_version: &'static str, system: &'static str, size: (u32, u32, f32), screen: (u32, u32), cores: u32) -> Profile {
    Profile { name, platform, platform_version, model: "", system, viewport: Viewport { width: size.0, height: size.1, device_scale_factor: size.2, mobile: false }, screen, cores, memory_gb: 8 }
}
const fn phone(name: &'static str, platform_version: &'static str, model: &'static str, size: (u32, u32, f32), screen: (u32, u32), cores: u32) -> Profile {
    Profile { name, platform: "android", platform_version, model, system: "Linux; Android 10; K", viewport: Viewport { width: size.0, height: size.1, device_scale_factor: size.2, mobile: true }, screen, cores, memory_gb: 8 }
}
const WIN: &str = "Windows NT 10.0; Win64; x64";
const MAC: &str = "Macintosh; Intel Mac OS X 10_15_7";
const LINUX: &str = "X11; Linux x86_64";
/// The first profile of a platform is its default.
static PROFILES: &[Profile] = &[
    desktop("windows-desktop", "windows", "15.0.0", WIN, (1280, 720, 1.0), (1920, 1080), 8),
    desktop("windows-laptop", "windows", "15.0.0", WIN, (1536, 730, 1.25), (1536, 864), 12),
    desktop("macos-desktop", "macos", "14.5.0", MAC, (1280, 720, 1.0), (1920, 1080), 8),
    desktop("macos-laptop", "macos", "14.5.0", MAC, (1470, 797, 2.0), (1470, 956), 8),
    desktop("linux-desktop", "linux", "6.5.0", LINUX, (1280, 720, 1.0), (1920, 1080), 8),
    phone("android-galaxy-s23", "14.0.0", "SM-S911B", (360, 657, 3.0), (360, 780), 8),
    phone("android-pixel-8", "14.0.0", "Pixel 8", (412, 785, 2.625), (412, 915), 9),
];
pub fn profiles() -> &'static [Profile] { PROFILES }

#[derive(Clone, Debug)]
pub struct Identity { pub profile: Profile, pub user_agent: String, pub languages: Vec<String>, pub accept_language: String, pub seed: Option<u32>, pub fixed_seed: bool, pub geolocation: Option<[f64; 3]>, pub timezone: Option<String>, pub locale: Option<String> }

impl Identity {
    /// A fixed seed gives every context the same values; a drawn one gives each context its own. 0 = plain values.
    pub fn context_seed(&self, ctx: u64) -> u32 {
        match (self.seed, self.fixed_seed) { (None, _) => 0, (Some(s), true) => s.max(1), (Some(s), false) => (s ^ (ctx as u32).wrapping_mul(0x9E37_79B1)).max(1) }
    }
}
fn platform_of(ua: &str) -> Option<&'static str> {
    [("Android", "android"), ("Windows", "windows"), ("Macintosh", "macos"), ("X11", "linux")].into_iter().find(|(k, _)| ua.contains(k)).map(|x| x.1)
}
fn host() -> &'static str { if cfg!(target_os = "macos") { "macos" } else if cfg!(windows) { "windows" } else { "linux" } }
fn default_of(platform: &str) -> Profile { *PROFILES.iter().find(|p| p.platform == platform).expect("every platform has a profile") }

/// "de-DE" -> de-DE, de, en-US, en
pub(crate) fn languages(locale: &str) -> Vec<String> {
    let mut l = vec![locale.to_string()];
    let base = locale.split('-').next().unwrap_or(locale);
    if base != "en" { l.push(base.into()) }
    l.extend(["en-US".into(), "en".into()]);
    let mut seen = std::collections::HashSet::new(); l.retain(|x| seen.insert(x.clone())); l
}
pub(crate) fn accept_language(l: &[String]) -> String {
    l.iter().enumerate().map(|(i, x)| if i == 0 { x.clone() } else { format!("{x};q=0.{}", 10usize.saturating_sub(i).max(1)) }).collect::<Vec<_>>().join(",")
}
pub(crate) fn canonical_locale(s: &str) -> Result<String> {
    let parts: Vec<&str> = s.split(['-', '_']).collect();
    ensure!(matches!(parts[0].len(), 2 | 3) && parts[0].bytes().all(|b| b.is_ascii_alphabetic()) && parts[1..].iter().all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric())), "bad locale {s:?}: use a tag like de-DE");
    Ok(parts.iter().enumerate().map(|(i, p)| match p.len() { _ if i == 0 => p.to_lowercase(), 2 => p.to_uppercase(), 4 => p[..1].to_uppercase() + &p[1..].to_lowercase(), _ => p.to_lowercase() }).collect::<Vec<_>>().join("-"))
}

pub fn resolve(cfg: &BrowserConfig) -> Result<Identity> {
    let o = &cfg.identity;
    let platform = match cfg.platform.as_deref() { None => None, Some("host") => Some(host()), Some(p) if PROFILES.iter().any(|x| x.platform == p) => Some(PROFILES.iter().find(|x| x.platform == p).unwrap().platform), Some(p) => bail!("unknown platform {p:?}") };
    let ua_platform = cfg.user_agent.as_deref().and_then(platform_of);
    let want = platform.or(ua_platform);
    let profile = match o.profile.as_deref() {
        None => default_of(want.unwrap_or(host())),
        Some("rotate") => {
            let fit: Vec<&Profile> = PROFILES.iter().filter(|p| want.is_none_or(|w| w == p.platform)).collect();
            let n = match o.seed { Some(s) => s, None => random()? };
            *fit[n as usize % fit.len()]
        }
        Some(n) => match PROFILES.iter().find(|p| p.name == n) { Some(p) => *p, None => bail!("unknown profile {n:?}; known: rotate, {}", PROFILES.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")) },
    };
    for (what, p) in [("platform", platform), ("user agent", ua_platform)] {
        if let Some(p) = p { ensure!(p == profile.platform, "the {what} says {p}, but the profile is {} ({})", profile.name, profile.platform) }
    }
    let user_agent = cfg.user_agent.clone().unwrap_or_else(|| {
        let d = rl_net::default_user_agent(); let (a, z) = (d.find('(').unwrap_or(0), d.find(')').unwrap_or(0));
        let ua = format!("{}{}{}", &d[..=a], profile.system, &d[z..]);
        if profile.viewport.mobile { ua.replace(" Safari/", " Mobile Safari/") } else { ua }
    });
    if let Some([lat, lon, acc]) = o.geolocation { ensure!((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && acc.is_finite() && acc >= 0.0, "bad geolocation: latitude is -90 to 90, longitude -180 to 180, accuracy 0 or more") }
    let locale = o.locale.as_deref().map(canonical_locale).transpose()?;
    let languages = languages(locale.as_deref().unwrap_or("en-US"));
    let seed = match (o.seed, cfg.stealth) { (Some(s), _) => Some(s), (None, true) => Some(random()?), _ => None };
    Ok(Identity { profile, user_agent, accept_language: accept_language(&languages), languages, seed, fixed_seed: o.seed.is_some(), geolocation: o.geolocation, timezone: o.timezone.clone(), locale })
}
fn random() -> Result<u32> { let mut b = [0; 4]; getrandom::fill(&mut b).map_err(|e| anyhow!("no random numbers: {e}"))?; Ok(u32::from_ne_bytes(b)) }

/// Time zone (None = that of the computer) and locale that V8 itself uses in this process.
struct Process { timezone: Option<String>, host: String, locale: String }
static PROCESS: OnceLock<Process> = OnceLock::new();
/// ICU has one default time zone and one default locale per process: the first browser decides them, before the first
/// isolate starts. Its pages then use V8's own functions. All others go through `differs`.
pub fn claim_process(id: &Identity) -> Result<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if PROCESS.get().is_some() { if let Some(z) = &id.timezone { crate::timezone::check(z).map_err(|_| unknown_zone(z))?; } return Ok(()) }
    let mut host = String::new();
    if let Some(z) = &id.timezone {
        crate::init_v8(); host = v8::icu::get_default_time_zone();
        if !v8::icu::set_default_time_zone(z) { return Err(unknown_zone(z)) }
    }
    // Pages always see en-US in navigator.language and accept-language by default, so Intl must agree.
    let locale = id.locale.clone().unwrap_or_else(|| "en-US".into()); v8::icu::set_default_locale(&locale);
    let _ = PROCESS.set(Process { timezone: id.timezone.clone(), host, locale });
    Ok(())
}
fn unknown_zone(z: &str) -> anyhow::Error { anyhow!("unknown time zone {z:?}; use a name like Europe/Berlin") }
pub fn process_locale() -> &'static str { PROCESS.get().map_or("en-US", |p| &p.locale) }
/// Time zone and locale that a page has to get from `js/28-timezone.js`, because V8 would use others.
pub fn differs(timezone: Option<&str>, locale: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(p) = PROCESS.get() else { return (None, None) };
    let zone = if timezone == p.timezone.as_deref() { None } else { Some(timezone.unwrap_or(&p.host).to_string()) };
    let locale = locale.unwrap_or("en-US"); (zone, (locale != p.locale).then(|| locale.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cfg(platform: Option<&str>, ua: Option<&str>, identity: IdentityOptions) -> BrowserConfig { BrowserConfig { platform: platform.map(Into::into), user_agent: ua.map(Into::into), identity, ..Default::default() } }
    #[test] fn user_agent_follows_the_platform() {
        for (p, part) in [("windows", "Windows NT 10.0"), ("macos", "Mac OS X"), ("linux", "X11; Linux"), ("android", "Android 10; K")] {
            let i = resolve(&cfg(Some(p), None, Default::default())).unwrap();
            assert!(i.user_agent.contains(part) && i.user_agent.contains("Chrome/"), "{}", i.user_agent);
            assert_eq!(i.user_agent.contains("Mobile Safari/"), p == "android");
        }
    }
    #[test] fn contradictions_are_errors() {
        let e = |c: BrowserConfig| resolve(&c).unwrap_err().to_string();
        assert!(e(cfg(Some("windows"), Some("Mozilla/5.0 (Macintosh)"), Default::default())).contains("user agent says macos"));
        assert!(e(cfg(Some("windows"), None, IdentityOptions { profile: Some("android-pixel-8".into()), ..Default::default() })).contains("platform says windows"));
        assert!(e(cfg(None, None, IdentityOptions { profile: Some("nope".into()), ..Default::default() })).contains("unknown profile"));
        assert!(e(cfg(None, None, IdentityOptions { geolocation: Some([91.0, 0.0, 1.0]), ..Default::default() })).contains("bad geolocation"));
        assert!(resolve(&cfg(Some("windows"), Some("MyBot/1.0"), Default::default())).is_ok());
    }
    #[test] fn a_mobile_user_agent_brings_the_phone_screen() { assert!(resolve(&cfg(None, Some("Mozilla/5.0 (Linux; Android 10; K) Chrome/158.0.0.0 Mobile Safari/537.36"), Default::default())).unwrap().profile.viewport.mobile) }
    #[test] fn languages_match_chrome() {
        let a = |l: &str| resolve(&cfg(None, None, IdentityOptions { locale: Some(l.into()), ..Default::default() })).unwrap().accept_language;
        assert_eq!(a("en-US"), "en-US,en;q=0.9"); assert_eq!(a("de_de"), "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7"); assert_eq!(a("en-GB"), "en-GB,en-US;q=0.9,en;q=0.8");
        assert!(resolve(&cfg(None, None, IdentityOptions { locale: Some("german!".into()), ..Default::default() })).is_err());
    }
    #[test] fn rotation_is_fixed_by_the_seed_and_keeps_the_platform() {
        let r = |s| resolve(&cfg(Some("windows"), None, IdentityOptions { profile: Some("rotate".into()), seed: Some(s), ..Default::default() })).unwrap().profile;
        assert_eq!(r(5), r(5)); assert_ne!(r(5), r(6)); assert!((0..9).all(|s| r(s).platform == "windows"));
    }
}
