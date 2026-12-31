//! Interactive prompt: plain text goes to the model, /commands act on the page directly.
use crate::{Agent, Llm, Recorder, RunOptions, ScriptError, Tuning, Usage, agent::open_trace, llm, ops, search};
use anyhow::{Context as _, Result, anyhow, bail};
use rl_engine::{Browser, Page, PageEvent, PageOptions};
use rustyline::{Cmd as Key, ConditionalEventHandler, Editor, Event, EventContext, EventHandler, KeyCode, KeyEvent, Modifiers, completion::Pair, error::ReadlineError, history::DefaultHistory};
use serde_json::{Value, json};
use std::{io::Write, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc}};
use tokio::sync::oneshot;

#[derive(Clone, Default)]
pub struct ReplOptions {
    pub no_llm: bool, pub provider: Option<String>, pub model: Option<String>, pub base_url: Option<String>, pub url: Option<String>,
    pub tuning: Tuning, pub verbosity: u8, pub trace: Option<PathBuf>, pub attach: Vec<PathBuf>,
    /// Lines typed before are kept here; None = no history file
    pub history: Option<PathBuf>,
}

/// name, arguments, what it does
const COMMANDS: &[(&str, &str, &str)] = &[
    ("goto", "<url>", "open a page"), ("back", "", "go back one page"), ("forward", "", "go forward one page"), ("reload", "", "load the page again"),
    ("click", "<selector|node>", "click an element"), ("hover", "<selector|node>", "move the mouse over an element"),
    ("fill", "<selector|node> <value>", "set a field; quote a selector that has spaces"), ("type", "<text>", "type into the focused element"),
    ("press", "<key>", "press a key such as Enter"), ("select", "<selector|node> <value>", "choose an option"),
    ("check", "<selector|node>", "tick a checkbox"), ("uncheck", "<selector|node>", "untick a checkbox"), ("scroll", "<pixels>", "scroll down, or up when negative"),
    ("wait", "<selector>", "wait until an element exists"), ("waitfor", "<expression>", "wait until JavaScript returns a true value"),
    ("markdown", "[selector]", "the page as Markdown"), ("text", "[selector]", "the visible text"), ("html", "[selector]", "the HTML"),
    ("tree", "[selector]", "elements with node ids"), ("links", "", "all links"), ("structured", "", "JSON-LD, Open Graph and other data"),
    ("extract", "<schema JSON>", "read structured data"), ("eval", "<expression>", "run JavaScript in the page"),
    ("pagetools", "", "tools the page itself offers (WebMCP)"), ("callpagetool", "<name> [arguments JSON]", "run a tool of the page"),
    ("title", "", "the page title"), ("url", "", "the page address"), ("cookies", "", "all cookies"), ("clearcookies", "", "delete all cookies"),
    ("cookiebanner", "<accept|reject>", "answer the cookie banner"), ("classify", "[questions JSON]", "ask the model what state the page is in, such as blocked or behind a login"),
    ("screenshot", "<file.png>", "save a picture of the page"), ("download", "<url> <file>", "save a file"), ("search", "<query>", "search the web"),
    ("js", "[code]", "JavaScript mode on or off, or run one line; the keys ! and Esc do the same on an empty line"),
    ("save", "<file.js>", "write the steps so far as a script for `rlight run`"), ("load", "<file.js>", "run a script on this page"),
    ("provider", "[name] [model]", "show or change the model provider"), ("model", "[name]", "show or change the model"), ("models", "", "list the models"),
    ("effort", "[level]", "how hard the model thinks, such as low or high; off = its default"), ("stream", "[on|off]", "show answers while they arrive"),
    ("verbosity", "[0|1|2]", "0 = answers, 1 = tool calls, 2 = tool results too"), ("usage", "", "tokens used so far"),
    ("attach", "<file>", "send a file with the next message"), ("searchEngine", "[name]", "show or change the search engine"),
    ("clear", "", "forget the conversation"), ("reset", "", "forget everything and start with an empty page"), ("help", "", "this list"), ("quit", "", "leave"),
];
fn help() -> String {
    let mut out = String::from("Text without a slash goes to the model. $LP_NAME in typed values stands for the environment variable LP_NAME.\n");
    for (n, a, d) in COMMANDS { out.push_str(&format!("  {:<34} {d}\n", format!("/{n} {a}"))); }
    out.trim_end().into()
}

