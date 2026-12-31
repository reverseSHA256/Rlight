//! Public contract of the engine. All front ends (CLI, CDP, BiDi, MCP, agent) use only this.
//! `Page` is a cheap Send + Clone handle; the page itself lives on one worker thread.
use rl_dom::{Document, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Debug)]
pub struct BrowserConfig {
    pub workers: usize, // 0 = one per core
    pub isolate_per_page: bool,
    pub user_agent: Option<String>,
    pub stealth: bool,
    pub platform: Option<String>, // windows | macos | linux | android | host
    pub proxy: Option<String>,
    pub allow_private_network: bool,
    /// Remote-control clients may put files of this computer into file inputs.
    pub allow_file_access: bool,
    pub obey_robots: bool,
    pub adblock_lists: Vec<PathBuf>,
    pub block_urls: Vec<String>,
    pub block_cidrs: Vec<String>, // '-' prefix = allow
    pub storage_dir: Option<PathBuf>,
    pub v8_flags: Option<String>,
    pub script_budget: Duration,
    pub module_budget: Duration, // evaluation of one module script
    /// V8 heap of one worker thread, in MB; at least 16. A page that fills it fails, the others go on. ArrayBuffers may take
    /// twice as much on top; above that the script gets a RangeError.
    pub heap_limit_mb: usize,
    pub gc: GcOptions,
    pub insecure_tls: bool,
    pub http_timeout: Duration,
    /// Longest wait after `load` for requests, and for one-shot timers of a page that does not show its content yet.
    pub settle_limit: Duration,
    pub net: rl_net::NetOptions,
    pub identity: crate::identity::IdentityOptions,
}
impl Default for BrowserConfig {
    fn default() -> Self {
        Self { workers: 0, isolate_per_page: false, user_agent: None, stealth: false, platform: None, proxy: None,
            allow_private_network: false, allow_file_access: false, obey_robots: false, adblock_lists: vec![], block_urls: vec![], block_cidrs: vec![],
            storage_dir: None, v8_flags: None, script_budget: Duration::from_secs(30), module_budget: Duration::from_secs(30), heap_limit_mb: 1024, gc: GcOptions::default(),
            insecure_tls: false, http_timeout: Duration::from_secs(30), settle_limit: Duration::from_secs(15), net: Default::default(), identity: Default::default() }
    }
}
/// When V8 looks for garbage: more memory for less CPU time or the other way round.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GcOptions {
    /// Heap size in MB at which V8 starts its first full collection by itself; later ones depend on what survived.
    /// None = 4. One value for the whole process: that of the first browser.
    pub auto_min_mb: Option<u32>,
    /// Closed pages ask V8 for a full collection (after every eighth page) only when the heap has at least this size in MB.
    pub request_min_mb: u32,
}
/// Cookie jar + storage partition. Pages in one context share cookies.
#[derive(Clone, Debug, Default)]
pub struct ContextOptions { pub proxy: Option<String>, pub user_agent: Option<String>, /// Time zone and locale, make it with `Place::new`; what is None comes from the browser
    pub place: crate::timezone::Place }
