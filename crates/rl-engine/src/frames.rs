//! Child frames: a tree of `Frame`s below the page's main frame. Every child has its own document and V8 context.
//! Same-origin windows are real global objects (V8 security tokens keep other origins out);
//! other origins see a proxy made by 25-frames.js.
use crate::{csp::{Trust, Use}, api::{FrameInfo, FrameStep, FrameWarning, PageEvent}, api::Viewport, api::WaitUntil, ops::{self, Cur}, page::{self, Frame, NetResp, PageInner, State}};
use rl_dom::{DOC, NIL, NodeId, StreamParser};
use rl_net::{Request, ResourceKind, referrer_for, same_site};
use rustc_hash::FxHashMap;
use std::{cell::{Cell, RefCell}, rc::{Rc, Weak}, time::{Duration, Instant}};
use url::Url;

const MAX_LEVEL: u32 = 8;
const MAX_FRAMES: usize = 100;
/// A slow frame holds back the parent's `load` event at most this long.
const HOLD: Duration = Duration::from_secs(10);

/// Links a V8 context to its frame, so a native function works on the document of the window it belongs to.
pub struct Slot { frame: Weak<Frame>, world: u32, keep: RefCell<Option<Rc<Frame>>> }
/// Node numbers up to here belong to the main frame. In numbers for clients the upper 8 bits name a child document, see `base`.
pub const LOCAL: NodeId = 0xff_ffff;
/// One browsing context. `uid` and `node` stay when the frame navigates.
struct Child { node: NodeId, uid: u32, seq: u32, /** address of the page that belongs there and is not complete yet */ loading: Option<String>, frame: Rc<Frame> }
#[derive(Default)]
pub struct Tree {
    pub uid: u32, level: u32, parent: Option<(Weak<Frame>, NodeId)>,
    /// None = decided by the URL (main frame)
    origin: Option<String>, /// URL that stands in for about: documents
    creator: Option<Url>, no_script: bool, /// from the sandbox attribute, also of the frames around this one
    boxed: bool, no_top: bool, no_origin: bool,
    /// Names set through `window.name`, by frame number; kept on the main frame
    names: RefCell<FxHashMap<u32, String>>,
    /// Why the content of a frame is missing or incomplete: address and reason, by element
    trouble: RefCell<FxHashMap<NodeId, (String, String)>>,
    children: RefCell<Vec<Child>>, slots: RefCell<Vec<Rc<Slot>>>, next: Cell<u32>, pub saw_tag: Cell<bool>,
    /// Number of this document for clients, 0 = not given yet; on the main frame the last one given
    tag: Cell<u32>, /// size of the window once input or a client needed it
    size: Cell<Option<(u32, u32)>>, /// main frame: where the pointer is
    pointer: RefCell<Weak<Frame>>,
}
impl Tree { pub fn is_root(&self) -> bool { self.parent.is_none() } }

enum Src { Blank, Html(String), Url { url: Url, method: String, body: Option<Vec<u8>>, ctype: String } }