#[derive(Debug, PartialEq)]
enum Cmd { Op(&'static str, Value), Ask(String), Save(String), Load(String), Provider(Option<String>, Option<String>), Model(Option<String>), Models, Js(Option<String>),
    Effort(Option<String>), Stream(Option<String>), Verbosity(Option<String>), SearchEngine(Option<String>), Attach(String), Classify(Value), Usage, Clear, Reset, Help, Quit, Empty }

/// Tab completion, argument hints and history suggestions.
#[derive(Default)]
struct Assist { history: rustyline::hint::HistoryHinter }
/// Fixed values a command takes.
fn choices(cmd: &str) -> Vec<&'static str> {
    match cmd {
        "provider" => llm::provider_names(), "searchEngine" => search::engine_names(), "stream" => vec!["on", "off"], "cookiebanner" => vec!["accept", "reject"],
        "verbosity" => vec!["0", "1", "2"], "effort" => vec!["none", "minimal", "low", "medium", "high", "xhigh", "max", "off"], _ => vec![],
    }
}
/// `~/` is the home folder, as in a shell.
fn home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))) { (Some(rest), Some(h)) => Path::new(&h).join(rest), _ => p.into() }
}
/// Files and folders that go on from `typed`, as (last part of the path starts here, names).
fn paths(typed: &str) -> (usize, Vec<Pair>) {
    let at = typed.rfind('/').map_or(0, |i| i + 1);
    let (dir, start) = typed.split_at(at);
    let list = std::fs::read_dir(if dir.is_empty() { PathBuf::from(".") } else { home(dir) }).into_iter().flatten().flatten();
    let mut out: Vec<Pair> = list.filter_map(|e| {
        let n = e.file_name().into_string().ok().filter(|n| n.starts_with(start) && (start.starts_with('.') || !n.starts_with('.')) && !n.contains(char::is_control))?;
        let n = if e.path().is_dir() { n + "/" } else { n };
        Some(Pair { display: n.clone(), replacement: n })
    }).collect();
    out.sort_by(|a, b| a.display.cmp(&b.display));
    (at, out)
}
/// Text after the cursor. The arrow right key takes it only when it is something to type.
struct Hint { text: String, take: bool }
impl rustyline::hint::Hint for Hint {
    fn display(&self) -> &str { &self.text }
    fn completion(&self) -> Option<&str> { self.take.then_some(&self.text) }
}
/// On an empty line the key ends the line and asks to change between commands and JavaScript.
struct ModeKey { state: Arc<Mode>, js: bool }
#[derive(Default)]
struct Mode { js: AtomicBool, change: AtomicBool }
impl ConditionalEventHandler for ModeKey {
    fn handle(&self, _: &Event, _: rustyline::RepeatCount, _: bool, ctx: &EventContext) -> Option<Key> {
        if !ctx.line().is_empty() || self.state.js.load(Ordering::Relaxed) != self.js { return None; }
        self.state.change.store(true, Ordering::Relaxed);
        Some(Key::AcceptLine)
    }
}

