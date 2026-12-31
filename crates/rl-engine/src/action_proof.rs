//! Proof that an action of a tool did something. Changes count only while the events of the action run, and in the timers
//! and animation frames that these start: what a page does by itself at the same moment is no proof.
use crate::{frames, page::{Frame, PageInner}};
use rl_dom::NodeId;
use serde_json::{Map, Value, json};
use std::{cell::{Cell, RefCell}, rc::Rc, time::{Duration, Instant}};

/// What a checked action did: `seen` is the proof. Nothing in it means that nothing observable changed.
#[derive(Clone, Debug, Default)]
pub struct Outcome { /// What was done or tried, e.g. "clicked <button#go> at (10, 20)"
    pub did: String, pub seen: Vec<String>, /// Facts for programs: element, at, dx, dy ...
    pub facts: Map<String, Value> }
impl Outcome {
    pub fn changed(&self) -> bool { !self.seen.is_empty() }
    pub fn status(&self) -> &'static str { if self.changed() { "success" } else { "no_effect" } }
    pub fn json(&self) -> Value { let mut m = Map::new(); m.insert("status".into(), self.status().into()); m.insert(if self.changed() { "seen" } else { "tried" }.into(), if self.changed() { json!(self.seen) } else { json!(self.did) }); m.extend(self.facts.clone()); m.into() }
    /// "Clicked <button#go>: the page changed", or "no_effect: clicked <button#go>, but nothing changed"
    pub fn told(&self) -> String {
        if !self.changed() { return format!("no_effect: {}", self.did) }
        let mut c = self.did.chars(); let did = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default(); format!("{did}: {}", self.seen.join(", "))
    }
}