impl Frame {
    /// Origin of a child, or None for the main frame.
    pub fn child_origin(&self) -> Option<String> { self.tree.origin.clone() }
    /// Its origin equals no other one: a sandboxed frame, or one with a `data:` address.
    pub fn is_opaque(&self) -> bool { self.tree.origin.as_deref() == Some("null") }
    /// URL used as referrer, base and cookie owner.
    pub fn owner_url(&self) -> Url { self.tree.creator.clone().unwrap_or_else(|| self.url.borrow().clone()) }
    pub fn scripts_off(&self) -> bool { self.tree.no_script }
    /// `window.name`: what script set, or the name of the iframe element.
    pub fn name(self: &Rc<Self>) -> String {
        if let Some(n) = self.root().tree.names.borrow().get(&self.tree.uid) { return n.clone() }
        self.tree.parent.as_ref().and_then(|(p, n)| Some(p.upgrade()?.dom.borrow().attr(*n, "name")?.to_string())).unwrap_or_default()
    }
    pub fn root(self: &Rc<Self>) -> Rc<Frame> { let mut f = self.clone(); while let Some(p) = f.parent() { f = p } f }
    fn parent(&self) -> Option<Rc<Frame>> { self.tree.parent.as_ref().and_then(|p| p.0.upgrade()) }
    /// The frame around this one and the iframe element in it.
    pub fn holder(&self) -> Option<(Rc<Frame>, NodeId)> { self.tree.parent.as_ref().and_then(|(p, n)| Some((p.upgrade()?, *n))) }
    pub fn has_children(&self) -> bool { !self.tree.children.borrow().is_empty() }
    pub fn child(&self, n: NodeId) -> Option<Rc<Frame>> { self.current_child(n) }
    pub fn viewport(&self) -> Viewport { let mut v = self.page().viewport.get(); if let Some((w, h)) = self.tree.size.get() { (v.width, v.height) = (w, h) } v }
    /// Set the size of a child window. A hidden iframe (no size) changes nothing.
    pub fn fit(self: &Rc<Self>, w: f64, h: f64) {
        let new = (w.round() as u32, h.round() as u32); if new.0 == 0 || new.1 == 0 || self.tree.size.get() == Some(new) { return }
        self.tree.size.set(Some(new)); self.invalidate(); let v = self.viewport();
        self.hook("resize", |s| vec![v8::Integer::new(s, v.width as i32).into(), v8::Integer::new(s, v.height as i32).into(), v8::Number::new(s, v.device_scale_factor as f64).into()]);
        refit(self);
    }
    /// An observer in this frame depends on the frames around it, so changes there count from now on.
    pub fn watch(self: &Rc<Self>) { let mut f = Some(self.clone()); while let Some(g) = f { if g.scrolled.get().is_none() { g.scrolled.set(Some(g.dom.borrow().version)) } f = g.parent() } }
    /// For observers. First seven numbers: the root in coordinates of the window (x, y, w, h), how far this window is from the one
    /// that the root belongs to (x, y), and 1 when that is out of bounds for this origin. Then for each node 1 or 0 for "can be
    /// seen", its box x, y, w, h, and what is visible there: left, top, right, bottom.
    /// `root`: an element, None = the window of the page; `own` = the window of this frame.
    pub fn sights(self: &Rc<Self>, root: Option<NodeId>, own: bool, nodes: &[NodeId]) -> Vec<f64> {
        let v = self.viewport(); let mut r = [0.0, 0.0, v.width as f32, v.height as f32]; let mut at = [0.0f32; 2]; let mut far = false; let mut shown = true;
        let mut port = [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY]; let look = |f: &Rc<Frame>, n: &[NodeId], root| match crate::layout_provider() { Some(p) => f.style_view(|w| p.sights(w, &f.scrolls.borrow(), n, root)), None => vec![None; n.len()] };
        if let Some(n) = root { r = look(self, &[n], None).pop().flatten().unwrap_or_default().inner }
        else if own { if let Some((p, n)) = self.holder() { if let Some(s) = look(&p, &[n], None).pop().flatten() { (r[2], r[3]) = (s.inner[2], s.inner[3]) } } }
        else {
            let mut f = self.clone();
            while let Some((p, n)) = f.holder() {
                let Some(s) = look(&p, &[n], None).pop().flatten() else { shown = false; break }; let i = s.inner; at = [at[0] + i[0], at[1] + i[1]];
                port = [port[0].max(i[0].max(s.cut[0]) - at[0]), port[1].max(i[1].max(s.cut[1]) - at[1]), port[2].min((i[0] + i[2]).min(s.cut[2]) - at[0]), port[3].min((i[1] + i[3]).min(s.cut[3]) - at[1])]; f = p;
            }
            if !Rc::ptr_eq(&f, self) { let v = f.viewport(); r = [-at[0], -at[1], v.width as f32, v.height as f32]; far = origin_key(&f) != origin_key(self) }
        }
        let mut o = Vec::with_capacity(7 + 9 * nodes.len()); o.extend(r.iter().chain(&at).map(|x| f64::from(*x))); o.push(far.into());
        for s in look(self, nodes, root) {
            let s = s.unwrap_or_default(); let c = [s.cut[0].max(port[0]), s.cut[1].max(port[1]), s.cut[2].min(port[2]), s.cut[3].min(port[3])];
            o.push((s.inside && shown).into()); o.extend(s.rect.iter().chain(&c).map(|x| f64::from(*x)))
        }
        o
    }
    fn current_child(&self, n: NodeId) -> Option<Rc<Frame>> { self.tree.children.borrow().iter().find(|c| c.node == n).map(|c| c.frame.clone()) }
}
/// Width and height of the `<frame>` elements that hold a child window. The page around them decides their size alone,
/// so scripts in them see it from the start.
fn cells(f: &Rc<Frame>) -> Vec<(NodeId, f32, f32)> {
    let l: Vec<NodeId> = { let d = f.dom.borrow(); f.tree.children.borrow().iter().map(|c| c.node).filter(|n| d.tag(*n) == "frame").collect() };
    let Some(p) = crate::layout_provider().filter(|_| !l.is_empty()) else { return vec![] };
    let r = f.view(|v| p.rects(v)); l.into_iter().filter_map(|n| r.get(&n).map(|r| (n, r[2], r[3]))).collect()
}
/// Gives the windows in a frameset their new size.
pub fn refit(f: &Rc<Frame>) { for (n, w, h) in cells(f) { if let Some(c) = f.current_child(n) { c.fit(w as f64, h as f64) } } }
fn refit_soon(f: &Rc<Frame>) { let f = f.clone(); tokio::task::spawn_local(async move { if f.alive.get() { refit(&f) } }); }
/// The element whose child window has this name, or -1
pub fn child_named(f: &Rc<Frame>, name: &str) -> i32 { f.tree.children.borrow().iter().find(|c| c.frame.name() == name).map_or(-1, |c| c.node as i32) }
/// Opaque origins equal only themselves.
pub fn origin_key(f: &Frame) -> String { let o = f.origin(); if o == "null" { format!("null {}", if f.tree.is_root() { 0 } else { f.tree.uid }) } else { o } }
pub fn walk(f: &Rc<Frame>, go: &mut impl FnMut(&Rc<Frame>)) { go(f); let l: Vec<_> = f.tree.children.borrow().iter().map(|c| c.frame.clone()).collect(); for c in l { walk(&c, go) } }
/// Something moved while a script ran: tells the observers of the frames whose document changed, and those of the frames inside
/// a frame that changed or was scrolled.
pub fn stir(f: &Rc<Frame>, page: &Rc<PageInner>, scope: &mut v8::PinScope<'_, '_, ()>) {
    let mut l = vec![]; if f.tree.is_root() && !f.has_children() { if f.scrolled.get().is_none() { return } l.push(f.clone()) } else { walk(&f.root(), &mut |f| l.push(f.clone())) }
    let mut moved: Vec<Rc<Frame>> = vec![];
    for f in l {
        let Some(now) = f.dom.try_borrow().ok().map(|d| d.version) else { continue }; let seen = f.scrolled.get(); let own = seen.is_some_and(|v| v != now); if own { f.scrolled.set(Some(now)) }
        let up = f.holder().is_some_and(|(p, _)| moved.iter().any(|m| Rc::ptr_eq(m, &p)));
        if own || up && seen.is_some() { if let Some((ctx, hooks)) = f.world(scope, crate::MAIN_WORLD) {
            let cur = Cur { page: page.clone(), frame: f.clone(), world: crate::MAIN_WORLD }; let _g = ops::enter(&cur); let scope = &mut v8::ContextScope::new(scope, ctx);
            page::call_hook(scope, hooks, if own { "moved" } else { "geometry" }, &[], page);
        } }
        let at = f.scrolls.borrow().id; if (f.stirred.replace(at) != at) | own | up { moved.push(f) }
    }
}
/// Permissions policy for features that are off in frames of other origins: every frame up to the top needs `allow`.
pub fn allows(f: &Rc<Frame>, feature: &str) -> bool {
    let Some((p, n)) = f.tree.parent.as_ref().and_then(|(p, n)| Some((p.upgrade()?, *n))) else { return f.tree.is_root() };
    let listed = || p.dom.borrow().attr(n, "allow").is_some_and(|a| a.split(';').any(|d| { let mut w = d.split_ascii_whitespace(); w.next().is_some_and(|k| k.eq_ignore_ascii_case(feature)) && {
        let l: Vec<&str> = w.collect(); l.is_empty() || l.iter().any(|&o| match o { "*" | "'src'" => true, "'none'" | "'self'" => false, o => Url::parse(o).is_ok_and(|u| u.origin().ascii_serialization() == f.origin()) }) } }));
    (origin_key(&p) == origin_key(f) || listed()) && allows(&p, feature)
}
pub fn all(root: &Rc<Frame>) -> Vec<Rc<Frame>> { let mut l = vec![]; walk(root, &mut |f| l.push(f.clone())); l }
pub fn by_uid(f: &Rc<Frame>, uid: u32) -> Option<Rc<Frame>> { let mut r = None; walk(&f.root(), &mut |x| if x.tree.uid == uid { r = Some(x.clone()) }); r }