impl rustyline::completion::Completer for Assist {
    type Candidate = Pair;
    fn complete(&self, line: &str, pos: usize, _: &rustyline::Context) -> rustyline::Result<(usize, Vec<Pair>)> {
        let Some(typed) = line[..pos].strip_prefix('/') else { return Ok((pos, vec![])) };
        let pick = |names: Vec<&str>, start: &str| names.into_iter().filter(|n| n.get(..start.len()).is_some_and(|s| s.eq_ignore_ascii_case(start))).map(|n| Pair { display: n.into(), replacement: n.into() }).collect();
        match typed.split_once(' ') {
            None => Ok((1, pick(COMMANDS.iter().map(|c| c.0).collect(), typed))),
            Some(("save" | "load" | "attach" | "screenshot", arg)) => { let (at, found) = paths(arg); Ok((pos - arg.len() + at, found)) }
            Some((cmd, arg)) => Ok((pos - arg.len(), pick(choices(cmd), arg))),
        }
    }
}
impl rustyline::hint::Hinter for Assist {
    type Hint = Hint;
    fn hint(&self, line: &str, pos: usize, ctx: &rustyline::Context) -> Option<Hint> {
        let hint = |text: String, take| Some(Hint { text, take });
        if pos < line.len() || line.is_empty() { return None; }
        if let Some(typed) = line.strip_prefix('/') {
            let name = typed.trim_end();
            if let Some(c) = COMMANDS.iter().find(|c| c.0 == name && !c.1.is_empty()) { return hint(if typed.ends_with(' ') { c.1.to_string() } else { format!(" {}", c.1) }, false); }
            let mut fit = COMMANDS.iter().filter(|c| c.0.starts_with(typed) && c.0 != typed);
            if let (Some(c), None, false) = (fit.next(), fit.next(), typed.is_empty()) { return hint(c.0[typed.len()..].to_string(), true); }
        }
        self.history.hint(line, pos, ctx).and_then(|h| hint(h, true))
    }
}
impl rustyline::highlight::Highlighter for Assist {
    fn highlight_hint<'h>(&self, hint: &'h str) -> std::borrow::Cow<'h, str> { format!("\x1b[2m{hint}\x1b[0m").into() }
}
impl rustyline::validate::Validator for Assist {}
impl rustyline::Helper for Assist {}