#[derive(Clone, Debug, Default)]
pub struct PageOptions { pub viewport: Option<Viewport>, pub init_scripts: Vec<String> }
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Viewport { pub width: u32, pub height: u32, pub device_scale_factor: f32, pub mobile: bool }
/// What media queries see besides the size: set by automation (Emulation.setEmulatedMedia).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MediaPrefs { pub print: bool, pub dark: bool, pub reduced_motion: bool }
impl Default for Viewport { fn default() -> Self { Self { width: 1280, height: 720, device_scale_factor: 1.0, mobile: false } } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitUntil { Commit, DomContentLoaded, Load, NetworkAlmostIdle, NetworkIdle, #[default] Settled, Done }

#[derive(Clone, Debug)]
pub struct NavOptions {
    pub wait_until: WaitUntil,
    pub timeout: Duration,        // whole navigation
    pub settle_cap: Option<Duration>, // max extra wait after load for Settled; None = BrowserConfig::settle_limit
    /// Selector of the content: the navigation ends when it matches too, and fails with `NoMatch` when it does not before `timeout`.
    /// Settled then waits for it instead of judging by itself whether the page shows its content.
    pub wait_for: Option<String>,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub html: Option<String>,     // set content instead of fetching; url is then the base URL
    /// Longest wait for `wait_until` after the page has started to arrive; then the page is taken as it is.
    pub wait_cap: Option<Duration>,
    /// Page scripts stop for good this long after the start of the navigation.
    pub stop_scripts: Option<Duration>,
    /// The page that starts it (link, form, location); None = the user.
    pub initiator: Option<url::Url>,
}
impl Default for NavOptions {
    fn default() -> Self { Self { wait_until: WaitUntil::Settled, timeout: Duration::from_secs(30), settle_cap: None, wait_for: None,
        method: "GET".into(), headers: vec![], body: None, html: None, wait_cap: None, stop_scripts: None, initiator: None } }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NavResult { pub url: String, pub status: u16, pub headers: Vec<(String, String)>,
    /// No one-shot timer and no request is left. Otherwise `reason` says what is, and `next_timer_ms` when the next such timer is due.
    /// A page that shows its content is not held up by timers, so this can be false after a short wait.
    pub settled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub next_timer_ms: Option<u64>,
    /// Timers that the page has started, intervals too
    #[serde(default, skip_serializing_if = "Option::is_none")] pub pending_timers: Option<PendingTimers>,
    /// What is missing, when it is more than timers. `reason` says why.
    #[serde(skip)] pub short: Option<Short>,
}
/// How much of a page is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Short {
    /// The page itself: its answer broke off, or the time ran out before its end or in one of its scripts.
    Document,
    /// What a script would have done, that ran into a limit for scripts.
    Script,
    /// What the page does after its load: the time ran out while requests were open.
    Time,
    /// The page that this one sends its reader to by itself.
    Next,
}
impl NavResult {
    /// The type that the server gave, without parameters.
    pub fn mime(&self) -> Option<String> { self.headers.iter().find(|h| h.0.eq_ignore_ascii_case("content-type")).map(|h| h.1.split(';').next().unwrap_or("").trim().to_ascii_lowercase()) }
}
/// Can an answer of this type be shown as a page?
pub fn readable(mime: &str) -> bool { mime.is_empty() || mime.starts_with("text/") || ["html", "xml", "json", "javascript"].iter().any(|k| mime.contains(k)) }
impl NavResult {
    /// A sentence for the reader of a page that is not whole, or whose timers still run. `how` names the way to wait for them.
    pub fn unfinished(&self, how: &str) -> Option<String> {
        let why = self.reason.as_deref().unwrap_or("the time ran out");
        match self.short { Some(Short::Document) => return Some(format!("this is not the whole page: {why}")), Some(Short::Script) => return Some(format!("{why}. What it adds is missing here")), Some(Short::Next) => return Some(why.into()), _ => {} }
        let Some(t) = self.pending_timers.as_ref().filter(|_| !self.settled) else { return self.short.map(|_| format!("the time ran out before the page was done: {why}")) };
        Some(format!("read while {} timer{} of the page {} pending{}. What they add is missing here; to wait for it, use {how}", t.count, if t.count == 1 { "" } else { "s" }, if t.count == 1 { "was" } else { "were" }, t.next.first().map(|n| format!(", the next due in {} ms", n.in_ms)).unwrap_or_default()))
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PendingTimers { pub count: usize, /// the first five by time
    pub next: Vec<PendingTimer> }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingTimer { pub in_ms: u64, /// an interval, or a timer that starts itself again
    pub repeats: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DumpFormat { Html, Text, Markdown, Links, StructuredData, SemanticTree, SemanticTreeText, Assets }
#[derive(Clone, Debug, Default)]
pub struct DumpOptions { /// Only this node; wins over `selector`
    pub node: Option<NodeId>, pub selector: Option<String>, pub strip: Vec<String>, pub with_base: bool, pub max_bytes: Option<usize>, pub with_frames: bool,
    /// Load outside style sheets before text, Markdown or a tree is made, so that what they hide is left out.
    pub styles: bool,
    /// What the form fields hold now, for the trees. The page fills it in.
    pub fields: Option<rl_dom::output::Live> }

/// A child frame whose content is missing or incomplete in a dump
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FrameWarning { pub url: String, pub reason: String, /// number of the frame around it, and its element there
    #[serde(skip)] pub parent: u32, #[serde(skip)] pub node: NodeId }
impl std::fmt::Display for FrameWarning { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "frame {}: {}", rl_net::hide_passwords(&self.url), rl_net::hide_passwords(&self.reason)) } }

#[derive(Clone, Debug)]
pub enum Target { Selector(String), Node(NodeId), Point(f64, f64) }

/// Results are CDP-shaped JSON ({"result": RemoteObject, "exceptionDetails"?: ..}).
#[derive(Clone, Debug)]
pub enum RuntimeCmd {
    Evaluate { expression: String, return_by_value: bool, await_promise: bool, world: u32 },
    /// The same command, but eval stays forbidden on pages whose policy forbids it. Without this it is allowed for the time of the command.
    KeepCsp(Box<RuntimeCmd>),
    CallFunctionOn { function: String, this: Option<String>, args: Vec<Value>, return_by_value: bool, await_promise: bool, world: u32 },
    GetProperties { object_id: String, own_only: bool },
    ReleaseObject { object_id: String },
    /// DOM node -> RemoteObject and back
    ResolveNode { node: NodeId, world: u32 },
    NodeForObject { object_id: String },
}
/// One frame of a page. `id` stays the same when the frame navigates; the main frame is 0.
#[derive(Clone, Debug, Serialize)]
pub struct FrameInfo { pub id: u32, pub parent: Option<u32>, /// iframe element in the parent's document
    pub node: Option<NodeId>, pub url: String, pub origin: String, pub name: String,
    /// Offset for converting frame-local node numbers into page-wide identifiers.
    #[serde(skip)] pub base: NodeId }
/// Any other number is an isolated world: its own V8 context and globals on the same document. It is made on first use.
pub const MAIN_WORLD: u32 = 0;

/// A tool registered by a page through `document.modelContext`. Every text in it is untrusted page content.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageTool {
    pub id: u64, pub name: String, #[serde(skip_serializing_if = "Option::is_none")] pub title: Option<String>, pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")] pub input_schema: Option<Value>, #[serde(skip_serializing_if = "Option::is_none")] pub output_schema: Option<Value>,
    /// readOnlyHint, untrustedContentHint, consequentialHint, debugging
    #[serde(skip_serializing_if = "Option::is_none")] pub annotations: Option<Value>,
    pub frame: u32, pub origin: String, pub url: String,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum ToolStatus { Completed, Canceled, Error }
/// `gone`: the page went away (the tool opened another page, for example) before there was a result.
#[derive(Clone, Debug, Serialize)]
pub struct ToolOutcome { pub status: ToolStatus, pub output: Option<Value>, pub error: Option<String>, pub gone: bool }
/// At most `max` bytes, cut between characters.
pub fn cut_text(t: &str, max: usize) -> String { if t.len() <= max { return t.into() } let mut n = max; while !t.is_char_boundary(n) { n -= 1 } format!("{}…", &t[..n]) }

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PageEvent {
    NavigationStarted { url: String, loader_id: u64 },
    Navigated { url: String, loader_id: u64 }, // commit
    NavigatedWithinDocument { url: String },
    DomContentLoaded, Load, Settled,
    ContextCreated { world: u32 },
    Request { id: u64, loader_id: u64, url: String, method: String, headers: Vec<(String, String)>, body: Option<String>, resource_type: String },
    /// Comes before `Request`: all headers it goes out with, cookies too.
    RequestHeaders { id: u64, headers: Vec<(String, String)> },
    /// Comes before `Response` or `ResponsePaused` of a request that was sent on: the addresses that did so, with their status.
    Redirected { id: u64, hops: Vec<(String, u16)> },
    Response { id: u64, url: String, status: u16, headers: Vec<(String, String)>, mime: String, from_cache: bool },
    RequestFinished { id: u64, bytes: u64 },
    RequestFailed { id: u64, error: String, canceled: bool },
    /// Interception: answer with Page::resolve_request
    RequestPaused { id: u64, url: String, method: String, headers: Vec<(String, String)>, body: Option<String>, resource_type: String },
    /// The head of a response came, see Page::set_intercept_responses; answer with Page::resolve_request.
    /// `auth`: the server asks for a sign-in. InterceptAction::Auth is allowed then, and any other response follows as a second event.
    ResponsePaused { id: u64, url: String, status: u16, headers: Vec<(String, String)>, mime: String, from_cache: bool, auth: bool },
    /// `world` = the JS world the message, error or call came from
    Console { level: String, text: String, args: Vec<Value>, world: u32 },
    Exception { text: String, stack: Option<String>, world: u32 },
    BindingCalled { name: String, payload: String, world: u32 },
    /// alert | confirm | prompt | beforeunload. Answered at once unless `Page::hold_dialogs` or `set_dialog_rules` is used.
    Dialog { kind: String, message: String, default: String },
    /// Follows every `Dialog`. `text` is what an accepted prompt returned.
    DialogClosed { kind: String, accepted: bool, text: Option<String> },
    Popup { url: String },
    /// Child frames; the page itself has events of its own. A frame is `Attached` once, and may go from `Started` to `Stopped` many times.
    Frame { frame: FrameInfo, step: FrameStep },
    /// The frame `id` is gone, with everything in it: the frames below it come first.
    FrameDetached { id: u32 },
    /// After `Page::intercept_drags`: the mouse began to drag something. `data` has the form of Input.DragData in CDP; go on with `Page::drag_event`.
    DragIntercepted { data: Value },
    /// A page started a (not shared) web worker; `id` is for Page::worker_runtime
    WorkerStarted { id: u64, url: String, name: String },
    WorkerStopped { id: u64 },
    /// WebMCP: tools the page registered or took back, and calls of them. Names and texts are written by the page.
    ToolsAdded { tools: Vec<PageTool> },
    ToolsRemoved { tools: Vec<PageTool> },
    ToolInvoked { call: u64, tool: u64, name: String, frame: u32, input: String },
    ToolResponded { call: u64, outcome: ToolOutcome },
    Closed,
}
/// `Started`: `url` is where it goes. `Navigated`: it has a new document. `Moved`: only the address changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum FrameStep { Attached, Started, Navigated, Moved, DomContentLoaded, Load, Stopped }
/// Who answers a kind of dialog. `Ask`: the client, with `Page::answer_dialog`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogRule { Accept, Dismiss, Ask }
#[derive(Clone, Debug)]
pub enum InterceptAction {
    Continue { url: Option<String>, method: Option<String>, headers: Option<Vec<(String, String)>>, body: Option<Vec<u8>> },
    Fulfill { status: u16, status_text: String, headers: Vec<(String, String)>, body: Vec<u8> },
    Fail { reason: String },
    /// Only for ResponsePaused: go on with another head; None = as it came.
    Head { status: Option<u16>, status_text: Option<String>, headers: Option<Vec<(String, String)>> },
    /// Only for ResponsePaused with `auth`: ask again with HTTP Basic credentials.
    Auth { user: String, password: String },
}
/// A file for `<input type=file>`
#[derive(Clone, Debug, Default)]
pub struct UploadFile { pub name: String, pub mime: String, /// ms since 1970
    pub modified: f64, pub data: Vec<u8> }
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Cookie {
    pub name: String, pub value: String, pub domain: String, pub path: String,
    pub expires: Option<f64>, pub http_only: bool, pub secure: bool, pub same_site: Option<String>,
}

/// What `Page::with_view` closures see, on the page's worker thread.
pub struct PageView<'a> {
    pub doc: &'a mut Document,
    pub url: String,
    pub viewport: Viewport,
    pub scroll: (f64, f64),
    pub media: MediaPrefs,
    /// Loaded CSS in document order (style and link elements)
    pub stylesheets: Vec<(NodeId, Arc<str>)>,
}

/// What a form field holds right now. `node` is its number in its own document.
#[derive(Clone, Debug, Default)]
pub struct FieldState { pub node: NodeId, /// a password comes as dots
    pub value: String, pub checked: bool, pub disabled: bool, /// text of the chosen option of a select
    pub label: String }

/// Scroll positions of a frame: the window, and the boxes that are not at their start.
#[derive(Clone, Debug, Default)]
pub struct Scrolls { /// Another number for every state; 0 when nothing is scrolled
    pub id: u64, pub window: [f32; 2], pub boxes: rustc_hash::FxHashMap<NodeId, [f32; 2]> }
impl Scrolls {
    pub fn set(&mut self, node: Option<NodeId>, x: f32, y: f32) {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        match node { None => self.window = [x, y], Some(n) if x == 0.0 && y == 0.0 => { self.boxes.remove(&n); } Some(n) => { self.boxes.insert(n, [x, y]); } }
        self.id = if self.boxes.is_empty() && self.window == [0.0; 2] { 0 } else { LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 };
    }
}

/// What an observer sees of an element, in coordinates of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sight {
    /// Border box: x, y, w, h
    pub rect: [f32; 4],
    /// What is inside: the visible part of a box that scrolls, the content of an image or iframe, else the border box
    pub inner: [f32; 4],
    /// What the boxes around it leave visible: left, top, right, bottom
    pub cut: [f32; 4],
    /// Is it inside the root that was asked for?
    pub inside: bool,
}

/// What the engine asks of layout. rl-layout implements it; the binary installs it with
/// `rl_engine::set_layout_provider`. Without one, all rects are zero.
pub trait LayoutProvider: Send + Sync + 'static {
    /// Border-box rects (x, y, w, h) in page coordinates for all rendered elements.
    fn rects(&self, view: &PageView) -> rustc_hash::FxHashMap<NodeId, [f32; 4]>;
    /// Computed style value as CSS text.
    fn computed(&self, view: &PageView, node: NodeId, prop: &str) -> Option<String> { self.computed_all(view, node, &[prop]).pop().flatten() }
    /// Several at once: the layout is looked up only once
    fn computed_all(&self, view: &PageView, node: NodeId, props: &[&str]) -> Vec<Option<String>>;
    /// The same for the ::before or ::after of the element. None without one.
    fn computed_pseudo(&self, _view: &PageView, _node: NodeId, _after: bool, _prop: &str) -> Option<String> { None }
    /// Does CSS hide this element, or something around it? Answered without a layout of the page.
    fn hides(&self, view: &PageView, nodes: &[NodeId]) -> Vec<bool>;
    /// Elements at a point of the window, the topmost first; only that one unless `all`. With a modal dialog open: only what is in it.
    fn hits(&self, view: &PageView, at: &Scrolls, x: f32, y: f32, all: bool) -> Vec<NodeId>;
    /// Border box of an element in the window, then one rect for each line when it covers several. Empty without a box.
    fn window_rects(&self, view: &PageView, at: &Scrolls, node: NodeId) -> Vec<[f32; 4]>;
    /// What an observer with this root (None = the window) sees of elements, None for those that are not shown.
    fn sights(&self, view: &PageView, at: &Scrolls, nodes: &[NodeId], root: Option<NodeId>) -> Vec<Option<Sight>>;
    /// Sizes before transforms: width and height of the border box, then of the content, and left and top padding. 0 without a box and for inline boxes.
    fn sizes(&self, view: &PageView, nodes: &[NodeId]) -> Vec<[f32; 6]>;
    /// Does every box move with the window? Not so with position fixed or sticky.
    fn moves_as_one(&self, view: &PageView) -> bool;
    /// Width and height of what can be scrolled to in a box; in the window for the root element.
    fn extent(&self, view: &PageView, node: NodeId) -> [f32; 2];
    /// Tells for every element of this view what the styles do to it. For callers that ask about many elements.
    fn shown<'v>(&self, _view: &'v PageView<'_>) -> Option<Box<dyn Fn(NodeId) -> Option<rl_dom::output::Shown> + 'v>> { None }
    /// Elements that a style sheet may hide, and what the styles make of any element, without a layout. None when no rule of the
    /// page hides anything that is there, unless `always`.
    fn veil<'v>(&self, _view: &'v PageView<'_>, _always: bool) -> Option<rl_dom::output::Veil<'v>> { None }
    /// Runs canvas 2D commands (JSON, see rl-layout canvas.rs) on straight RGBA pixels. `images` are the RGBA sources they name.
    fn draw(&self, _w: u32, _h: u32, _px: &mut [u8], _cmds: &str, _images: &[Vec<u8>]) -> std::result::Result<(), String> { Err("canvas drawing is not installed".into()) }
    /// Width, ascent and descent of one line of text in a CSS `font` shorthand.
    fn measure_text(&self, _font: &str, _text: &str) -> Option<[f32; 3]> { None }
    /// Straight RGBA pixels of an encoded image (png, jpeg, gif, webp, svg).
    fn decode_image(&self, _data: &[u8]) -> Option<(u32, u32, Vec<u8>)> { None }
}

// Signatures of the handles (bodies in browser.rs):
//
// Browser (Clone + Send + Sync)
//   fn new(BrowserConfig) -> Result<Browser>
//   fn config(&self) -> &BrowserConfig
//   fn new_context(&self, ContextOptions) -> Result<Context>
//   fn default_context(&self) -> Context
//   async fn new_page(&self, PageOptions) -> Result<Page>            // in the default context
//   async fn fetch_raw(&self, url: &str) -> Result<RawResponse>      // no DOM, no JS
// Context (Clone + Send + Sync)
//   fn id(&self) -> u64
//   async fn new_page(&self, PageOptions) -> Result<Page>;  fn answers_dialogs(&self, bool)
//   fn cookies(&self) -> Vec<Cookie>;  fn set_cookie(&self, Cookie) -> Result<()>;  fn delete_cookie(&self, name, domain: Option<&str>, path: Option<&str>);  fn clear_cookies(&self)
// Page (Clone + Send + Sync)
//   fn id(&self) -> u64;  fn context(&self) -> &Context
//   fn events(&self) -> rl_engine::events::Receiver<Arc<PageEvent>>
//   async fn goto(&self, url: &str, NavOptions) -> Result<NavResult>
//   async fn reload(&self, NavOptions) -> Result<NavResult>;  async fn go_back(&self, NavOptions) / go_forward -> Result<Option<NavResult>>
//   async fn url(&self) -> Result<String>;  async fn title(&self) -> Result<String>
//   async fn eval(&self, js: &str) -> Result<Value>                  // awaits promises, JSON by value, JS throw = Err
//   async fn runtime(&self, RuntimeCmd) -> Result<Value>
//   async fn worker_runtime(&self, worker: u64, RuntimeCmd) -> Result<Value>
//   async fn dump(&self, DumpFormat, DumpOptions) -> Result<String>
//   async fn live(&self) -> Result<rl_dom::output::Live>             // listeners and form values, empty without scripts
//   async fn fields(&self, NodeId) -> Result<Vec<FieldState>>       // all fields of the document that holds the node, 0 = the main one; shadow trees too
//   async fn with_view<R: Send + 'static>(&self, f: impl FnOnce(&mut PageView) -> R + Send + 'static) -> Result<R>
//   async fn with_frame_view(&self, frame: u32, f) -> Result<R>;  async fn click_in(&self, frame: u32, NodeId) -> Result<Outcome>      // one frame, number from `frames`
//   async fn wait_for_selector(&self, css: &str, timeout: Duration) -> Result<NodeId>
//   async fn wait_for_function(&self, js: &str, timeout: Duration) -> Result<Value>
//   async fn click(&self, Target) -> Result<()>;  async fn hover(&self, Target) -> Result<()>
//   async fn fill(&self, Target, &str) -> Result<()>;  async fn type_text(&self, Option<Target>, &str) -> Result<()>
//   async fn type_checked(&self, Option<Target>, &str, secret: bool) -> Result<FieldCheck>;  async fn fill_checked(&self, Target, FieldValue, secret: bool) -> Result<FieldCheck>   // reads the fields again, field_check.rs
//   async fn press_key(&self, Option<Target>, key: &str) -> Result<()>
//   async fn select_option(&self, Target, values: &[String]) -> Result<Vec<String>>;  async fn set_checked(&self, Target, bool) -> Result<()>
//   async fn click_checked(&self, Target, button: i32, count: u32) -> Result<Outcome>   // says what changed; an error when something covers the target
//   async fn drag(&self, from: Target, to: Target) -> Result<Outcome>;  async fn intercept_drags(&self, bool);  async fn drag_event(&self, kind, x, y, &Value, modifiers)
//   async fn scroll(&self, Option<Target>, dx: f64, dy: f64) -> Result<Outcome>         // the box around the target or under the pointer, else the page
//   async fn scroll_to(&self, Option<NodeId>, x: Option<f64>, y: Option<f64>) -> Result<(f64, f64, Option<NodeId>)>  // new position and what scrolled, None = page
//   async fn dispatch_mouse(&self, kind: &str, x: f64, y: f64, button: i32) -> Result<()>   // mousedown|mouseup|mousemove|wheel
//   async fn dispatch_click(&self, kind, x, y, button, count: u32, modifiers: Option<u32>) -> Result<()>            // the same with the number of clicks, 0 = counted by time and place
//   async fn dispatch_key(&self, kind: &str, key: &str, code: &str, text: Option<&str>, modifiers: u32) -> Result<()>
//   async fn add_init_script(&self, source: &str, world: u32) -> Result<u64>;  async fn remove_init_script(&self, u64) -> Result<()>
//   async fn add_binding(&self, name: &str, world: Option<u32>) -> Result<()>  // window[name](str) -> PageEvent::BindingCalled; None = every world
//   async fn remove_binding(&self, name: &str) -> Result<()>         // no more events for it; the function stays where it is
//   async fn set_extra_headers(&self, Vec<(String, String)>) -> Result<()>;  async fn set_user_agent(&self, &str) -> Result<()>
//   async fn set_viewport(&self, Viewport) -> Result<()>
//   async fn set_timezone(&self, Option<&str>) -> Result<()>;  async fn set_locale(&self, Option<&str>) -> Result<()>;  async fn set_languages(&self, Option<&str>) -> Result<()>  // None = as the context
//   async fn set_intercept(&self, url_patterns: Option<Vec<String>>) -> Result<()>;  fn resolve_request(&self, id: u64, InterceptAction)
//   async fn set_dialog_answer(&self, accept: bool, text: Option<String>) -> Result<()>  // for all dialogs nobody else answers
//   fn set_dialog_rules(&self, [Option<DialogRule>; 4]);  fn hold_dialogs(&self, bool);  fn answer_dialog(&self, accept: bool, text: Option<String>) -> bool
//   fn next_dialog(&self, accept: bool, text: Option<String>);  fn open_dialog(&self) -> Option<(String, String)>;  async fn dialog_opened(&self)
//   async fn try_close(&self) -> Result<bool>                        // asks beforeunload first
//   async fn set_intercept_responses(&self, url_patterns: Option<Vec<String>>) -> Result<()>;  async fn set_files(&self, NodeId, Vec<UploadFile>) -> Result<()>
//   async fn set_dialog_answer(&self, accept: bool, text: Option<String>) -> Result<()>
//   async fn response_body(&self, request_id: u64) -> Result<bytes::Bytes>
//   async fn frames(&self) -> Result<Vec<FrameInfo>>                 // parents before children
//   async fn tools(&self) -> Result<Vec<PageTool>>;  async fn call_tool(&self, name: &str, input: Value, timeout: Duration) -> Result<ToolOutcome>   // WebMCP, tools.rs
//   async fn prepare_tool(&self, id: Option<u64>, name: &str, input: Value) -> Result<u64>;  async fn run_tool(&self, call: u64) -> Result<()>;  async fn cancel_tool(&self, call: u64) -> Result<bool>
//   async fn wait_state(&self, WaitUntil, timeout) -> Result<bool>   // no navigation; false = not reached in time
//   fn set_overrides(&self, Option<Arc<Overrides>>);  async fn overrides(&self) -> Result<Option<Arc<Overrides>>>;  async fn skips_images(&self) -> Result<bool>
//   fn set_downloads(&self, Option<downloads::DownloadSink>)          // None = attachments become the document
//   async fn content_signals(&self) -> Result<Option<Vec<(String, String)>>>   // None = robots.txt was not read
//   async fn close(&self) -> Result<()>
#[derive(Clone, Debug, Default)]
pub struct RawResponse { pub url: String, pub status: u16, pub headers: Vec<(String, String)>, pub body: bytes::Bytes }