// ---------- numbers for clients ----------
/// What to add to the node numbers of a document so that clients can tell its nodes from those of other frames; 0 for the main frame.
/// A child document gets its number when a client first meets it, and loses it when the frame goes somewhere else.
pub fn base(f: &Rc<Frame>) -> NodeId {
    if f.tree.is_root() { return 0 } if f.tree.tag.get() == 0 {
        let root = f.root(); let mut used = vec![]; walk(&root, &mut |x| if !x.tree.is_root() { used.push(x.tree.tag.get()) });
        let mut t = root.tree.tag.get(); loop { t = t % 254 + 1; if !used.contains(&t) { break } } root.tree.tag.set(t); f.tree.tag.set(t);
    }
    f.tree.tag.get() << 24
}
pub fn public(f: &Rc<Frame>, n: NodeId) -> NodeId { if n > LOCAL { n } else { base(f) | n } }
fn by_tag(f: &Rc<Frame>, tag: u32) -> Option<Rc<Frame>> { let mut r = None; walk(&f.root(), &mut |x| if !x.tree.is_root() && x.tree.tag.get() == tag { r = Some(x.clone()) }); r }
/// Frame and node of a number from a client. None: its document is gone.
pub fn locate(f: &Rc<Frame>, id: NodeId) -> Option<(Rc<Frame>, NodeId)> {
    if id > LOCAL { if let Some(c) = by_tag(f, id >> 24) { return Some((c, id & LOCAL)) } }
    let r = f.root(); if id > LOCAL && id as usize >= r.dom.borrow().nodes.len() { return None } Some((r, id))
}
/// Frame, world and node base for a command about remote objects. World numbers carry the frame in the upper 16 bits. Nodes of
/// frames with the origin of the page are looked up from the main frame, so its functions can take them; others stay in their own window.
pub fn realm(root: &Rc<Frame>, world: u32, cmd: &mut serde_json::Value) -> anyhow::Result<(Rc<Frame>, u32, NodeId)> {
    let mut f = if world >> 16 == 0 { root.clone() } else { by_tag(root, world >> 16).ok_or_else(|| anyhow::anyhow!("Cannot find context with specified id"))? };
    if let Some(id) = cmd["node"].as_u64().filter(|n| cmd["cmd"] == "ResolveNode" && *n > LOCAL as u64) {
        let (g, n) = locate(root, id as NodeId).ok_or_else(|| anyhow::anyhow!("No node with given id found"))?;
        if origin_key(&g) != origin_key(&f) { f = g; cmd["node"] = n.into() }
    }
    let b = base(&f); if b != 0 { cmd["world"] = (b >> 8 | world & 0xffff).into() } Ok((f, world & 0xffff, b))
}
/// Remember the frame under the pointer; returns the one before.
pub fn pointer(root: &Rc<Frame>, f: &Rc<Frame>) -> Option<Rc<Frame>> { std::mem::replace(&mut *root.tree.pointer.borrow_mut(), Rc::downgrade(f)).upgrade() }
/// The keyboard goes to this frame now: in every document around it the iframe is the active element.
pub fn focused(f: &Rc<Frame>) {
    let mut c = f.clone(); while let Some((p, n)) = c.holder() { if p.current_child(n).is_none() { return } if p.dom.borrow().focus != n { if p.has_js() { p.hook("frameFocus", |s| vec![v8::Integer::new(s, n as i32).into()]) } else { set_focus(&p, n) } } c = p }
}
/// The same while a script runs, for `focus()` called in a frame.
pub fn focused_by_script(s: &mut v8::PinScope, c: &Cur) {
    let mut f = c.frame.clone(); while let Some((p, n)) = f.holder() { if p.current_child(n).is_none() { return }
        if p.dom.borrow().focus != n { if p.has_js() { enter(s, &c.page, &p, c.world, |s, h, _| { let k = ops::key(s, "frameFocus"); let g = v8::Local::<v8::Function>::try_from(h.get(s, k)?).ok()?; let a = v8::Integer::new(s, n as i32).into(); g.call(s, h.into(), &[a]) }); } else { set_focus(&p, n) } } f = p }
}
fn set_focus(f: &Frame, n: NodeId) { let mut d = f.dom.borrow_mut(); d.focus = n; d.version += 1 }

// ---------- contexts ----------
/// Called for every new context, before any page script runs in it.
pub fn register(f: &Rc<Frame>, page: &PageInner, s: &mut v8::PinScope, ctx: v8::Local<v8::Context>, world: u32) {
    if !f.tree.is_root() { mark(f, page, s) }
    if page.multi.get() { bind(f, s, ctx, world) }
}
/// From now on the page has more than one context: tell each which frame and world it belongs to.
pub fn mark(f: &Rc<Frame>, page: &PageInner, s: &mut v8::PinScope<'_, '_, ()>) {
    if page.multi.replace(true) { return }
    walk(&f.root(), &mut |x| for (w, c) in x.contexts() { let c = v8::Local::new(s, &c); let s = &mut v8::ContextScope::new(s, c); bind(x, s, c, w) });
}
fn bind(f: &Rc<Frame>, s: &mut v8::PinScope, ctx: v8::Local<v8::Context>, world: u32) {
    if ctx.get_slot::<Slot>().is_some() { return }
    let slot = Rc::new(Slot { frame: Rc::downgrade(f), world, keep: RefCell::new(None) });
    ctx.set_slot(slot.clone()); f.tree.slots.borrow_mut().push(slot);
    ctx.set_security_token(ops::key(s, &format!("{world} {}", origin_key(f))));
}
/// The frame which the running native function belongs to, when that is not the frame that entered JS.
pub fn own(s: &v8::PinScope, c: &Cur) -> Option<Cur> {
    let slot = s.get_current_context().get_slot::<Slot>()?;
    let frame = slot.frame.upgrade()?;
    if Rc::ptr_eq(&frame, &c.frame) && slot.world == c.world { return None }
    Some(Cur { page: c.page.clone(), frame, world: slot.world })
}