/// First word, or a quoted first part, and the rest.
fn split_first(s: &str) -> (String, &str) {
    let s = s.trim_start();
    if let Some(q) = s.chars().next().filter(|c| *c == '"' || *c == '\'') {
        if let Some(end) = s[1..].find(q) { return (s[1..=end].to_string(), s[end + 2..].trim_start()); }
    }
    match s.split_once(char::is_whitespace) { Some((a, b)) => (a.to_string(), b.trim_start()), None => (s.to_string(), "") }
}
fn place(s: &str) -> Value {
    match s.trim_start_matches('#').parse::<u32>() { Ok(n) if !s.starts_with('#') => json!({ "node": n }), _ => json!({ "selector": s }) }
}
fn parse(line: &str) -> Result<Cmd> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') { return Ok(Cmd::Empty); }
    if let Some(code) = line.strip_prefix('!') { return Ok(Cmd::Js(Some(code.trim().to_string()).filter(|c| !c.is_empty()))); }
    let Some(rest) = line.strip_prefix('/') else { return Ok(Cmd::Ask(line.into())) };
    let (name, rest) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    let need = |what: &str| if rest.is_empty() { Err(anyhow!("usage: /{name} <{what}>")) } else { Ok(rest) };
    let part = || if rest.is_empty() { json!({}) } else { json!({ "selector": rest }) };
    let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let file = |s: &str| { let (a, b) = split_first(s); home(if b.is_empty() { &a } else { s }).to_string_lossy().into_owned() };
    let unquote = |s: &str| { let (a, b) = split_first(s); if b.is_empty() { a } else { s.to_string() } };
    Ok(match name {
        "goto" | "open" => { let u = need("url")?; Cmd::Op("goto", json!({ "url": if u.contains("://") || u.starts_with("data:") || u.starts_with("about:") { u.to_string() } else { format!("https://{u}") } })) }
        "click" => Cmd::Op("click", place(&unquote(need("selector")?))),
        "hover" => Cmd::Op("hover", place(&unquote(need("selector")?))),
        "fill" => {
            let (t, v) = split_first(need("selector> <value")?);
            let mut a = place(&t);
            a["value"] = v.into();
            Cmd::Op("fill", a)
        }
        "type" => Cmd::Op("type", json!({ "text": need("text")? })),
        "press" => Cmd::Op("press", json!({ "key": need("key")? })),
        "scroll" => Cmd::Op("scroll", json!({ "dx": 0, "dy": need("pixels")?.parse::<f64>().ok().filter(|n| n.is_finite()).context("not a number")? })),
        "select" => {
            let (t, v) = split_first(need("selector> <value")?);
            if v.is_empty() { bail!("usage: /select <selector> <value>"); }
            let mut a = place(&t);
            a["values"] = json!([split_first(v).0.as_str()]);
            if !v.starts_with(['"', '\'']) { a["values"] = json!([v]); }
            Cmd::Op("select", a)
        }
        "check" | "uncheck" => { let mut a = place(&unquote(need("selector")?)); a["checked"] = (name == "check").into(); Cmd::Op("check", a) }
        "forward" => Cmd::Op("forward", json!({})),
        "reload" => Cmd::Op("reload", json!({})),
        "pagetools" => Cmd::Op("pageTools", json!({})),
        "callpagetool" => {
            let (n, args) = split_first(need("name")?);
            Cmd::Op("callPageTool", json!({ "name": n, "arguments": if args.is_empty() { json!({}) } else { serde_json::from_str::<Value>(args).context("the arguments are not valid JSON")? } }))
        }
        "title" => Cmd::Op("title", json!({})),
        "url" => Cmd::Op("url", json!({})),
        "structured" => Cmd::Op("structured", part()),
        "cookies" => Cmd::Op("cookies", json!({})),
        "clearcookies" => Cmd::Op("clearCookies", json!({})),
        "cookiebanner" => Cmd::Op("cookieBanner", json!({ "action": need("accept|reject")? })),
        "classify" => Cmd::Classify(if rest.is_empty() { Value::Null } else { serde_json::from_str(rest).context("the questions are not valid JSON")? }),
        "waitfor" => Cmd::Op("waitForFunction", json!({ "expression": need("expression")? })),
        "screenshot" => Cmd::Op("screenshot", json!({ "path": file(need("file.png")?) })),
        "download" => { let (u, f) = split_first(need("url> <file")?); if f.is_empty() { bail!("usage: /download <url> <file>"); } Cmd::Op("download", json!({ "url": u, "path": file(f) })) }
        "search" => Cmd::Op("search", json!({ "query": need("query")? })),
        "js" => Cmd::Js(some(rest)),
        "load" => Cmd::Load(file(need("file.js")?)),
        "effort" => Cmd::Effort(some(rest)),
        "stream" => Cmd::Stream(some(rest)),
        "verbosity" => Cmd::Verbosity(some(rest)),
        "searchEngine" | "searchengine" => Cmd::SearchEngine(some(rest)),
        "attach" => Cmd::Attach(file(need("file")?)),
        "usage" => Cmd::Usage,
        "clear" => Cmd::Clear,
        "reset" => Cmd::Reset,
        "wait" => Cmd::Op("waitForSelector", json!({ "selector": need("selector")? })),
        "back" => Cmd::Op("back", json!({})),
        "markdown" | "md" => Cmd::Op("markdown", part()),
        "text" => Cmd::Op("text", part()),
        "html" => Cmd::Op("html", part()),
        "tree" => Cmd::Op("tree", part()),
        "links" => Cmd::Op("links", part()),
        "eval" => Cmd::Op("evaluate", json!({ "expression": need("expression")? })),
        "extract" => Cmd::Op("extract", json!({ "schema": serde_json::from_str::<Value>(need("schema")?).context("the schema is not valid JSON")? })),
        "save" => Cmd::Save(file(need("file.js")?)),
        "provider" => { let (p, m) = split_first(rest); Cmd::Provider(some(&p), some(m)) }
        "model" => Cmd::Model(some(rest)),
        "models" => Cmd::Models,
        "help" | "?" => Cmd::Help,
        "quit" | "exit" | "q" => Cmd::Quit,
        o => bail!("unknown command /{o}; see /help"),
    })
}

