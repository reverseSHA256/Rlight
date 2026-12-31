//! Command line front end. Parses flags, builds one Browser, hands over to a command.
#[cfg(target_os = "macos")]
mod memory;
mod challenge;
mod fetch;
mod identity;
mod limits;
mod log;
mod network_options;
mod product;
mod render;
mod worker;
use anyhow::{Context as _, Result, bail};
use clap::{error::ErrorKind, parser::ValueSource, ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use rl_engine::{Browser, BrowserConfig};
use std::{ffi::OsString, io::Write, path::PathBuf, sync::atomic::Ordering::Relaxed, time::Duration};

// Not on macOS: there mimalloc keeps up to 90 MB more than the system's memory manager, and pages do not load faster with it.
#[cfg(not(target_os = "macos"))]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: memory::Blocks = memory::Blocks;

/// Headless browser built for bulk page loads.
#[derive(Parser)]
#[command(name = "rlight", version, about, propagate_version = true, max_term_width = 100,
    after_help = "Every option can also be set as RLIGHT_<OPTION>, for example RLIGHT_PROXY or RLIGHT_USER_AGENT.")]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Clone, Default)]
#[command(next_help_heading = "Browser options")]
pub struct Global {
    /// Proxy for all requests: http://, https:// or socks5://, with user:pass@ if needed
    #[arg(long, global = true, value_name = "URL")]
    pub proxy: Option<String>,
    #[arg(long, global = true, value_name = "UA")]
    pub user_agent: Option<String>,
    /// Look like a regular desktop browser
    #[arg(long, global = true)]
    pub stealth: bool,
    /// Platform reported to pages
    #[arg(long, global = true, value_parser = ["windows", "macos", "linux", "android", "host"])]
    pub platform: Option<String>,
    /// Browser profile: a name from `rlight identity profiles`, or rotate to pick one at random
    #[arg(long, global = true, value_name = "NAME")]
    pub profile: Option<String>,
    /// Fixed seed for the fingerprint values; without it --stealth draws new ones each time
    #[arg(long, global = true, value_name = "N")]
    pub fingerprint_seed: Option<u32>,
    /// Time zone of pages, for example Europe/Berlin
    #[arg(long, global = true, value_name = "ZONE")]
    pub timezone: Option<String>,
    /// Language of pages and requests, for example de-DE
    #[arg(long, global = true, value_name = "TAG")]
    pub locale: Option<String>,
    /// Place reported by navigator.geolocation
    #[arg(long, global = true, allow_hyphen_values = true, value_name = "LAT,LON[,METRES]", value_parser = identity::place)]
    pub geolocation: Option<identity::Place>,
    /// Longest wait after load for requests, and for timers of a page that does not show its content yet [default: 15]
    #[arg(long, global = true, value_name = "TIME", value_parser = fetch::duration)]
    pub settle_limit: Option<Duration>,
    /// Skip pages that robots.txt disallows
    #[arg(long, global = true)]
    pub obey_robots: bool,
    /// Allow requests to private and loopback addresses
    #[arg(long, global = true)]
    pub allow_private_network: bool,
    /// Filter list files (EasyList format)
    #[arg(long, global = true, value_delimiter = ',', value_name = "FILE")]
    pub adblock_lists: Vec<PathBuf>,
    /// URL patterns to block, * is a wildcard
    #[arg(long, global = true, value_delimiter = ',', value_name = "PATTERN")]
    pub block_urls: Vec<String>,
    /// IP ranges to block; a leading '-' allows the range instead
    #[arg(long, global = true, value_delimiter = ',', allow_hyphen_values = true, value_name = "CIDR")]
    pub block_cidrs: Vec<String>,
    /// Keep cookies and localStorage in this folder
    #[arg(long, global = true, value_name = "DIR")]
    pub storage_dir: Option<PathBuf>,
    /// Use a saved identity (see `rlight identity`)
    #[arg(long, global = true, value_name = "NAME")]
    pub identity: Option<String>,
    #[arg(long, global = true, allow_hyphen_values = true, value_name = "FLAGS")]
    pub v8_flags: Option<String>,
    /// Worker threads, 0 = one per core
    #[arg(long, global = true, default_value_t = 0, value_name = "N")]
    pub workers: usize,
    /// Fresh V8 isolate for every page (slower, stronger separation)
    #[arg(long, global = true)]
    pub isolate_per_page: bool,
    /// Accept any TLS certificate. Unsafe
    #[arg(long, global = true)]
    pub insecure_disable_tls_host_verification: bool,
    /// Extra fonts for screenshots and PDF: a folder or a font file
    #[arg(long, global = true, value_delimiter = ',', value_name = "PATH")]
    pub font_dir: Vec<PathBuf>,
    /// Page log on stderr: warn = script errors and failed requests, info = all console output and opened pages, debug = every request
    #[arg(long, global = true, default_value = "error", value_parser = log::LEVELS)]
    pub log_level: String,
    /// Log level of single areas (console, script, net, page, all), for example net=debug,script=off.
    /// A bare name or -name hides an area, +name shows it at --log-level; the last rule wins
    #[arg(long, global = true, value_delimiter = ',', allow_hyphen_values = true, value_parser = log::rule, value_name = "AREA[=LEVEL]")]
    pub log_filter: Vec<log::Rule>,
    #[command(flatten)]
    pub net: network_options::NetArgs,
    #[command(flatten)]
    pub limits: limits::LimitArgs,
}