// ---------- loading ----------
/// Notes why a frame shows nothing or not all of its page. It reaches the user with the text of the page.
pub fn trouble(p: &Frame, n: NodeId, url: &str, reason: impl Into<String>) { p.tree.trouble.borrow_mut().insert(n, (short(url), short(&reason.into()))); }
/// For people and logs: one line and not too long. Addresses can hold whole documents (`data:`), and a page can write
/// line ends and terminal codes into the address of a frame.
pub fn short(url: &str) -> String {
    let mut c = url.chars(); let s: String = c.by_ref().take(500).map(|c| if c.is_control() { ' ' } else { c }).collect(); if c.next().is_some() { s + "..." } else { s }
}
/// What a reader has to know about the content of the frame in element `n`
pub fn warning(p: &Rc<Frame>, n: NodeId) -> Option<FrameWarning> {
    let say = |url: String, reason: String| Some(FrameWarning { url, reason, parent: p.tree.uid, node: n });
    if let Some((u, r)) = p.tree.trouble.borrow().get(&n) { return say(u.clone(), r.clone()) }
    let l = p.tree.children.borrow(); let c = l.iter().find(|c| c.node == n)?;
    if let Some(u) = &c.loading { return say(u.clone(), "it was still loading".into()) }
    let d = c.frame.dom.borrow();
    if c.frame.scripts_off() && d.find_tag("script") != NIL && rl_dom::output::to_text(&d, DOC).trim().is_empty() { return say(short(c.frame.url.borrow().as_str()), "it is empty because its sandbox attribute forbids scripts".into()) }
    None
}
pub fn may_warn(f: &Frame) -> bool { f.has_children() || !f.tree.trouble.borrow().is_empty() }
/// Warnings for all frames of the page, hidden ones too
pub fn warnings(f: &Rc<Frame>) -> Vec<FrameWarning> {
    let mut l = vec![];
    walk(f, &mut |f| if may_warn(f) { let d = f.dom.borrow(); let mut n: Vec<NodeId> = f.tree.children.borrow().iter().map(|c| c.node).chain(f.tree.trouble.borrow().keys().copied()).filter(|n| page::connected(&d, *n)).collect(); n.sort_unstable(); n.dedup(); l.extend(n.into_iter().filter_map(|n| warning(f, n))) });
    l
}
/// `javascript:` addresses that pages use for an empty frame, such as `javascript:false` and `javascript:void(0)`
fn shows_nothing(u: &Url) -> bool {
    u.scheme() == "javascript" && matches!(&*String::from_utf8_lossy(&page::pct(u.path())).chars().filter(|c| !c.is_whitespace() && !";()'\"".contains(*c)).collect::<String>().to_ascii_lowercase(), "" | "false" | "true" | "void0" | "undefined" | "null" | "0")
}
/// Find frames that the parser put into the document.
pub fn scan(f: &Rc<Frame>) {
    let mut l: Vec<NodeId> = vec![];
    { let d = f.dom.borrow(); let mut roots = vec![DOC]; while let Some(r) = roots.pop() { for n in d.descendants(r) { if let rl_dom::NodeData::Element { name, shadow, .. } = &d.node(n).data { if *shadow != NIL { roots.push(*shadow) } if matches!(&*name.local, "iframe" | "frame") { l.push(n) } } } } }
    for n in l { if f.current_child(n).is_none() { inserted(f, n) } }
}
/// An iframe was connected, or its src/srcdoc changed.
pub fn inserted(f: &Rc<Frame>, n: NodeId) {
    if !f.alive.get() { return }
    if f.dom.borrow().tag(n) == "frameset" { if f.has_children() { refit_soon(f) } return }
    let (srcdoc, src, sandbox, lazy) = { let d = f.dom.borrow(); if !page::connected(&d, n) || !matches!(d.tag(n), "iframe" | "frame") { return }
        (d.attr(n, "srcdoc").map(String::from), d.attr(n, "src").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()), d.attr(n, "sandbox").map(|s| s.to_ascii_lowercase()), d.attr(n, "loading").is_some_and(|l| l.eq_ignore_ascii_case("lazy"))) };
    f.tree.trouble.borrow_mut().remove(&n);
    let mut why = None;
    let src = match (srcdoc, src) {
        (Some(h), _) => Src::Html(h),
        (None, Some(s)) => match f.base_url().join(&s) { Ok(u) if matches!(u.scheme(), "http" | "https" | "data") => Src::Url { url: u, method: "GET".into(), body: None, ctype: String::new() },
            Ok(u) if u.scheme() == "about" || shows_nothing(&u) => Src::Blank,
            Ok(u) if u.scheme() == "javascript" => { why = Some((u.to_string(), "javascript: addresses do not run in frames".into())); Src::Blank }
            Ok(u) => { why = Some((u.to_string(), format!("{}: addresses are not supported in frames", u.scheme()))); Src::Blank }
            Err(_) => { why = Some((s, "this is not a valid address".into())); Src::Blank } },
        _ => Src::Blank };
    let src = if f.page().skips(ResourceKind::Subdocument) { match &src { Src::Url { url, .. } => why = Some((url.to_string(), "loading frames is switched off (resource type iframe)".into())), Src::Html(_) => why = Some(("about:srcdoc".into(), "loading frames is switched off (resource type iframe)".into())), Src::Blank => {} } Src::Blank } else { src };
    if let Some((u, r)) = why { trouble(f, n, &u, r) }
    if let Src::Url { url, .. } = &src { let mut same = 0; let mut a = Some(f.clone()); while let Some(x) = a { let mut u = x.url.borrow().clone(); u.set_fragment(url.fragment()); if u == *url { same += 1 } a = x.parent() } if same > 1 { trouble(f, n, url.as_str(), "the page contains itself"); return } }
    let old = f.current_child(n);
    if old.is_none() {
        let root = f.root(); let mut count = 0; walk(&root, &mut |_| count += 1);
        if f.tree.level + 1 > MAX_LEVEL || count > MAX_FRAMES {
            let u = match &src { Src::Url { url, .. } => url.to_string(), Src::Html(_) => "about:srcdoc".into(), Src::Blank => String::new() };
            if !u.is_empty() { trouble(f, n, &u, if count > MAX_FRAMES { format!("the page has more than {MAX_FRAMES} frames") } else { format!("it is more than {MAX_LEVEL} frames deep") }) }
            f.complain("frame not loaded: too many or too deeply nested frames"); return }
        let uid = root.tree.next.get() + 1; root.tree.next.set(uid);
        // the initial empty document is there at once, like in browsers
        let c = make(f, n, uid, Url::parse("about:blank").unwrap(), sandbox.as_deref(), String::new());
        c.blank(); f.tree.children.borrow_mut().push(Child { node: n, uid, seq: 0, loading: None, frame: c.clone() }); tell(&c, FrameStep::Attached); if f.dom.borrow().tag(n) == "frame" { refit_soon(f) }
    }
    load(f, n, src, sandbox, lazy, f.owner_url());
}
fn make(p: &Rc<Frame>, n: NodeId, uid: u32, url: Url, sandbox: Option<&str>, referrer: String) -> Rc<Frame> {
    let has = |t: &str| sandbox.is_none_or(|s| s.split_ascii_whitespace().any(|x| x == t));
    let about = url.scheme() == "about";
    let no_origin = !has("allow-same-origin") || p.tree.no_origin; let origin = if no_origin { "null".into() } else if about { p.origin() } else { url.origin().ascii_serialization() };
    let tree = Tree { uid, level: p.tree.level + 1, parent: Some((Rc::downgrade(p), n)), origin: Some(origin), creator: about.then(|| p.base_url()), no_script: !has("allow-scripts") || p.tree.no_script,
        boxed: sandbox.is_some() || p.tree.boxed, no_origin, no_top: p.tree.no_top || !(has("allow-top-navigation") || has("allow-top-navigation-by-user-activation")), ..Default::default() };
    // documents that no server sent have the policy of the page around them
    let own = matches!(url.scheme(), "about" | "data" | "blob"); let f = Frame::with_tree(p.weak_page(), url, p.loader, referrer, tree); if own { f.set_csp(p.csp.get()) } f
}
/// Keeps `load` of a frame waiting, for a limited time.
pub struct Hold(Rc<Frame>, Cell<bool>);
impl Hold {
    pub fn new(f: &Rc<Frame>) -> Rc<Self> { f.blockers.set(f.blockers.get() + 1); let h = Rc::new(Hold(f.clone(), Cell::new(true))); let w = Rc::downgrade(&h); tokio::task::spawn_local(async move { tokio::time::sleep(HOLD).await; if let Some(h) = w.upgrade() { h.release() } }); h }
    fn release(&self) { if self.1.replace(false) { self.0.blockers.set(self.0.blockers.get() - 1); self.0.poke() } }
}
impl Drop for Hold { fn drop(&mut self) { self.release() } }