/// In JavaScript mode a line that starts with a slash can also be a regular expression.
fn is_command(line: &str) -> bool {
    let name = line.trim().strip_prefix('/').and_then(|l| l.split_whitespace().next());
    name.is_some_and(|n| COMMANDS.iter().any(|c| c.0.eq_ignore_ascii_case(n)) || matches!(n, "exit" | "q" | "?"))
}

fn show(v: &Value) -> String {
    match v {
        Value::Null => "ok".into(),
        Value::String(s) => s.clone(),
        v if v["status"].is_string() && v["seen"].is_string() => format!("{}: {}", v["status"].as_str().unwrap_or(""), v["seen"].as_str().unwrap_or("")),
        Value::Array(a) if a.iter().all(Value::is_string) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
        v => serde_json::to_string_pretty(v).unwrap_or_default(),
    }
}

struct Session {
    browser: Browser, page: Page, agent: Option<Box<Agent>>,
    recorder: Recorder, // used while there is no agent
    js: bool, verbosity: u8, tuning: Tuning, trace: Option<Arc<std::sync::Mutex<std::fs::File>>>, attach: Vec<PathBuf>,
    /// Part of an answer stands on the current terminal line
    midline: Arc<AtomicBool>,
}
impl Session {
    fn recorder(&mut self) -> &mut Recorder { match &mut self.agent { Some(a) => &mut a.recorder, None => &mut self.recorder } }
    fn turn_on(&mut self, mut llm: Llm) {
        llm.tuning = self.tuning.clone();
        if let Some(a) = &mut self.agent { a.set_llm(llm); return; }
        let mut a = Agent::new(llm, self.page.clone());
        a.recorder = std::mem::take(&mut self.recorder);
        (a.verbosity, a.trace, a.attach) = (self.verbosity, self.trace.clone(), std::mem::take(&mut self.attach));
        let mid = self.midline.clone();
        a.on_step = Some(Arc::new(move |s: &str| { if mid.swap(false, Ordering::Relaxed) { println!(); } println!("  > {}", printable(s)); }));
        self.agent = Some(Box::new(a));
    }
    fn retune(&mut self) { if let Some(a) = &mut self.agent { a.llm.tuning = self.tuning.clone(); } }
}