#[derive(Subcommand)]
enum Cmd {
    /// Load pages and print their content
    Fetch(fetch::FetchArgs),
    /// Load many pages and print one value for each
    Scrape(fetch::ScrapeArgs),
    /// Read a product page: name, price, currency, stock and variants as JSON
    Product(product::ProductArgs),
    /// Read commands as JSON lines on stdin and answer on stdout, for example {"id":1,"cmd":"goto","url":"example.com"}
    Worker,
    /// Start a CDP / WebDriver BiDi server
    Serve(ServeArgs),
    /// Start an MCP server (stdio by default)
    Mcp(McpArgs),
    /// Drive the browser with a language model, or interactively
    Agent(AgentArgs),
    /// Run an automation script
    Run(RunArgs),
    /// Manage saved identities
    #[command(subcommand)]
    Identity(identity::IdentityCmd),
    /// Print a shell completion script
    Completion { shell: clap_complete::Shell },
    /// Print the version
    Version,
}

#[derive(Args)]
pub struct ServeArgs {
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, default_value_t = 9222)]
    pub port: u16,
    /// Listen on a Unix socket instead of TCP
    #[arg(long, value_name = "PATH")]
    pub unix_socket: Option<PathBuf>,
    #[arg(long, default_value = "all", value_parser = ["all", "cdp", "bidi", "webdriver"])]
    pub protocol: String,
    /// Bearer token clients must send. RLIGHT_CDP_TOKEN keeps it out of the process list
    #[arg(long)]
    pub token: Option<String>,
    /// Write port and WebSocket URL to this JSON file once the server is ready (use with --port 0)
    #[arg(long, value_name = "FILE")]
    pub ready_file: Option<PathBuf>,
    /// Host (or host:port) to put into the URLs given to clients
    #[arg(long, value_name = "HOST")]
    pub advertise_host: Option<String>,
    /// Web origins that may connect, * = any. Without it web pages are refused
    #[arg(long, value_delimiter = ',', value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
    /// Open client connections at a time, 0 = no limit
    #[arg(long, default_value_t = 0, value_name = "N")]
    pub max_connections: usize,
    /// Client connections that may be open without having sent a request, others wait; 0 = no limit
    #[arg(long, default_value_t = 128, value_name = "N")]
    pub max_pending_connections: usize,
    /// Largest message a client may send, in MB
    #[arg(long, default_value_t = 256, value_name = "MB", value_parser = clap::value_parser!(u32).range(1..=4096))]
    pub max_message_mb: u32,
    /// Accepted for compatibility: Emulation.setTimezoneOverride always works, each page has its own time zone
    #[arg(long)]
    pub cdp_allow_timezone_override: bool,
    /// Clients may put files of this computer into file inputs. Whoever can connect can then read your files
    #[arg(long)]
    pub allow_file_access: bool,
    /// Accepted for compatibility: one process already uses all cores (see --workers)
    #[arg(long, value_name = "N")]
    pub worker_processes: Option<usize>,
}
#[derive(Args)]
pub struct McpArgs {
    /// Serve over HTTP on 127.0.0.1:PORT
    #[arg(long)]
    pub port: Option<u16>,
    /// Serve over HTTP on this address
    #[arg(long, value_name = "HOST:PORT", conflicts_with = "port")]
    pub http: Option<String>,
    /// Offer only these tools
    #[arg(long, value_delimiter = ',', value_name = "NAME")]
    pub tools: Vec<String>,
    /// Offer only the short list of tools
    #[arg(long, conflicts_with = "tools")]
    pub slim: bool,
    /// Print the tools and exit
    #[arg(long)]
    pub list_tools: bool,
    /// Bearer token HTTP clients must send. RLIGHT_MCP_TOKEN keeps it out of the process list
    #[arg(long = "token", id = "mcp_token", value_name = "TOKEN")]
    pub token: Option<String>,
    /// Accept HTTP requests from pages of these origins
    #[arg(long, value_delimiter = ',', value_name = "ORIGIN")]
    pub allow_origin: Vec<String>,
    /// Accept these names in the Host header of HTTP requests
    #[arg(long, value_delimiter = ',', value_name = "HOST")]
    pub allow_host: Vec<String>,
    /// Close HTTP sessions that were idle for this many seconds
    #[arg(long, default_value_t = 1800, value_name = "SECONDS")]
    pub idle_timeout: u64,
    /// Folder for files the tools save. Without it they save none
    #[arg(long, value_name = "DIR")]
    pub output_dir: Option<PathBuf>,
    /// Turn on the tool run, which is off otherwise. Script files are read from this folder or the output folder; can be given more than once
    #[arg(long, value_name = "DIR")]
    pub allow_run: Vec<PathBuf>,
    /// Model provider for the classify tool [default: found from the API keys in the environment]
    #[arg(long)]
    pub provider: Option<String>,
    /// Model for the classify tool
    #[arg(long)]
    pub model: Option<String>,
    /// Address of the model API, for local or compatible servers
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,
    /// Also run a CDP server for the same browser on 127.0.0.1:PORT
    #[arg(long, value_name = "PORT")]
    pub cdp_port: Option<u16>,
}
/// "NaN" and "inf" are numbers for Rust. The model would get null, which means its own default.
fn finite(s: &str) -> Result<f64, String> { s.parse::<f64>().map_err(|e| e.to_string()).and_then(|n| if n.is_finite() { Ok(n) } else { Err("use a plain number such as 0.7".into()) }) }
fn steps(s: &str) -> Result<usize, String> { match s.parse() { Ok(0) => Err("use 1 or more: every answer takes a step".into()), Ok(n) => Ok(n), Err(e) => Err(std::num::ParseIntError::to_string(&e)) } }
#[derive(Args)]
pub struct AgentArgs {
    /// Task to do; without one an interactive session starts
    pub task: Vec<String>,
    /// The task as an option
    #[arg(long = "task", value_name = "TEXT", conflicts_with = "task")]
    pub task_text: Option<String>,
    /// Print the models of the provider and exit
    #[arg(long)]
    pub list_models: bool,
    /// Extra instructions for the model
    #[arg(long, value_name = "TEXT")]
    pub system: Option<String>,
    #[arg(long, value_name = "N", value_parser = finite)]
    pub temperature: Option<f64>,
    /// How hard the model thinks, such as low, medium or high
    #[arg(long, value_name = "LEVEL")]
    pub effort: Option<String>,
    /// Send a text file, image or PDF with the first message
    #[arg(long, value_name = "FILE")]
    pub attach: Vec<PathBuf>,
    /// Show the answer while it arrives [default: only in an interactive session]
    #[arg(long, overrides_with = "no_stream")]
    pub stream: bool,
    #[arg(long)]
    pub no_stream: bool,
    /// 0 = only answers, 1 = tool calls, 2 = tool results too
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(0..=2), value_name = "N")]
    pub verbosity: u8,
    /// Write all model turns and tool calls to this file, one JSON object per line
    #[arg(long, value_name = "FILE")]
    pub trace: Option<PathBuf>,
    /// Web search the model may use: auto, brave, tavily, exa, parallel or keenable [default: auto, the first with an API key, else keenable without one]
    #[arg(long, value_name = "NAME")]
    pub search_engine: Option<String>,
    /// Model provider [default: found from the API keys in the environment, else a running Ollama or llama.cpp]
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    /// Address of the model API, for local or compatible servers
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,
    /// Page to open first
    #[arg(long)]
    pub url: Option<String>,
    /// Interactive session without a model, only slash commands
    #[arg(long, conflicts_with_all = ["task", "task_text"])]
    pub no_llm: bool,
    #[arg(long, default_value_t = 40, value_name = "N", value_parser = steps)]
    pub max_steps: usize,
    /// Limit for the whole task: 30, 30s, 500ms or 2m
    #[arg(long, default_value = "10m", value_parser = fetch::duration)]
    pub timeout: Duration,
    /// Save the steps as a script that `rlight run` can replay
    #[arg(long, value_name = "FILE")]
    pub save: Option<PathBuf>,
    /// Print {answer,steps,usage,script} as JSON
    #[arg(long)]
    pub json: bool,
}
#[derive(Args)]
pub struct RunArgs {
    /// Script file, or - for stdin
    pub script: String,
    /// Limit for the whole script: 30, 30s, 500ms or 2m
    #[arg(long, default_value = "2m", value_parser = fetch::duration)]
    pub timeout: Duration,
    /// Print {console,value} as JSON
    #[arg(long)]
    pub json: bool,
    /// Arguments for the script, visible as `args`
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// RLIGHT_* variables become defaults of the matching options, so a flag on the command line wins.
fn with_env(mut cmd: clap::Command, get: &impl Fn(&str) -> Option<String>) -> clap::Command {
    let ids: Vec<(String, String, bool)> = cmd.get_arguments()
        .filter_map(|a| Some((a.get_id().to_string(), a.get_long()?.to_string(), matches!(a.get_action(), ArgAction::SetTrue))))
        .collect();
    for (id, long, flag) in ids {
        let Some(v) = get(&format!("RLIGHT_{}", long.replace('-', "_").to_uppercase())).filter(|v| !v.is_empty()) else { continue };
        let v = if flag { if matches!(v.as_str(), "0" | "false" | "no" | "off") { "false".into() } else { "true".into() } } else { v };
        let v: &'static str = v.leak();
        // The help text must not print values from the environment: they can be tokens or proxy passwords.
        cmd = cmd.mut_arg(id, |a| { let a = a.hide_default_value(true); if a.get_value_delimiter() == Some(',') { a.default_values(v.split(',').collect::<Vec<_>>()) } else { a.default_value(v) } });
    }
    let subs: Vec<String> = cmd.get_subcommands().map(|c| c.get_name().to_string()).collect();
    for s in subs { cmd = cmd.mut_subcommand(s, |c| with_env(c, get)); }
    cmd
}

fn parse(argv: impl IntoIterator<Item = OsString>, get: &impl Fn(&str) -> Option<String>) -> Result<Cli, clap::Error> {
    let mut cmd = with_env(Cli::command(), get);
    let m = cmd.try_get_matches_from_mut(argv)?;
    let cli = Cli::from_arg_matches(&m)?;
    // Not `requires`: that does not see a key file that comes from the environment
    if cli.global.net.web_bot_auth_key_file.is_none() {
        let given = |id: &str| std::iter::successors(Some(&m), |m| m.subcommand().map(|s| s.1)).any(|m| m.value_source(id) == Some(ValueSource::CommandLine));
        for (id, flag) in [("web_bot_auth_keyid", "--web-bot-auth-keyid"), ("web_bot_auth_domain", "--web-bot-auth-domain")] {
            if given(id) { return Err(cmd.error(ErrorKind::MissingRequiredArgument, format!("{flag} needs the key: --web-bot-auth-key-file <FILE> or RLIGHT_WEB_BOT_AUTH_KEY_FILE"))) }
        }
    }
    Ok(cli)
}

impl Global {
    /// Options from the command line, then those of a saved identity.
    fn identity_options(&self, o: rl_engine::IdentityOptions) -> rl_engine::IdentityOptions {
        rl_engine::IdentityOptions {
            profile: self.profile.clone().or(o.profile), seed: self.fingerprint_seed.or(o.seed), timezone: self.timezone.clone().or(o.timezone),
            locale: self.locale.clone().or(o.locale), geolocation: self.geolocation.map(|p| p.0).or(o.geolocation),
        }
    }
    fn config(&self) -> Result<BrowserConfig> {
        let id = match &self.identity { Some(n) => identity::load(n)?, None => Default::default() };
        for f in &self.adblock_lists { if !f.is_file() { bail!("filter list not found: {}", f.display()) } }
        if let Some(p) = &self.proxy { rl_net::proxy_url(p).context("--proxy (RLIGHT_PROXY) is no address of a proxy")?; }
        if let Some(d) = &self.storage_dir { std::fs::create_dir_all(d).with_context(|| format!("--storage-dir (RLIGHT_STORAGE_DIR): cannot use the folder {}", d.display()))?; }
        let mut c = BrowserConfig {
            workers: self.workers,
            isolate_per_page: self.isolate_per_page,
            user_agent: self.user_agent.clone().or(id.user_agent),
            stealth: self.stealth || id.stealth,
            platform: self.platform.clone().or(id.platform),
            proxy: self.proxy.clone().or(id.proxy),
            allow_private_network: self.allow_private_network,
            obey_robots: self.obey_robots,
            adblock_lists: self.adblock_lists.clone(),
            block_urls: self.block_urls.clone(),
            block_cidrs: self.block_cidrs.clone(),
            storage_dir: self.storage_dir.clone().or(id.storage_dir),
            v8_flags: self.v8_flags.clone(),
            identity: self.identity_options(id.options),
            insecure_tls: self.insecure_disable_tls_host_verification,
            net: self.net.options(),
            ..Default::default()
        };
        if let Some(t) = self.settle_limit { c.settle_limit = t }
        self.limits.apply(&mut c);
        Ok(c)
    }
}

pub fn browser(cfg: BrowserConfig) -> Result<Browser> {
    render::install();
    let keep = cfg.storage_dir.is_some() || cfg.net.cookie_jar.is_some();
    let b = Browser::new(cfg)?;
    if keep && KEPT.set(b.clone()).is_ok() {
        // Servers are often stopped with a signal, so what they hold is also saved now and then.
        std::thread::spawn(|| loop { std::thread::sleep(Duration::from_secs(5)); save(); });
        #[cfg(unix)] save_on_signal()?;
    }
    Ok(b)
}
/// SIGTERM, SIGHUP and SIGINT save first and then end the program as they always do. Not Ctrl+C in the agent: there it stops
/// the work, not the program.
#[cfg(unix)]
fn save_on_signal() -> Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().context("cannot watch for signals")?;
    // nohup and `&` in a script start programs that ignore a signal; it stays ignored.
    let heard = |n| unsafe { let mut a: libc::sigaction = std::mem::zeroed(); libc::sigaction(n, std::ptr::null(), &mut a) == 0 && a.sa_sigaction != libc::SIG_IGN };
    let watch = |n, on: bool| if on && heard(n) { signal(SignalKind::from_raw(n)).map(Some) } else { Ok(None) };
    let (mut term, mut hup, mut int) = { let _in = rt.enter(); (watch(libc::SIGTERM, true)?, watch(libc::SIGHUP, true)?, watch(libc::SIGINT, CTRL_C_ENDS.load(Relaxed))?) };
    async fn came(s: &mut Option<tokio::signal::unix::Signal>) { match s { Some(s) => { s.recv().await; } None => std::future::pending().await } }
    std::thread::Builder::new().name("rl-signals".into()).spawn(move || {
        let n = rt.block_on(async { tokio::select! { _ = came(&mut term) => libc::SIGTERM, _ = came(&mut hup) => libc::SIGHUP, _ = came(&mut int) => libc::SIGINT } });
        save();
        // Who started the program sees that the signal ended it.
        unsafe { libc::signal(n, libc::SIG_DFL); libc::raise(n); }
        std::process::exit(128 + n)
    })?;
    Ok(())
}
static CTRL_C_ENDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static KEPT: std::sync::OnceLock<Browser> = std::sync::OnceLock::new();
static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Write cookies and localStorage to --storage-dir and --cookie-jar. False when that failed.
fn save() -> bool {
    let _one = SAVING.lock();
    if let Some(Err(e)) = KEPT.get().map(Browser::save_storage) { eprintln!("rlight: cannot save cookies and storage: {e:#}"); return false }
    true
}