/// Does X-Frame-Options keep this page out of a frame? Several values that differ refuse it, as in browsers.
fn refuses(h: &[(String, String)], top: &str, own: &str) -> bool {
    let mut l: Vec<String> = h.iter().filter(|h| h.0.eq_ignore_ascii_case("x-frame-options")).flat_map(|h| h.1.split(',')).map(|v| v.trim().to_ascii_lowercase()).collect(); l.sort(); l.dedup();
    match &l[..] { [] => false, [v] => v == "deny" || (v == "sameorigin" && top != own), l => l.iter().any(|v| matches!(&**v, "deny" | "allowall" | "sameorigin")) }
}
/// `by` is the document that asked for the load.
fn load(p: &Rc<Frame>, n: NodeId, src: Src, sandbox: Option<String>, lazy: bool, by: Url) {
    let Some((uid, seq)) = p.tree.children.borrow_mut().iter_mut().find(|c| c.node == n).map(|c| { c.seq += 1; c.loading = match &src { Src::Url { url, .. } => Some(short(url.as_str())), Src::Html(_) => Some("about:srcdoc".into()), Src::Blank => None }; (c.uid, c.seq) }) else { return };
    let hold = (p.state.get() != State::Loaded && !lazy).then(|| Hold::new(p));
    let (p, busy) = (p.clone(), p.busy());
    tokio::task::spawn_local(async move {
        let (_busy, _hold) = (busy, hold);
        tokio::task::yield_now().await;
        let current = |p: &Rc<Frame>| p.alive.get() && p.tree.children.borrow().iter().any(|c| c.node == n && c.seq == seq);
        // An answer without a page leaves the page that is there
        let bare = |p: &Rc<Frame>| current(p) && p.current_child(n).is_some_and(|c| c.url.borrow().as_str() == "about:blank");
        let ready = |p: &Rc<Frame>| if let Some(c) = p.tree.children.borrow_mut().iter_mut().find(|c| c.node == n && c.seq == seq) { c.loading = None; tell(&c.frame, FrameStep::Stopped) };
        if !current(&p) { return } if let Some(c) = p.current_child(n) { let to = match &src { Src::Url { url, .. } => url.to_string(), Src::Html(_) => "about:srcdoc".into(), Src::Blank => "about:blank".into() }; p.page().emit(|| PageEvent::Frame { frame: FrameInfo { url: to, ..info(&c) }, step: FrameStep::Started }) }
        enum Body { None, Text(String), Net(NetResp) }
        let (mut policy, blocked) = (None, || (Some(Url::parse("data:text/html,").unwrap()), Body::Text(String::new())));
        let (url, body) = match src {
            Src::Blank => (None, Body::None),
            Src::Html(h) => (Some(Url::parse("about:srcdoc").unwrap()), Body::Text(h)),
            Src::Url { url, .. } if !p.csp_url(Use::Frame, &url, &Trust::default(), None) => { trouble(&p, n, url.as_str(), "the page around it forbids this frame (Content-Security-Policy)"); blocked() }
            Src::Url { url, .. } if url.scheme() == "data" => { let t = page::data_text(&url);
                match page::data_url(&url).map(|d| d.0) { None => trouble(&p, n, url.as_str(), "this is not a valid data: address"), Some(m) if !page::readable(&m) => trouble(&p, n, url.as_str(), format!("it is {m}, not a page")), Some(_) => {} }
                (Some(url), Body::Text(t.unwrap_or_default())) }
            Src::Url { url, method, body, ctype } => {
                let page = p.page(); let mut r = Request::get(url.clone()); r.method = method; r.kind = ResourceKind::Subdocument; r.jar = Some(page.ctx.jar.clone());
                if body.is_some() { r.headers.push(("content-type".into(), if ctype.is_empty() { "application/x-www-form-urlencoded".into() } else { ctype })) } r.body = body.map(Into::into);
                // cookies go along only when both the page around the frame and the one that asked are of the same site
                r.referrer = Some(by.to_string()); r.page_url = Some(if same_site(&by, &url) { p.owner_url() } else { by.clone() }); r.opaque = p.is_opaque();
                let hops = p.csp_hops(Use::Frame, &Trust::default()); r.hops = hops.clone().map(|h| h as _);
                match page.request(Some(&p), r, "iframe", p.loader).await {
                    Ok(r) if matches!(r.status, 204 | 205) => { if bare(&p) { trouble(&p, n, url.as_str(), format!("HTTP {}, the server sent no content", r.status)) } return ready(&p) }
                    Ok(r) if crate::downloads::wanted(&page, &r) => { crate::downloads::save(&page, r, None); if bare(&p) { trouble(&p, n, url.as_str(), "it is a download, not a page") } return ready(&p) }
                    Ok(r) => { let mut u = r.url.clone(); if u.fragment().is_none() { u.set_fragment(url.fragment()) }
                        if !current(&p) { return }
                        policy = crate::csp_frame::of(&page, &r.headers, &u); let far = !p.csp_framed(policy.as_deref(), &u);
                        // frame-ancestors says more than X-Frame-Options, so it alone counts where it is
                        let deny = !far && !policy.as_ref().is_some_and(|c| c.rules(Use::FrameAncestors)) && refuses(&r.headers, &p.root().origin(), &u.origin().ascii_serialization());
                        let what = r.mime();
                        if deny { trouble(&p, n, u.as_str(), "it refuses to be shown in a frame (X-Frame-Options)") } else if far { trouble(&p, n, u.as_str(), "it refuses to be shown in a frame (frame-ancestors)") }
                        else if !page::readable(&what) { trouble(&p, n, u.as_str(), format!("it is {what}, not a page")) }
                        else if r.status >= 400 { trouble(&p, n, u.as_str(), format!("HTTP {}, its text is an error page", r.status)) }
                        if deny { p.complain(&format!("{u}: refused to be shown in a frame (X-Frame-Options)")); policy = None; blocked() } else if far { policy = None; blocked() } else { (Some(u), Body::Net(r)) } }
                    // like the error page of a browser: another origin, no content
                    Err(e) => { p.csp_hop_failed(hops, &url); if current(&p) { trouble(&p, n, url.as_str(), e.to_string()) } p.complain(&format!("{}: {e}", rl_net::hide_passwords(url.as_str()))); (Some(Url::parse("data:text/html,").unwrap()), Body::Text(String::new())) }
                }
            }
        };
        if !current(&p) { return }
        if let Some(url) = url {
            let referrer = referrer_for(&by, &url).unwrap_or_default(); let f = make(&p, n, uid, url, sandbox.as_deref(), referrer); if policy.is_some() { f.set_csp(policy) } if let Some((_, w, h)) = cells(&p).into_iter().find(|c| c.0 == n) { f.tree.size.set(Some((w as u32, h as u32))) }
            let old = { let mut l = p.tree.children.borrow_mut(); let Some(c) = l.iter_mut().find(|c| c.node == n) else { return }; std::mem::replace(&mut c.frame, f.clone()) };
            retire(&old); p.poke(); tell(&f, FrameStep::Navigated); f.start_worlds();
            match body { Body::Net(r) => f.clone().stream(r).await, Body::Text(t) => { let s = Rc::new(RefCell::new(StreamParser::new(f.dom.clone(), true))); f.feed(&s, &t).await; f.clone().finish(s).await } Body::None => {} }
        } else if let Some(c) = p.current_child(n).filter(|_| current(&p)) { c.start_worlds(); for s in [FrameStep::Navigated, FrameStep::DomContentLoaded, FrameStep::Load] { tell(&c, s) } }
        if !current(&p) { return }
        ready(&p);
        if !p.has_js() && p.dom.borrow().attr(n, "onload").is_some() { let _ = p.js(0, |_, _| ()); }
        p.hook("fire", |s| vec![v8::Integer::new(s, n as i32).into(), ops::js_str(s, "load"), v8::Object::new(s).into()]);
    });
}
/// Stop a frame. Scripts of other frames may still hold its nodes, so its document lives as long as its context.
fn retire(f: &Rc<Frame>) {
    for s in f.tree.slots.borrow_mut().drain(..) { *s.keep.borrow_mut() = Some(f.clone()) }
    let l = std::mem::take(&mut *f.tree.children.borrow_mut()); for c in l { retire(&c.frame); gone(f, c.uid) }
    f.kill();
}
pub fn kill_children(f: &Frame) { let l = std::mem::take(&mut *f.tree.children.borrow_mut()); for c in l { c.frame.kill(); gone(f, c.uid) } }
/// Nodes were taken out of the document: stop the frames among them.
pub fn sweep(f: &Rc<Frame>) {
    if f.tree.children.borrow().is_empty() { return }
    let gone: Vec<Child> = { let d = f.dom.borrow(); let mut l = f.tree.children.borrow_mut(); let (keep, gone) = std::mem::take(&mut *l).into_iter().partition(|c| page::connected(&d, c.node)); *l = keep; gone };
    if !gone.is_empty() { refit_soon(f) } for c in gone { retire(&c.frame); self::gone(f, c.uid) }
}
/// Navigation started by a script, link or form inside a child frame.
pub fn navigate(f: &Rc<Frame>, url: Url, method: String, body: Option<Vec<u8>>, ctype: String, by: Url) {
    let Some((p, n)) = f.tree.parent.as_ref().and_then(|(p, n)| Some((p.upgrade()?, *n))) else { return };
    // addresses for other programs (mailto:, tel:) and those that cannot be shown leave the page that is there
    if !matches!(url.scheme(), "http" | "https" | "data" | "about") {
        if url.scheme() == "blob" { trouble(&p, n, url.as_str(), "blob: addresses are not supported in frames") }
        return f.complain(&format!("the frame cannot go to {}", short(url.as_str())));
    }
    p.tree.trouble.borrow_mut().remove(&n);
    let sandbox = p.dom.borrow().attr(n, "sandbox").map(|s| s.to_ascii_lowercase());
    load(&p, n, if matches!(url.scheme(), "http" | "https" | "data") { Src::Url { url, method, body, ctype } } else { Src::Html(String::new()) }, sandbox, false, by);
}
/// Quiet only when every child frame is quiet too.
pub fn reached(f: &Rc<Frame>, w: WaitUntil) -> Result<(), Option<Instant>> {
    f.reached(w)?;
    if !matches!(w, WaitUntil::Commit | WaitUntil::DomContentLoaded | WaitUntil::Load) { let l: Vec<_> = f.tree.children.borrow().iter().map(|c| c.frame.clone()).collect(); for c in l { reached(&c, w)? } }
    Ok(())
}
/// Everything has loaded, and what is left are timers due at `end` or later: waiting until then changes nothing.
pub fn nothing_before(f: &Rc<Frame>, end: Instant) -> bool { let mut ok = true; walk(f, &mut |f| ok &= f.at_rest() && f.nothing_before(Some(end))); ok }
/// When the engine's own next work in the frame or its child frames is due.
pub fn own_work(f: &Rc<Frame>) -> Option<Instant> { let mut t = None::<Instant>; walk(f, &mut |f| if let Some(d) = f.own_work() { t = Some(t.map_or(d, |t| t.min(d))) }); t }
/// When a request of the frame or its child frames last started or ended.
pub fn last_request(f: &Rc<Frame>) -> Instant { let mut t = f.activity.get(); walk(f, &mut |f| t = t.max(f.activity.get())); t }
/// What the frame and its child frames still have to do.
pub fn left(f: &Rc<Frame>) -> page::Left { let mut l = page::Left::default(); walk(f, &mut |f| l.add(f)); l }
pub fn list(root: &Rc<Frame>) -> Vec<FrameInfo> { let mut l = vec![]; walk(root, &mut |f| l.push(info(f))); l }
fn info(f: &Rc<Frame>) -> FrameInfo {
    FrameInfo { id: f.tree.uid, parent: f.parent().map(|p| p.tree.uid), node: f.tree.parent.as_ref().map(|p| p.1), url: f.url.borrow().to_string(), origin: f.origin(), name: f.name(), base: base(f) }
}
/// Tells the clients of the page, if there are any, what happened to a child frame.
pub fn tell(f: &Rc<Frame>, step: FrameStep) { if let Some(p) = f.weak_page().upgrade() { p.emit(|| PageEvent::Frame { frame: info(f), step }) } }
fn gone(f: &Frame, uid: u32) { if let Some(p) = f.weak_page().upgrade().filter(|p| !p.closed.get()) { p.emit(|| PageEvent::FrameDetached { id: uid }) } }
/// Copy the content of all child frames into `d`, each in a `<div data-frame="URL">` after its iframe.
pub fn embed(f: &Rc<Frame>, d: &mut rl_dom::Document) {
    let l: Vec<_> = f.tree.children.borrow().iter().map(|c| (c.node, c.frame.clone())).collect();
    for (n, c) in l {
        let sub = { let x = c.dom.borrow(); let mut sub = x.clone(); drop(x); embed(&c, &mut sub); sub };
        let parent = d.node(n).parent; if parent == NIL { continue }
        let copy = page::adopt(d, &sub); let body = d.descendants(copy).find(|&x| d.tag(x) == "body").unwrap_or(copy);
        let div = d.create_element("div"); d.set_attr(div, "data-frame", c.url.borrow().as_str());
        while d.node(body).first != NIL { let k = d.node(body).first; d.detach(k); d.append(div, k) }
        let next = d.node(n).next; d.insert(parent, div, next);
    }
}