pub async fn run_repl(browser: &Browser, options: ReplOptions) -> Result<()> {
    let page = browser.new_page(PageOptions::default()).await?;
    let midline = Arc::new(AtomicBool::new(false));
    let mut tuning = options.tuning;
    let mid = midline.clone();
    tuning.on_text = Some(Arc::new(move |s: &str| { print!("{}", printable(s)); let _ = std::io::stdout().flush(); mid.store(true, Ordering::Relaxed); }));
    let trace = options.trace.as_deref().map(open_trace).transpose()?;
    let mut me = Session { browser: browser.clone(), page, agent: None, recorder: Recorder::default(), js: false, verbosity: options.verbosity, tuning, trace, attach: options.attach, midline };
    if !options.no_llm {
        let llm = Llm::connect(options.provider.as_deref(), options.model.as_deref(), options.base_url.as_deref()).await?;
        println!("Using {} ({}). /help lists the commands.", llm.provider(), llm.model());
        me.turn_on(llm);
    } else { println!("No model. /help lists the commands."); }
    if let Some(url) = &options.url { report(ops::run_recorded(&me.page.clone(), "goto", json!({ "url": url }), me.recorder()).await.map(|v| show(&v))); }

    let mode = Arc::new(Mode::default());
    // rustyline blocks, so it lives on its own thread and reads one line per request
    let (ask, asked) = mpsc::channel::<(bool, oneshot::Sender<rustyline::Result<String>>)>();
    std::thread::Builder::new().name("rl-prompt".into()).spawn(move || {
        // Lines that start with a space stay out of the history
        let config = rustyline::Config::builder().history_ignore_space(true).completion_type(rustyline::CompletionType::List)
            .max_history_size(1000).unwrap_or_default().keyseq_timeout(Some(100)).build();
        let mut editor = Editor::<Assist, DefaultHistory>::with_config(config);
        if let Ok(e) = &mut editor {
            e.set_helper(Some(Assist::default()));
            e.bind_sequence(KeyEvent::from('!'), EventHandler::Conditional(Box::new(ModeKey { state: mode.clone(), js: false })));
            e.bind_sequence(KeyEvent(KeyCode::Esc, Modifiers::NONE), EventHandler::Conditional(Box::new(ModeKey { state: mode.clone(), js: true })));
            if let Some(f) = &options.history {
                if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
                let _ = e.load_history(f); // absent on the first run
            }
        }
        while let Ok((js, reply)) = asked.recv() {
            mode.js.store(js, Ordering::Relaxed);
            let line = match &mut editor {
                Ok(e) => e.readline(if js { "js> " } else { "rlight> " }).inspect(|l| {
                    if !l.trim().is_empty() && e.add_history_entry(l.as_str()).unwrap_or(false) { if let Some(f) = &options.history { let _ = e.append_history(f); } }
                }),
                Err(_) => Err(ReadlineError::Eof),
            };
            let line = if mode.change.swap(false, Ordering::Relaxed) { line.map(|_| "/js".into()) } else { line };
            if reply.send(line).is_err() { break; }
        }
    })?;
    loop {
        let (tx, rx) = oneshot::channel();
        if ask.send((me.js, tx)).is_err() { break; }
        let line = match rx.await {
            Ok(Ok(l)) => l,
            Ok(Err(ReadlineError::Interrupted)) => continue,
            Ok(Err(ReadlineError::Eof)) | Err(_) => break,
            Ok(Err(e)) => return Err(e.into()),
        };
        let cmd = if me.js && !line.trim().is_empty() && !is_command(&line) { Ok(Cmd::Js(Some(line))) } else { parse(&line) };
        let cmd = match cmd { Ok(Cmd::Quit) => break, Ok(c) => c, Err(e) => { report(Err(e)); continue; } };
        tokio::select! {
            r = run(cmd, &mut me) => report(r),
            _ = tokio::signal::ctrl_c() => { me.page.stop_script(); if me.midline.swap(false, Ordering::Relaxed) { println!(); } println!("stopped") }
        }
    }
    me.page.stop_script();
    let _ = tokio::time::timeout(std::time::Duration::from_millis(500), me.page.close()).await;
    Ok(())
}
fn report(r: Result<String>) { match r { Ok(s) if s.is_empty() => {} Ok(s) => println!("{}", printable(&s)), Err(e) => eprintln!("error: {}", printable(&format!("{e:#}"))) } }
/// Page text must not be able to send control sequences to the terminal.
pub fn printable(s: &str) -> String { s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect() }