fn block_on<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    // Pages run on the engine's own threads; these only move bytes.
    let n = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 4);
    tokio::runtime::Builder::new_multi_thread().worker_threads(n).enable_all().build().context("cannot start the runtime")?.block_on(f)
}

fn run(cli: Cli) -> Result<i32> {
    let g = &cli.global;
    log::install(&g.log_level, &g.log_filter);
    for f in &g.font_dir { rl_layout::text::add_fonts(f).with_context(|| format!("cannot use the fonts in {}", f.display()))? }
    match cli.cmd {
        Cmd::Fetch(a) => { let mut c = g.config()?; tune(&mut c, &a); block_on(fetch::run(c, a)) }
        Cmd::Scrape(a) => { let a = a.into_fetch(); let mut c = g.config()?; tune(&mut c, &a); block_on(fetch::run(c, a)) }
        Cmd::Product(a) => { let c = g.config()?; block_on(product::run(c, a)) }
        Cmd::Worker => { let c = g.config()?; block_on(worker::run(c)) }
        Cmd::Serve(a) => serve(g, a),
        Cmd::Mcp(a) => mcp(g, a),
        Cmd::Agent(a) => { CTRL_C_ENDS.store(false, Relaxed); agent(g, a) }
        Cmd::Run(a) => script(g, a),
        Cmd::Identity(c) => identity::run(c, g).map(|_| 0),
        Cmd::Completion { shell } => {
            let mut out = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "rlight", &mut out);
            std::io::stdout().write_all(&out)?;
            Ok(0)
        }
        Cmd::Version => { println!("rlight {}", env!("CARGO_PKG_VERSION")); Ok(0) }
    }
}
fn serve(g: &Global, a: ServeArgs) -> Result<i32> {
    let o = rl_cdp::ServeOptions { host: a.host, port: a.port, unix_socket: a.unix_socket, cdp: matches!(&*a.protocol, "all" | "cdp"), webdriver: a.protocol != "cdp", token: a.token,
        ready_file: a.ready_file, advertise_host: a.advertise_host, allow_origins: a.allow_origin, max_connections: a.max_connections, max_pending: a.max_pending_connections, max_message: (a.max_message_mb as usize) << 20, closes: true };
    if a.worker_processes.is_some_and(|n| n > 1) { eprintln!("note: --worker-processes is not needed, one process already serves all cores (--workers sets the number of threads)"); }
    let mut c = g.config()?;
    c.allow_file_access = a.allow_file_access;
    block_on(async move { rl_cdp::serve(browser(c)?, o).await.map(|_| 0) })
}
fn mcp(g: &Global, a: McpArgs) -> Result<i32> {
    let tools = if a.slim { Some(rl_mcp::slim_tools()) } else { (!a.tools.is_empty()).then_some(a.tools) };
    if a.list_tools {
        rl_mcp::McpOptions { tools: tools.clone(), allow_run: a.allow_run.clone(), ..Default::default() }.check()?;
        println!("{}", serde_json::to_string_pretty(&rl_mcp::tool_list(tools.as_deref(), !a.allow_run.is_empty()))?);
        return Ok(0);
    }
    rl_agent::set_model(a.provider, a.model, a.base_url);
    let mut o = rl_mcp::McpOptions { tools, allowed_origins: a.allow_origin, allowed_hosts: a.allow_host, idle_timeout: Duration::from_secs(a.idle_timeout), output_dir: a.output_dir.unwrap_or_default(), allow_run: a.allow_run,
        token: a.token.or_else(|| std::env::var("RLIGHT_MCP_TOKEN").ok()).filter(|t| !t.is_empty()), ..Default::default() };
    let http = match (&a.http, a.port) {
        (Some(h), _) => {
            let (host, port) = h.rsplit_once(':').context("--http needs HOST:PORT")?;
            o.host = host.trim_matches(['[', ']']).into();
            o.port = port.parse().context("bad port in --http")?;
            true
        }
        (None, Some(p)) => { o.port = p; true }
        _ => false,
    };
    let secrets = o.secrets.clone();
    log::hide_with(move |s| secrets.hide(s));
    let c = g.config()?;
    block_on(async move {
        let b = browser(c)?;
        let cdp = a.cdp_port.map(|port| rl_cdp::ServeOptions { port, ..Default::default() });
        let side = b.clone();
        let main = async { if http { rl_mcp::serve_http(b, o).await } else { rl_mcp::serve_stdio(b, o).await } };
        match cdp {
            Some(c) => tokio::select! { r = main => r?, r = rl_cdp::serve(side, c) => r.context("CDP server")? },
            None => main.await?,
        }
        Ok(0)
    })
}
fn agent(g: &Global, a: AgentArgs) -> Result<i32> {
    log::hide_with(|s| rl_agent::mask(&s));
    let c = g.config()?;
    let url = a.url.as_deref().map(fetch::normalize);
    block_on(async move {
        if a.list_models {
            for m in rl_agent::list_models(a.provider.as_deref(), a.base_url.as_deref()).await? { println!("{m}") }
            return Ok(0);
        }
        if let Some(e) = &a.search_engine { rl_agent::set_engine(e)? }
        let asked = a.task_text.is_some() || !a.task.is_empty();
        let task = a.task_text.unwrap_or_else(|| a.task.join(" "));
        if asked && task.trim().is_empty() { bail!("the task is empty") }
        let mut tuning = rl_agent::Tuning { system: a.system, temperature: a.temperature, effort: a.effort, stream: !a.no_stream, on_text: None };
        let b = browser(c)?;
        if task.trim().is_empty() {
            if a.save.is_some() || a.json { bail!("--save and --json need a task") }
            let history = identity::config_dir().ok().map(|d| d.join("history"));
            rl_agent::run_repl(&b, rl_agent::ReplOptions { no_llm: a.no_llm, provider: a.provider, model: a.model, url, base_url: a.base_url, tuning, verbosity: a.verbosity, trace: a.trace, attach: a.attach, history }).await?;
            return Ok(0);
        }
        tuning.stream = a.stream && !a.no_stream;
        tuning.on_text = Some(std::sync::Arc::new(|s: &str| { eprint!("{}", s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect::<String>()) }));
        let o = rl_agent::AgentOptions { provider: a.provider, model: a.model, base_url: a.base_url, max_steps: a.max_steps, timeout: a.timeout, url, tuning, attach: a.attach, verbosity: a.verbosity, trace: a.trace,
            on_step: Some(std::sync::Arc::new(|s: &str| eprintln!("{}", rl_agent::printable(s)))) };
        let r = rl_agent::run_agent(&b, &task, o).await?;
        if a.stream { eprintln!() }
        if a.verbosity > 0 { eprintln!("{}", r.usage) }
        // First the answer, which was paid for: a script that cannot be written must not take it away
        if a.json { println!("{}", serde_json::to_string(&r)?) } else { println!("{}", rl_agent::printable(&r.answer)) }
        if let Some(f) = &a.save { rl_agent::write_script(f, &r.script).with_context(|| format!("cannot write {}", f.display()))? }
        Ok(0)
    })
}
fn script(g: &Global, a: RunArgs) -> Result<i32> {
    let src = if a.script == "-" { std::io::read_to_string(std::io::stdin())? } else { std::fs::read_to_string(&a.script).with_context(|| format!("cannot read {}", a.script))? };
    let c = g.config()?;
    block_on(async move {
        let b = browser(c)?;
        let o = rl_agent::RunOptions { timeout: a.timeout, args: a.args.into(), on_line: (!a.json).then(|| std::sync::Arc::new(|err: bool, l: &str| if err { eprintln!("{l}") } else { println!("{l}") }) as rl_agent::OnLine), ..Default::default() };
        let (console, value, error) = match rl_agent::run_script(&b, &src, o).await {
            Ok(r) => { for n in &r.notes { eprintln!("rlight: {n}") } (r.console, r.value, None) }
            Err(e) => match e.downcast::<rl_agent::ScriptError>() { Ok(e) => (e.console, serde_json::Value::Null, Some(e.message)), Err(e) => return Err(e) },
        };
        if a.json {
            println!("{}", serde_json::json!({"console": console, "value": value, "error": error}));
        } else {
            match &value { serde_json::Value::Null => {} serde_json::Value::String(s) => println!("{s}"), v => println!("{v:#}") }
            if let Some(e) = &error { eprintln!("rlight: {e}") }
        }
        Ok(error.is_some() as i32)
    })
}
fn tune(c: &mut BrowserConfig, a: &fetch::FetchArgs) {
    c.http_timeout = a.timeout;
    c.script_budget = c.script_budget.min(a.timeout);
    if let Some(t) = a.module_timeout { c.module_budget = t }
}