#[derive(Clone, Default)]
pub struct Seen { document: u64, scrolled: bool, focus: Option<Option<String>>, /** it went to something that takes text or a choice */ field: bool, went: Vec<String>, asked: Vec<String>, more: u32, /** the newest request */ last: String, dialogs: Vec<String>, windows: Vec<String>, others: Vec<&'static str>, timers: u32 }
impl Seen {
    pub fn went(&mut self, url: &str) { self.went.push(cut(url)) }
    pub fn gone_to(&self) -> Option<&str> { self.went.last().map(|s| s.as_str()) }
    pub fn asked(&mut self, method: &str, url: &str) { self.last = format!("{} {}", method.to_uppercase(), cut(url)); if self.asked.is_empty() { self.asked.push(self.last.clone()) } else { self.more += 1 } }
    pub fn requests(&self) -> u32 { self.asked.len() as u32 + self.more }
    pub fn last_request(&self) -> &str { &self.last }
    pub fn dialog(&mut self, kind: &str, message: &str) { self.dialogs.push(format!("{kind} \"{}\"", cut(message))) }
    /// How the newest dialog was answered. The text for a prompt is not told: it can be a secret.
    pub fn answered(&mut self, yes: bool) { if let Some(d) = self.dialogs.last_mut() { d.push_str(if yes { ", answered with OK" } else { ", answered with Cancel" }) } }
    pub fn window(&mut self, url: &str) { self.windows.push(cut(url)) }
    pub fn other(&mut self, what: &'static str) { if !self.others.contains(&what) { self.others.push(what) } }
    pub fn timer(&mut self) { self.timers += 1 }
    /// Did the page do something because of the action?
    pub fn acted(&self) -> bool { self.document > 0 || self.timers > 0 || !(self.went.is_empty() && self.asked.is_empty() && self.dialogs.is_empty() && self.others.is_empty()) }
    /// More than a timer that may do something later, or the focus
    fn plain(&self) -> bool { self.document > 0 || self.scrolled || !(self.went.is_empty() && self.asked.is_empty() && self.dialogs.is_empty() && self.windows.is_empty() && self.others.is_empty()) }
    pub fn list(&self) -> Vec<String> {
        let mut l = vec![]; if let Some(u) = self.went.last() { l.push(format!("the page went to {u}")) } l.extend(self.dialogs.iter().map(|d| format!("a dialog opened: {d}"))); l.extend(self.windows.iter().map(|u| format!("it asked for a new window: {u}")));
        if let Some(u) = self.asked.first() { l.push(if self.more == 0 { format!("it sent a request: {u}") } else { format!("it sent {} requests, first {u}", self.more + 1) }) }
        if self.document > 0 { l.push("the page changed".into()) } if self.scrolled { l.push("the page scrolled".into()) } l.extend(self.others.iter().map(|s| s.to_string()));
        if self.timers > 0 && !self.plain() { l.push("a timer was started, nothing else was seen yet".into()) }
        // A dead button gets the focus as well
        if let Some(f) = self.focused().filter(|_| self.field || !l.is_empty()) { l.push(f) } l
    }
    pub fn focused(&self) -> Option<String> { self.focus.as_ref().map(|f| match f { Some(e) => format!("the focus went to {e}"), None => "the focused element lost the focus".into() }) }
}
/// Cuts between words and parts of an address: half a password would not be recognized and hidden any more.
fn cut(s: &str) -> String { let mut o: String = s.chars().take(200).collect(); if o.len() < s.len() { o.truncate(o.rfind([' ', '\n', '/', '?', '&', '=', '#']).map_or(0, |i| i + 1)); o.push_str("...") } o }

fn takes_input(d: &rl_dom::Document, n: NodeId) -> bool {
    match d.tag(n) { "textarea" | "select" => true, "input" => !matches!(d.attr(n, "type").unwrap_or("").to_ascii_lowercase().as_str(), "button" | "submit" | "reset" | "image" | "checkbox" | "radio" | "file"), _ => d.attr(n, "contenteditable").is_some_and(|v| !v.eq_ignore_ascii_case("false")) }
}
struct Mark { uid: u32, dom: *const (), changes: u64, focus: NodeId, scroll: u64 }
fn mark(f: &Rc<Frame>) -> Mark { let d = f.dom.borrow(); Mark { uid: f.tree.uid, dom: Rc::as_ptr(&f.dom) as *const (), changes: (d.version + f.unseen.get()).wrapping_sub(f.quiet.get()), focus: d.focus, scroll: f.scrolls.borrow().id } }
#[derive(Default)]
pub struct Proof { on: Cell<bool>, act: Cell<u32>, base: RefCell<Vec<Mark>>, seen: RefCell<Seen> }
impl Proof {
    /// A new action starts now: called by the page script right before the events that matter.
    pub fn begin(&self, p: &Rc<PageInner>) { self.act.set(self.act.get().wrapping_add(1).max(1)); *self.seen.borrow_mut() = Seen::default(); self.go_on(p) }
    pub fn go_on(&self, p: &Rc<PageInner>) { *self.base.borrow_mut() = frames::all(&p.cur_frame()).iter().map(mark).collect(); self.on.set(true) }
    /// The events are over. Later changes count only in what they started.
    pub fn stop(&self, p: &Rc<PageInner>) {
        if !self.on.replace(false) { return } let base = std::mem::take(&mut *self.base.borrow_mut()); let mut s = self.seen.borrow_mut(); let now = frames::all(&p.cur_frame());
        if now.len() != base.len() { s.document += 1 }
        for f in &now { let m = mark(f); let Some(b) = base.iter().find(|b| b.uid == m.uid && b.dom == m.dom) else { s.document += 1; continue };
            s.document += m.changes.wrapping_sub(b.changes); s.scrolled |= m.scroll != b.scroll;
            if m.focus != b.focus { let d = f.dom.borrow(); let there = m.focus != rl_dom::NIL && d.connected(m.focus); s.field |= there && takes_input(&d, m.focus); s.focus = Some(there.then(|| describe(&d, m.focus))) } }
    }
    pub fn note(&self, f: impl FnOnce(&mut Seen)) { if self.on.get() { f(&mut self.seen.borrow_mut()) } }
    pub fn on(&self) -> bool { self.on.get() }
    /// The number of the running action for a timer that starts now, 0 without one
    pub fn tag(&self) -> u32 { if self.on.get() { self.act.get() } else { 0 } }
    /// Runs something that the action `tag` started: its changes count, unless another action began since.
    pub fn run<R>(&self, p: &Rc<PageInner>, tag: u32, f: impl FnOnce() -> R) -> R { if tag == 0 || tag != self.act.get() || self.on.get() { return f() } self.go_on(p); let r = f(); self.stop(p); r }
    pub fn seen(&self) -> Seen { self.seen.borrow().clone() }
    /// Gives the timers of the action up to 300 ms to show what they do, but does not wait when there is proof already.
    pub async fn wait(&self, p: &Rc<PageInner>) {
        let end = Instant::now() + Duration::from_millis(300); let act = self.act.get();
        while !self.seen.borrow().plain() && self.act.get() == act { let Some(due) = frames::all(&p.cur_frame()).iter().filter_map(|f| f.next_of(act)).min().filter(|t| *t < end) else { return }; tokio::time::sleep_until((due + Duration::from_millis(1)).into()).await }
    }
}
/// `<button#go.big>`
pub fn describe(d: &rl_dom::Document, n: NodeId) -> String { let mut s = format!("<{}", d.tag(n)); if let Some(i) = d.attr(n, "id").filter(|i| !i.is_empty()) { s += &format!("#{i}") } for c in d.attr(n, "class").unwrap_or("").split_whitespace() { s += &format!(".{c}") } s + ">" }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dialog_tells_its_answer() {
        let mut s = Seen::default(); s.answered(true); s.dialog("confirm", "Sure?"); s.answered(false); s.dialog("prompt", "Name?"); s.answered(true); s.dialog("alert", "done");
        assert_eq!(s.list(), ["a dialog opened: confirm \"Sure?\", answered with Cancel", "a dialog opened: prompt \"Name?\", answered with OK", "a dialog opened: alert \"done\""]);
    }
}