// ---------- window access from JS ----------
/// kind: 0 = child of iframe node `i`, 1 = parent, 2 = top, 3 = frame number `i`, 4 = `i`-th child.
/// Same origin: the window. Other origin: the frame number. Nothing there: null.
pub fn window<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, kind: i32, i: i32) -> v8::Local<'s, v8::Value> {
    let f = &c.frame; let null = v8::null(s).into();
    let t = match kind { 0 => f.current_child(i as NodeId), 1 => f.parent(), 2 => Some(f.root()), 3 => by_uid(f, i as u32), _ => { let mut l: Vec<_> = f.tree.children.borrow().iter().map(|c| (c.node, c.frame.clone())).collect(); let d = f.dom.borrow(); let order: Vec<_> = d.descendants(DOC).filter(|&n| matches!(d.tag(n), "iframe" | "frame")).collect(); l.sort_by_key(|x| order.iter().position(|n| *n == x.0)); l.into_iter().nth(i.max(0) as usize).map(|x| x.1) } };
    let Some(t) = t else { return null };
    if origin_key(&t) != origin_key(f) { return v8::Integer::new(s, t.tree.uid as i32).into() }
    match enter(s, &c.page, &t, c.world, |_, _, g| Some(g)) { Some(g) => g, None => null }
}
/// The iframe element that holds this frame, for same-origin parents.
pub fn element<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur) -> v8::Local<'s, v8::Value> {
    let null = v8::null(s).into(); let Some((p, n)) = c.frame.tree.parent.as_ref().and_then(|(p, n)| Some((p.upgrade()?, *n))) else { return null };
    if origin_key(&p) != origin_key(&c.frame) { return null }
    enter(s, &c.page, &p, c.world, |s, h, _| { let k = ops::key(s, "wrapNode"); let g = v8::Local::<v8::Function>::try_from(h.get(s, k)?).ok()?; let a = v8::Integer::new(s, n as i32).into(); g.call(s, h.into(), &[a]) }).unwrap_or(null)
}
/// Go into another context while a script is running: the same world of another frame, or another world.
fn enter<'s>(s: &mut v8::PinScope<'s, '_>, page: &Rc<PageInner>, t: &Rc<Frame>, world: u32, go: impl for<'i> FnOnce(&mut v8::PinScope<'s, 'i>, v8::Local<'s, v8::Object>, v8::Local<'s, v8::Value>) -> Option<v8::Local<'s, v8::Value>>) -> Option<v8::Local<'s, v8::Value>> {
    let cur = Cur { page: page.clone(), frame: t.clone(), world }; let _g = ops::enter(&cur);
    if !t.has_world(world) && (!t.alive.get() || t.make_world(s, world).is_err()) { return None }
    let (ctx, hooks) = t.world(s, world)?; let g: v8::Local<v8::Value> = ctx.global(s).into();
    let s = &mut v8::ContextScope::new(s, ctx); go(s, hooks, g)
}
/// Keeps the hooks of a window with its context, for nodes of a frame that is gone.
pub fn remember(s: &mut v8::PinScope, ctx: v8::Local<v8::Context>, hooks: v8::Local<v8::Object>) { let k = hooks_key(s); ctx.global(s).set_private(s, k, hooks.into()); }
fn hooks_key<'s>(s: &v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> { let n = v8::String::new(s, "rl hooks"); v8::Private::for_api(s, n) }
/// A node of another window comes into this document: moved (mode 0), copied alone (1) or with its children (2).
/// Returns [new ids, what `hooks.nodeGone` of the old window says about them], or null when no window of this origin has the node.
pub fn take<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, v: v8::Local<'s, v8::Value>, mode: i32) -> v8::Local<'s, v8::Value> {
    let null = v8::null(s).into(); let Ok(o) = v8::Local::<v8::Object>::try_from(v) else { return null }; let me = &c.frame; let same = |f: &Rc<Frame>| !Rc::ptr_eq(f, me) && origin_key(f) == origin_key(me);
    let mut l: Vec<(Rc<Frame>, v8::Local<v8::Context>, v8::Local<v8::Object>)> = vec![]; let mut live = vec![]; walk(&me.root(), &mut |f| if same(f) { live.push(f.clone()) });
    for f in live { if let Some((x, h)) = f.world(s, 0) { l.push((f, x, h)) } }
    // the window that made the node comes first; its frame may be gone already
    if let Some(ctx) = o.get_creation_context(s) { if let Some(f) = ctx.get_slot::<Slot>().and_then(|t| t.frame.upgrade()) {
        if let Some(i) = l.iter().position(|x| Rc::ptr_eq(&x.0, &f)) { l.swap(0, i) } else if same(&f) { let k = hooks_key(s); if let Some(h) = ctx.global(s).get_private(s, k).and_then(|h| v8::Local::<v8::Object>::try_from(h).ok()) { l.insert(0, (f, ctx, h)) } }
    } }
    let m = v8::Integer::new(s, mode).into();
    for (f, ctx, hooks) in l {
        let ask = |s: &mut v8::PinScope<'s, '_>, name: &str, a: &[v8::Local<'s, v8::Value>]| -> Option<v8::Local<'s, v8::Value>> {
            let cur = Cur { page: c.page.clone(), frame: f.clone(), world: 0 }; let _g = ops::enter(&cur); let s = &mut v8::ContextScope::new(s, ctx);
            let k = ops::key(s, name); v8::Local::<v8::Function>::try_from(hooks.get(s, k)?).ok()?.call(s, hooks.into(), a) };
        let Some(n) = ask(s, "nodeOut", &[v, m]) else { return null }; let n = n.int32_value(s).unwrap_or(-1); if n < 0 { continue }
        let moved = page::graft(&mut me.dom.borrow_mut(), &f.dom.borrow(), n as NodeId, mode != 1, mode == 0);
        { let from = f.done_scripts.borrow(); if mode == 0 && !from.is_empty() { me.done_scripts.borrow_mut().extend(moved.iter().filter(|x| from.contains(&x.0)).map(|x| x.1)) } }
        let old: Vec<NodeId> = moved.iter().map(|x| x.0).collect(); let new: Vec<NodeId> = moved.iter().map(|x| x.1).collect(); let old = ops::ids(s, &old);
        let Some(r) = ask(s, "nodeGone", &[old, m]) else { return null };
        let new = ops::ids(s, &new); return v8::Array::new_with_elements(s, &[new, r]).into();
    }
    null
}
// ---------- worlds ----------
/// Copy a value into the current context. Only plain data crosses between worlds: primitives, bytes and lists of them.
fn carry<'s>(s: &mut v8::PinScope<'s, '_>, v: v8::Local<'s, v8::Value>, level: u32) -> Option<v8::Local<'s, v8::Value>> {
    if v.is_symbol() || level > 6 { return None }
    if !v.is_object() { return Some(v) }
    if v.is_array_buffer_view() { return ops::bytes(v).map(|b| ops::u8a(s, b)) }
    let a = v8::Local::<v8::Array>::try_from(v).ok()?; let mut l = Vec::with_capacity(a.length() as usize);
    for i in 0..a.length() { let x = a.get_index(s, i)?; l.push(carry(s, x, level + 1)?) }
    Some(v8::Array::new_with_elements(s, &l).into())
}
/// `op.peer(world, ...args)`: call `rl.hooks.peer(...args)` in another world of the same frame. An error thrown there is thrown here
/// again, as a new object. Undefined when that world does not exist.
pub fn peer<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, a: &ops::Args<'s>) -> Option<v8::Local<'s, v8::Value>> {
    let world = ops::int(s, a, 0); if world < 0 || !c.frame.has_world(world as u32) { return None }
    let args: Vec<v8::Local<v8::Value>> = (1..a.length()).map(|i| a.get(i)).collect(); let mut failed = None;
    let r = enter(s, &c.page, &c.frame, world as u32, |s, h, _| {
        v8::tc_scope!(let tc, s);
        let mut l = Vec::with_capacity(args.len()); for x in args { match carry(tc, x, 0) { Some(x) => l.push(x), None => { failed = Some(("DataCloneError".to_string(), "The value cannot be passed to another world.".to_string())); return None } } }
        let k = ops::key(tc, "peer"); let g = v8::Local::<v8::Function>::try_from(h.get(tc, k)?).ok()?;
        let r = g.call(tc, h.into(), &l);
        if r.is_none() && !tc.has_terminated() { if let Some(e) = tc.exception() { tc.reset(); failed = Some(describe(tc, e)) } }
        r
    });
    if let Some((name, text)) = failed { ops::throw(s, &name, &text); return None }
    carry(s, r?, 0)
}
/// Name and message of an error.
fn describe(s: &mut v8::PinScope, e: v8::Local<v8::Value>) -> (String, String) {
    v8::tc_scope!(let tc, s);
    let get = |k: &str| { let o = v8::Local::<v8::Object>::try_from(e).ok()?; let k = ops::key(tc, k); o.get(tc, k).filter(|v| v.is_string()).map(|v| crate::js_text::shown(tc, v)) };
    match (get("name"), get("message")) { (Some(n), Some(m)) => (n, m), _ => ("Error".into(), crate::js_text::shown(tc, e)) }
}
/// Put a function that calls the client into every window of the page, or into those of one world.
pub fn add_binding(f: &Rc<Frame>, name: &str, world: Option<u32>) { let mut l = vec![]; walk(f, &mut |x| l.push(x.clone())); for x in l { x.add_binding(name, world) } }