/// The first RLIGHT_ setting whose value is not UTF-8. Passed over, it could mean a page load without the proxy or a server without its token.
fn unreadable(vars: impl Iterator<Item = (OsString, OsString)>) -> Option<String> {
    vars.filter(|(_, v)| v.to_str().is_none()).map(|(k, _)| k.to_string_lossy().into_owned()).find(|k| k.starts_with("RLIGHT_"))
}

fn main() {
    if let Some(k) = unreadable(std::env::vars_os()) { eprintln!("rlight: the value of {k} is not valid UTF-8 text"); std::process::exit(2) }
    let cli = parse(std::env::args_os(), &|k| std::env::var(k).ok()).unwrap_or_else(|e| e.exit());
    if let Err(e) = cli.global.limits.apply_to_process() { eprintln!("rlight: cannot turn core dumps off: {e}"); std::process::exit(1) }
    let mut code = run(cli).unwrap_or_else(|e| { eprintln!("rlight: {}", rl_net::hide_passwords(&format!("{e:#}"))); 1 });
    if !save() && code == 0 { code = 1 }
    log::finish();
    let _ = std::io::stdout().flush();
    // Skips the teardown of isolates, DOM arenas and connections.
    std::process::exit(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(args: &[&str], env: &[(&str, &str)]) -> Cli {
        let env: Vec<(String, String)> = env.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        parse(std::iter::once("rlight").chain(args.iter().copied()).map(Into::into), &|k| env.iter().find(|e| e.0 == k).map(|e| e.1.clone())).map_err(|e| e.to_string()).unwrap()
    }
    #[test] fn cli_is_valid() { Cli::command().debug_assert() }
    #[test] fn help_hides_values_from_the_environment() {
        let env = |k: &str| match k { "RLIGHT_PROXY" => Some("http://u:hunter2@p:1".to_string()), "RLIGHT_TOKEN" => Some("hunter2".to_string()), _ => None };
        for a in [["rlight", "serve", "--help"], ["rlight", "fetch", "--help"]] {
            let e = parse(a.map(Into::into), &env).err().unwrap().to_string();
            assert!(e.contains("--proxy") && !e.contains("hunter2"), "{e}");
        }
    }
    #[cfg(unix)]
    #[test] fn settings_that_are_no_text_are_found() {
        use std::os::unix::ffi::OsStringExt;
        let v = |k: &str, v: &[u8]| (OsString::from(k), OsString::from_vec(v.to_vec()));
        assert_eq!(unreadable([v("OTHER", b"\xff"), v("RLIGHT_STEALTH", b"1"), v("RLIGHT_PROXY", b"http://p:1/\xff")].into_iter()).as_deref(), Some("RLIGHT_PROXY"));
        assert_eq!(unreadable([v("OTHER", b"\xff"), v("RLIGHT_USER_AGENT", "Ü".as_bytes())].into_iter()), None);
    }
    #[test] fn env_is_a_default() {
        let env = [("RLIGHT_PROXY", "http://e"), ("RLIGHT_STEALTH", "1"), ("RLIGHT_BLOCK_URLS", "a,b"), ("RLIGHT_CONCURRENCY", "7")];
        let c = p(&["fetch", "x.com"], &env);
        assert!(!c.global.limits.disable_core_dump && p(&["version"], &[("RLIGHT_DISABLE_CORE_DUMP", "yes")]).global.limits.disable_core_dump);
        assert_eq!((c.global.proxy.as_deref(), c.global.stealth, c.global.block_urls.len()), (Some("http://e"), true, 2));
        let Cmd::Fetch(f) = c.cmd else { panic!() };
        assert_eq!(f.concurrency, Some(7));
        for a in [["--proxy", "http://f", "fetch", "x.com"], ["fetch", "x.com", "--proxy", "http://f"]] {
            assert_eq!(p(&a, &env).global.proxy.as_deref(), Some("http://f"));
        }
    }
}
