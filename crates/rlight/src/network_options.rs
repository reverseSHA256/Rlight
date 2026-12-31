//! Network options shared by all commands.
use crate::fetch::duration;
use clap::Args;
use rl_net::{BotAuth, HttpVersion, NetOptions, ResourceKind};
use std::{path::PathBuf, time::Duration};

#[derive(Args, Clone, Default)]
#[command(next_help_heading = "Network options")]
pub struct NetArgs {
    /// Header for every request, "Name: value"; can be given more than once
    #[arg(long, global = true, value_parser = header, value_name = "HEADER")]
    pub header: Vec<(String, String)>,
    /// Text added at the end of the User-Agent
    #[arg(long, global = true, value_name = "TEXT")]
    pub user_agent_suffix: Option<String>,
    /// Bearer token for the proxy. RLIGHT_PROXY_BEARER_TOKEN keeps it out of the process list
    #[arg(long, global = true, value_name = "TOKEN")]
    pub proxy_bearer_token: Option<String>,
    /// Limit for opening a connection: 5, 5s or 500ms [default: 15s]
    #[arg(long, global = true, value_parser = duration, value_name = "TIME")]
    pub connect_timeout: Option<Duration>,
    /// Limit for each whole request, body included
    #[arg(long, global = true, value_parser = duration, value_name = "TIME")]
    pub transfer_timeout: Option<Duration>,
    /// Limit for loading one script file
    #[arg(long, global = true, value_parser = duration, value_name = "TIME")]
    pub script_timeout: Option<Duration>,
    /// Refuse larger responses: bytes, or with k, m or g
    #[arg(long, global = true, value_parser = size, value_name = "SIZE")]
    pub max_response_size: Option<usize>,
    /// Requests in flight at once
    #[arg(long, global = true, value_name = "N")]
    pub max_requests: Option<usize>,
    /// Requests in flight at once for one host
    #[arg(long, global = true, value_name = "N")]
    pub max_host_connections: Option<usize>,
    /// Open WebSockets at once; 0 = none
    #[arg(long, global = true, value_name = "N")]
    pub max_websockets: Option<usize>,
    /// Pause between page loads from one host
    #[arg(long, global = true, value_parser = duration, value_name = "TIME")]
    pub host_delay: Option<Duration>,
    /// Page loads from one host that need no pause
    #[arg(long, global = true, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=10000), value_name = "N")]
    pub host_burst: u32,
    /// PEM file with extra certificate authorities
    #[arg(long, global = true, value_name = "FILE")]
    pub ca_file: Vec<PathBuf>,
    /// Folder with PEM files of extra certificate authorities
    #[arg(long, global = true, value_name = "DIR")]
    pub ca_dir: Vec<PathBuf>,
    /// Of the types stylesheet, iframe, image, worker, beacon and media load only these; none = none of them. Scripts and
    /// fetch are not affected. Named style sheets, images and media are loaded for every element, not only when a script
    /// needs them [default: all but media]
    #[arg(long, global = true, value_delimiter = ',', value_parser = ["beacon", "iframe", "image", "media", "stylesheet", "worker", "none"], value_name = "TYPE")]
    pub load_resources: Vec<String>,
    /// Resource types that are not loaded. Wins over --load-resources
    #[arg(long, global = true, value_delimiter = ',', value_parser = ["script", "stylesheet", "image", "iframe", "worker", "fetch", "beacon", "media"], value_name = "TYPE")]
    pub skip_resources: Vec<String>,
    /// HTTP redirects to follow for one request
    #[arg(long, global = true, default_value_t = 20, value_name = "N")]
    pub max_redirects: usize,
    /// Page loads that pages may start one after the other; 0 = no limit
    #[arg(long, global = true, default_value_t = 50, value_name = "N")]
    pub max_navigations: u32,
    /// Block known trackers [default: on with --stealth]
    #[arg(long, global = true, value_parser = ["on", "off"], value_name = "on|off")]
    pub block_trackers: Option<String>,
    /// Keep the HTTP cache in this folder
    #[arg(long, global = true, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,
    /// Files kept in the cache folder, the oldest is removed first; 0 = no limit
    #[arg(long, global = true, default_value_t = 10_000, value_name = "N")]
    pub cache_entries: usize,
    /// HTTP version: auto, 1.1, or 2 (https must be HTTP/2; plain http stays at 1.1)
    #[arg(long, global = true, default_value = "auto", value_parser = ["auto", "1.1", "2"], value_name = "VERSION")]
    pub http_version: String,
    /// Key exchange groups offered in every TLS connection, best first, such as "X25519MLKEM768:X25519:P-256"
    #[arg(long, global = true, value_delimiter = ':', value_name = "GROUPS")]
    pub http_curves: Vec<String>,
    /// Sign requests with this Ed25519 private key (PEM file), see Web Bot Auth. WebSocket requests are not signed
    #[arg(long, global = true, value_name = "FILE")]
    pub web_bot_auth_key_file: Option<PathBuf>,
    /// JWK thumbprint of the public key. It is worked out from the key; when given, it must match.
    // One in 64 of these ids starts with "-"
    #[arg(long, global = true, value_name = "ID", allow_hyphen_values = true)]
    pub web_bot_auth_keyid: Option<String>,
    /// Your domain, sent as Signature-Agent. It serves /.well-known/http-message-signatures-directory
    #[arg(long, global = true, value_name = "DOMAIN")]
    pub web_bot_auth_domain: Option<String>,
    /// Form of Signature-Agent: string (what Cloudflare reads) or dictionary (newest draft)
    #[arg(long, global = true, default_value = "string", value_parser = ["string", "dictionary"], value_name = "FORM")]
    pub web_bot_auth_agent_format: String,
    /// Let scripts read responses of other origins without permission. Unsafe
    #[arg(long, global = true)]
    pub disable_cors: bool,
    /// Load cookies from a JSON or Netscape file
    #[arg(long, global = true, value_name = "FILE")]
    pub cookies: Vec<PathBuf>,
    /// Load cookies from this file if it exists, and save them there
    #[arg(long, global = true, value_name = "FILE")]
    pub cookie_jar: Option<PathBuf>,
}
impl NetArgs {
    pub fn options(&self) -> NetOptions {
        let (skip, load) = resources(&self.load_resources, &self.skip_resources);
        NetOptions {
            received: None,
            headers: self.header.clone(), user_agent_suffix: self.user_agent_suffix.clone(), proxy_bearer_token: self.proxy_bearer_token.clone(),
            connect_timeout: self.connect_timeout, transfer_timeout: self.transfer_timeout, script_timeout: self.script_timeout,
            max_response_bytes: self.max_response_size.unwrap_or(0), max_requests: self.max_requests.unwrap_or(0), max_host_requests: self.max_host_connections.unwrap_or(0),
            max_websockets: self.max_websockets, host_delay: self.host_delay.unwrap_or_default(), host_burst: self.host_burst,
            ca_files: self.ca_file.clone(), ca_dirs: self.ca_dir.clone(), skip, load,
            max_redirects: self.max_redirects, max_navigations: self.max_navigations, block_trackers: self.block_trackers.as_deref().map(|s| s == "on"),
            cache_dir: self.cache_dir.clone(), cache_entries: self.cache_entries, http_version: match self.http_version.as_str() { "1.1" => HttpVersion::Http1, "2" => HttpVersion::Http2, _ => HttpVersion::Auto }, tls_groups: self.http_curves.clone(),
            bot_auth: self.web_bot_auth_key_file.clone().map(|key_file| BotAuth { key_file, key_id: self.web_bot_auth_keyid.clone(), domain: self.web_bot_auth_domain.clone(), dictionary: self.web_bot_auth_agent_format == "dictionary" }), cors: !self.disable_cors,
            cookie_files: self.cookies.clone(), cookie_jar: self.cookie_jar.clone(),
        }
    }
}
fn kinds(s: &str) -> &'static [ResourceKind] {
    match s {
        "script" => &[ResourceKind::Script], "stylesheet" => &[ResourceKind::Stylesheet], "image" => &[ResourceKind::Image], "iframe" => &[ResourceKind::Subdocument],
        "fetch" => &[ResourceKind::Fetch, ResourceKind::Xhr], "beacon" => &[ResourceKind::Ping], "worker" => &[ResourceKind::Worker], "media" => &[ResourceKind::Media], _ => &[],
    }
}
/// --load-resources and --skip-resources -> (never load, load for every element).
fn resources(load: &[String], skip: &[String]) -> (Vec<ResourceKind>, Vec<ResourceKind>) {
    let all = |l: &[String]| l.iter().flat_map(|s| kinds(s)).copied().collect::<Vec<_>>();
    let (mut off, mut on) = (all(skip), all(load));
    if !load.is_empty() { for k in ["stylesheet", "iframe", "image", "worker", "beacon", "media"].into_iter().flat_map(kinds) { if !on.contains(k) { off.push(*k) } } }
    on.retain(|k| !off.contains(k));
    (off, on)
}
fn header(s: &str) -> Result<(String, String), String> {
    let (k, v) = s.split_once(':').ok_or("write it as \"Name: value\"")?;
    if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) { return Err("bad header name".into()) }
    if v.bytes().any(|b| b < 32 && b != 9 || b == 127) { return Err("bad header value".into()) }
    Ok((k.to_ascii_lowercase(), v.trim().into()))
}
fn size(s: &str) -> Result<usize, String> {
    let s = s.trim().to_ascii_lowercase();
    let (n, m) = match s.as_bytes().last() { Some(b'k') => (&s[..s.len() - 1], 1 << 10), Some(b'm') => (&s[..s.len() - 1], 1 << 20), Some(b'g') => (&s[..s.len() - 1], 1 << 30), _ => (&s[..], 1usize) };
    n.parse::<usize>().ok().and_then(|n| n.checked_mul(m)).filter(|n| *n > 0).ok_or_else(|| "use a number above 0, with k, m or g if needed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn values() {
        assert_eq!((size("4k"), size("10"), size("0").is_err(), size("x").is_err()), (Ok(4096), Ok(10), true, true));
        assert_eq!(header("X-A:  b: c"), Ok(("x-a".into(), "b: c".into())));
        use ResourceKind::*;
        let r = |a: &[&str], b: &[&str]| { let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>(); resources(&v(a), &v(b)) };
        assert_eq!(r(&[], &[]), (vec![], vec![]));
        assert_eq!(r(&["none"], &[]), (vec![Stylesheet, Subdocument, Image, Worker, Ping, Media], vec![]));
        assert_eq!(r(&["image", "media", "iframe"], &["media", "fetch"]), (vec![Media, Fetch, Xhr, Stylesheet, Worker, Ping], vec![Image, Subdocument]));
        assert!(header("no colon").is_err() && header("a b: c").is_err() && header("a: b\nc: d").is_err());
    }
}