const NO_MODEL: &str = "no model is connected; use /provider <name> or a command from /help";
async fn run(cmd: Cmd, me: &mut Session) -> Result<String> {
    let page = me.page.clone();
    Ok(match cmd {
        Cmd::Empty | Cmd::Quit => String::new(),
        Cmd::Help => help(),
        Cmd::Op(op, a) => show(&ops::run_recorded(&page, op, a, me.recorder()).await?),
        Cmd::Ask(text) => {
            let a = me.agent.as_mut().context(NO_MODEL)?;
            me.midline.store(false, Ordering::Relaxed);
            let r = a.ask(&text).await;
            let streamed = me.midline.swap(false, Ordering::Relaxed);
            if streamed { println!(); }
            let (answer, _) = r?;
            if streamed { String::new() } else { answer }
        }
        Cmd::Js(Some(code)) => {
            let mut events = page.events();
            let r = ops::run_recorded(&page, "evaluate", json!({ "expression": code }), me.recorder()).await;
            while let Ok(e) = events.try_recv() { if let PageEvent::Console { text, .. } = &*e { println!("{}", printable(text)); } }
            show(&r?)
        }
        Cmd::Js(None) => { me.js = !me.js; (if me.js { "JavaScript mode: every line runs in the page. Esc on an empty line or /js leaves it." } else { "JavaScript mode is off" }).into() }
        Cmd::Save(file) => {
            let r = me.recorder();
            if r.is_empty() { bail!("nothing to save yet"); }
            ops::write_script(file.as_ref(), &r.to_script()).with_context(|| format!("cannot write {file}"))?;
            format!("saved {} steps to {file} ($LP_ values are saved by name, other typed values as plain text)", r.len())
        }
        Cmd::Load(file) => {
            let src = tokio::fs::read_to_string(&file).await.with_context(|| format!("cannot read {file}"))?;
            let o = RunOptions { context: Some(page.context().clone()), page: Some(page), on_line: Some(Arc::new(|err, l: &str| if err { eprintln!("{}", printable(l)) } else { println!("{}", printable(l)) })), ..Default::default() };
            let out = crate::run_script(&me.browser, &src, o).await.map_err(|e| match e.downcast::<ScriptError>() { Ok(e) => anyhow!(e.message), Err(e) => e })?;
            format!("{}ran {file}", if out.value.is_null() { String::new() } else { show(&out.value) + "\n" })
        }
        Cmd::Provider(None, _) => {
            let now = me.agent.as_ref().map_or("none".into(), |a| format!("{} ({})", a.llm.provider(), a.llm.model()));
            format!("current: {now}\nknown: {}", llm::provider_names().join(", "))
        }
        Cmd::Provider(Some(p), m) => {
            let llm = Llm::connect(Some(&p), m.as_deref(), None).await?;
            let text = format!("using {} ({}), new conversation", llm.provider(), llm.model());
            me.turn_on(llm);
            text
        }
        Cmd::Model(None) => me.agent.as_ref().context(NO_MODEL)?.llm.model().to_string(),
        Cmd::Model(Some(m)) => { let a = me.agent.as_mut().context(NO_MODEL)?; let mut l = a.llm.clone(); l.set_model(&m); a.set_llm(l); format!("using {m}, new conversation") }
        Cmd::Models => me.agent.as_ref().context(NO_MODEL)?.llm.models().await?.join("\n"),
        Cmd::Effort(v) => {
            if let Some(v) = v {
                let known = choices("effort"); let wrong = v != "default" && !known.contains(&v.as_str());
                let why = format!("unknown effort {v:?}. Choose {}; until then the model is not asked", known.join(", "));
                // Kept all the same: asking on with another level than the one wanted would go unseen
                me.tuning.effort = (!matches!(v.as_str(), "off" | "default")).then_some(v); me.retune();
                if wrong { bail!(why) }
            }
            format!("effort: {}", me.tuning.effort.as_deref().unwrap_or("the model's default"))
        }
        Cmd::Stream(v) => {
            me.tuning.stream = match v.as_deref() { None => me.tuning.stream, Some("on") => true, Some("off") => false, _ => bail!("usage: /stream [on|off]") };
            me.retune();
            format!("stream: {}", if me.tuning.stream { "on" } else { "off" })
        }
        Cmd::Verbosity(v) => {
            if let Some(v) = v { me.verbosity = v.parse().ok().filter(|n| *n <= 2).context("usage: /verbosity [0|1|2]")?; }
            if let Some(a) = &mut me.agent { a.verbosity = me.verbosity; }
            format!("verbosity: {}", me.verbosity)
        }
        Cmd::SearchEngine(v) => {
            if let Some(v) = v { search::set_engine(&v)?; }
            format!("current: {}\nknown: {}", search::current(), search::engine_names().join(", "))
        }
        Cmd::Attach(f) => {
            let f = PathBuf::from(f);
            if !f.is_file() { bail!("{} is not a file", f.display()); }
            let list = match &mut me.agent { Some(a) => &mut a.attach, None => &mut me.attach };
            list.push(f);
            format!("{} file(s) go out with the next message", list.len())
        }
        Cmd::Classify(q) => {
            let a = me.agent.as_mut().context(NO_MODEL)?;
            let (v, used) = crate::classify::classify(&a.llm, &page, &json!({ "questions": q }), &|s| s).await?;
            a.usage += used;
            show(&v)
        }
        Cmd::Usage => me.agent.as_ref().map_or(Usage::default(), |a| a.usage).to_string(),
        Cmd::Clear => { if let Some(a) = &mut me.agent { a.clear(); } "the conversation is empty".into() }
        Cmd::Reset => {
            let fresh = me.browser.new_page(PageOptions::default()).await?;
            let _ = page.close().await;
            *me.recorder() = Recorder::default();
            if let Some(a) = &mut me.agent { a.clear(); a.page = fresh.clone(); }
            me.page = fresh;
            "started over with an empty page; cookies are kept".into()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completes_and_hints() {
        use rustyline::{completion::Completer, hint::Hinter};
        let (a, h) = (Assist::default(), DefaultHistory::new());
        let ctx = rustyline::Context::new(&h);
        let tab = |l: &str| { let (at, c) = a.complete(l, l.len(), &ctx).unwrap(); (at, c.into_iter().map(|p| p.replacement).collect::<Vec<_>>()) };
        assert_eq!(tab("/verb"), (1, vec!["verbosity".into()]));
        assert_eq!(tab("/provider ant"), (10, vec!["anthropic".into()]));
        assert_eq!(tab("/stream "), (8, vec!["on".into(), "off".into()]));
        assert!(tab("hello").1.is_empty());
        assert_eq!(tab("/VERB"), (1, vec!["verbosity".into()]));
        let hint = |l: &str| a.hint(l, l.len(), &ctx).map(|h| h.text);
        assert!(!a.hint("/goto", 5, &ctx).unwrap().take && a.hint("/verb", 5, &ctx).unwrap().take);
        assert_eq!(hint("/goto").as_deref(), Some(" <url>"));
        assert_eq!(hint("/goto ").as_deref(), Some("<url>"));
        assert_eq!(hint("/verb").as_deref(), Some("osity"));
        assert_eq!(hint("/cl"), None);
    }
    #[test]
    fn parses_commands() {
        assert_eq!(parse("/goto example.com").unwrap(), Cmd::Op("goto", json!({ "url": "https://example.com" })));
        assert_eq!(parse("/click 12").unwrap(), Cmd::Op("click", json!({ "node": 12 })));
        assert_eq!(parse("/click #go .x").unwrap(), Cmd::Op("click", json!({ "selector": "#go .x" })));
        assert_eq!(parse("/fill \"form input\" a b").unwrap(), Cmd::Op("fill", json!({ "selector": "form input", "value": "a b" })));
        assert_eq!(parse("/fill #q hello world").unwrap(), Cmd::Op("fill", json!({ "selector": "#q", "value": "hello world" })));
        assert_eq!(parse("find the price").unwrap(), Cmd::Ask("find the price".into()));
        assert_eq!(parse("/provider openai gpt").unwrap(), Cmd::Provider(Some("openai".into()), Some("gpt".into())));
        assert_eq!(parse("/select #s Big one").unwrap(), Cmd::Op("select", json!({ "selector": "#s", "values": ["Big one"] })));
        assert_eq!(parse("/callpagetool add {\"a\": 1}").unwrap(), Cmd::Op("callPageTool", json!({ "name": "add", "arguments": { "a": 1 } })));
        assert!(parse("/callpagetool add {").is_err());
        assert_eq!((parse("# note").unwrap(), parse("!").unwrap(), parse("! 1 + 1").unwrap()), (Cmd::Empty, Cmd::Js(None), Cmd::Js(Some("1 + 1".into()))));
        assert!(is_command("/js") && is_command(" /goto x") && !is_command("/a+/.test('a')") && !is_command("1") && !is_command("/"));
        assert_eq!(parse("/uncheck 3").unwrap(), Cmd::Op("check", json!({ "node": 3, "checked": false })));
        for (name, args, _) in COMMANDS { assert!(parse(&format!("/{name} 1 2")).is_ok() || parse(&format!("/{name} 1")).is_ok() || args.contains("JSON"), "/{name} is in the help but not known"); }
        assert!(parse("/goto").is_err() && parse("/nope").is_err() && parse("/extract {").is_err());
    }
}