/// The wrapper of a node of another frame with the same origin, by its number for clients.
pub fn node<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, id: NodeId) -> v8::Local<'s, v8::Value> {
    let null = v8::null(s).into(); let Some((f, n)) = locate(&c.frame, id) else { return null }; if origin_key(&f) != origin_key(&c.frame) || n as usize >= f.dom.borrow().nodes.len() { return null }
    enter(s, &c.page, &f, c.world, |s, h, _| { let k = ops::key(s, "wrapNode"); let g = v8::Local::<v8::Function>::try_from(h.get(s, k)?).ok()?; let a = v8::Integer::new(s, n as i32).into(); g.call(s, h.into(), &[a]) }).unwrap_or(null)
}
/// Number for clients and description of a node that belongs to another window of this origin, or null.
pub fn whose<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur, v: v8::Local<'s, v8::Value>) -> v8::Local<'s, v8::Value> {
    let me = origin_key(&c.frame); let mut l = vec![]; walk(&c.frame.root(), &mut |f| if !Rc::ptr_eq(f, &c.frame) && f.has_js() && origin_key(f) == me { l.push(f.clone()) });
    for f in l {
        let r = enter(s, &c.page, &f, c.world, |s, h, _| { let k = ops::key(s, "nodeInfo"); v8::Local::<v8::Function>::try_from(h.get(s, k)?).ok()?.call(s, h.into(), &[v]) });
        let Some(a) = r.and_then(|r| v8::Local::<v8::Array>::try_from(r).ok()) else { continue }; let Some(n) = a.get_index(s, 0).and_then(|n| n.uint32_value(s)) else { continue };
        let n = v8::Number::new(s, public(&f, n) as f64); a.set_index(s, 0, n.into()); return a.into();
    }
    v8::null(s).into()
}
/// Who started the running script: [frame number, origin], or null when it is this frame.
pub fn caller<'s>(s: &mut v8::PinScope<'s, '_>, c: &Cur) -> v8::Local<'s, v8::Value> {
    match ops::cur() { Some(o) if !Rc::ptr_eq(&o.frame, &c.frame) => { let v = [v8::Integer::new(s, o.frame.tree.uid as i32).into(), ops::js_str(s, &o.frame.origin())]; v8::Array::new_with_elements(s, &v).into() } _ => v8::null(s).into() }
}
/// postMessage to a window of another origin. `ports` are the message ports that move there.
pub fn post(s: &mut v8::PinScope, c: &Cur, uid: i32, data: Vec<u8>, target: &str, ports: v8::Local<v8::Value>) {
    let Some(t) = by_uid(&c.frame, uid as u32) else { return }; if target != "*" && target != t.origin() { return }
    let ports: Vec<v8::Global<v8::Value>> = v8::Local::<v8::Array>::try_from(ports).map(|l| (0..l.length()).filter_map(|i| l.get_index(s, i)).map(|p| v8::Global::new(s, p)).collect()).unwrap_or_default();
    let (from, origin, busy) = (c.frame.tree.uid, c.frame.origin(), t.busy());
    tokio::task::spawn_local(async move { let _busy = busy; tokio::task::yield_now().await;
        let t = by_uid(&t, uid as u32).unwrap_or(t); if t.has_js() { t.hook("frameMessage", |s| { let l: Vec<_> = ports.iter().map(|p| v8::Local::new(s, p)).collect(); vec![ops::u8a(s, data), ops::js_str(s, &origin), v8::Integer::new(s, from as i32).into(), v8::Array::new_with_elements(s, &l).into()] }) } });
}
/// Tells the other windows with this origin that a stored value changed. Pages in other tabs do not hear of it.
pub fn storage_changed(c: &Cur, kind: String, l: [Option<String>; 3]) {
    let me = origin_key(&c.frame); let url = c.frame.url.borrow().to_string(); let mut to = vec![]; walk(&c.frame.root(), &mut |f| if !Rc::ptr_eq(f, &c.frame) && f.has_js() && origin_key(f) == me { to.push((f.clone(), f.busy())) });
    if to.is_empty() { return }
    tokio::task::spawn_local(async move { for (f, _busy) in to { if f.alive.get() { f.hook("storage", |s| { let mut v = vec![ops::js_str(s, &kind)]; for x in &l { v.push(match x { Some(x) => ops::js_str(s, x), None => v8::null(s).into() }) } v.push(ops::js_str(s, &url)); v }) } } });
}
/// The frame a target name means: its number, -1 = none (a new window), -2 = this one.
pub fn named(c: &Cur, name: &str) -> i32 {
    let f = &c.frame; let num = |t: &Rc<Frame>| if Rc::ptr_eq(t, f) { -2 } else { t.tree.uid as i32 };
    match name.to_ascii_lowercase().as_str() { "" | "_self" => return -2, "_blank" => return -1, "_parent" => return f.parent().map_or(-2, |p| num(&p)), "_top" => return num(&f.root()), _ => {} }
    let mut r = None; let mut look = |x: &Rc<Frame>| if r.is_none() && x.name() == name { r = Some(num(x)) };
    walk(f, &mut look); walk(&f.root(), &mut look); r.unwrap_or(-1)
}
pub fn set_name(c: &Cur, name: String) { if c.page.worker.get().is_none() { c.frame.root().tree.names.borrow_mut().insert(c.frame.tree.uid, name); } }
/// May script of `f` make `t` go somewhere else?
fn may_steer(f: &Rc<Frame>, t: &Rc<Frame>) -> bool {
    let mut a = Some(t.clone()); while let Some(x) = a { if Rc::ptr_eq(&x, f) { return true } a = x.parent() }
    if t.tree.is_root() { return !f.tree.no_top } if f.tree.boxed { return false }
    let k = origin_key(f); let mut a = Some(t.clone()); while let Some(x) = a { if origin_key(&x) == k { return true } a = x.parent() } false
}
/// `otherWindow.location = url`, and links, forms and window.open with the name of another frame.
pub fn go(c: &Cur, uid: i32, url: &str, method: String, body: Option<Vec<u8>>, ctype: String) {
    let f = &c.frame; let Some(t) = by_uid(f, uid as u32) else { return }; let Ok(u) = f.base_url().join(url) else { return };
    if !may_steer(f, &t) { return f.complain(&format!("a frame with URL {} may not navigate the frame with URL {}", f.url.borrow(), t.url.borrow())) }
    if u.scheme() == "javascript" && origin_key(&t) != origin_key(f) { return f.complain("a javascript: URL cannot run in a frame of another origin") }
    page::js_navigate(&Cur { page: c.page.clone(), frame: t, world: 0 }, Some(f.owner_url()), u.to_string(), method, body, ctype, false)
}
