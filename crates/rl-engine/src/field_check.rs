//! Typing, filling, choosing and ticking with proof: the fields are read again afterwards, and the answer says what they hold.
//! The page side is `checked` in 30-automation.js. Passwords and secrets come out as a length only.
use crate::{frames, page::{Frame, PageInner}};
use anyhow::{Result, anyhow};
use rl_dom::NodeId;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{rc::Rc, time::{Duration, Instant}};

/// What to put into a field.
#[derive(Clone, Debug)]
pub enum FieldValue { Text(String), /// options of a select, by value or label
    Choose(Vec<String>), /// a checkbox or radio button
    Tick(bool) }
#[derive(Clone, Debug, Default, Deserialize)]
struct Part { field: String, changed: bool, matches: bool, /// a field for digits that put separators between them
    spaced: bool, gone: bool, /// it held the text until Enter was pressed
    sent: bool, tick: bool, /// contenteditable
    rich: bool, value: Option<String>, want: Option<String>, length: usize, wanted: usize, typed: usize, /// maxlength, when the field is full
    max: Option<usize> }
/// What was seen after the keys were sent.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct FieldCheck { no: u64, parts: Vec<Part>, /// characters that no field got, and the element that had the focus
    lost: usize, nobody: String, /// element outside the fields where the text turned up, and that text, empty when it is secret
    elsewhere: Option<(String, String)>, /// element that has the focus now, when it is another one
    moved: Option<String>, /// something in the page changed meanwhile
    stirred: bool, /// the page was left
    #[serde(skip)] left: bool }

fn quoted(s: &str) -> String {
    let n = s.chars().count(); let cut: String = s.chars().take(200).collect(); let q = Value::from(cut).to_string();
    if n > 200 { format!("{q}... ({n} characters)") } else { q }
}
impl Part {
    fn seen(&self, left: bool) -> String {
        let (f, n) = (&self.field, self.length); let held = if left { "held" } else { "holds" };
        let gone = if self.gone && !left { ", and was then taken out of the page" } else { "" };
        let full = self.max.map(|m| format!(" (its maxlength is {m})")).unwrap_or_default();
        if self.sent { return format!("{f} held the text until Enter was pressed, and now {held} {}{gone}", self.value.as_deref().map_or(format!("{n} characters"), quoted)) }
        let Some(v) = &self.value else {
            return if !self.changed { if self.matches { format!("{f} already {held} this text ({n} characters)") } else { format!("typed {} characters, but {f} did not change ({n} characters){full}", self.typed.max(self.wanted)) } }
                else if self.matches || self.rich { format!("{f} now {held} the text ({n} characters){gone}") } else if n == self.wanted { format!("{f} changed, but {held} another text of the same length ({n} characters){gone}") } else { format!("{f} changed, but {held} {n} characters instead of {}{full}{gone}", self.wanted) }
        };
        if self.tick { return format!("{f} is {} {v}", match (self.changed, self.matches) { (true, _) => "now", (_, true) => "already", _ => "still" }) }
        let (v, w) = (quoted(v), quoted(self.want.as_deref().unwrap_or("")));
        if !self.changed { return if self.matches { format!("{f} already {held} {v}") } else if self.typed > 0 { format!("typed {} characters, but {f} still {held} {v}{full}", self.typed) } else { format!("{f} still {held} {v}, not {w}{full}") } }
        if self.spaced { format!("{f} now {held} {v}, the digits of {w} with separators{gone}") } else if self.matches { format!("{f} now {held} {v}{gone}") } else if self.rich { format!("{f} now {held} {v}; {w} is not in it as it was given{gone}") } else { format!("{f} now {held} {v}, not {w}: the page or the field changed the input{full}{gone}") }
    }
}
impl FieldCheck {
    /// Something changed because of the input: a field, or the place where the page put the text.
    pub fn changed(&self) -> bool { self.parts.iter().any(|p| p.changed) || self.elsewhere.is_some() || self.parts.is_empty() && self.lost == 0 && (self.left || self.moved.is_some()) }
    /// Every field holds what was asked for. Separators that a field for digits added do not count.
    pub fn matches(&self) -> bool { self.lost == 0 && !self.parts.is_empty() && self.parts.iter().all(|p| p.matches) }
    /// Did the text go where it was meant to go? A text that Enter sent away, or that the page put somewhere else, counts.
    pub fn done(&self) -> bool { self.changed() && (self.elsewhere.is_some() || self.lost == 0 && self.parts.iter().all(|p| p.matches || p.sent)) }
    /// "different": something changed, but a field holds another value than asked for.
    pub fn status(&self) -> &'static str { if self.done() { "success" } else if self.changed() { "different" } else { "no_effect" } }
    /// One sentence about what the fields hold now. Text in it may come from the page.
    pub fn seen(&self) -> String {
        let mut l: Vec<String> = self.parts.iter().map(|p| p.seen(self.left)).collect();
        if self.lost > 0 { l.push(format!("no field has the focus: {} {} went to {}", self.lost, if self.lost == 1 { "key" } else { "keys" }, self.nobody)) }
        if let Some(e) = &self.elsewhere { l.push(if e.1.is_empty() { format!("the text is now in {}", e.0) } else { format!("the text {} is now in {}", quoted(&e.1), e.0) }) } else if !self.changed() && self.stirred { l.push("the page changed meanwhile, but the text is not in it".into()) }
        if self.parts.is_empty() && self.lost == 0 { l.push(match &self.moved { _ if self.left => "the page was left".into(), Some(m) => format!("the focus moved to {m}"), None => "there was no text to type".into() }) }
        l.join("; ")
    }
    /// The answer for scripts and the worker.
    pub fn json(&self) -> Value {
        let fields: Vec<Value> = self.parts.iter().map(|p| { let mut v = json!({"field": p.field, "changed": p.changed, "matches": p.matches, "length": p.length}); if let Some(x) = &p.value { v["value"] = x.as_str().into() } v }).collect();
        json!({"status": self.status(), "seen": self.seen(), "matches": self.matches(), "fields": fields})
    }
}

/// The frame an input goes to. The node number becomes the one it has there.
async fn frame_for(p: &Rc<PageInner>, node: &mut Option<NodeId>) -> Result<Rc<Frame>> {
    let root = p.cur_frame();
    let Some(id) = *node else { return Ok(crate::input::keyboard(root)) };
    if id <= frames::LOCAL { return Ok(root) }
    let (f, n) = frames::locate(&root, id).ok_or_else(|| anyhow!("No such element"))?;
    crate::input::place(&f, true).await?; frames::focused(&f); *node = Some(n); Ok(f)
}
/// Gives the page time for what it does right after an input: frameworks and masks use a timer or the next frame.
async fn react(f: &Frame) {
    for _ in 0..3 {
        tokio::task::yield_now().await;
        let Some(due) = f.one_shot_before(Instant::now() + Duration::from_millis(60)) else { return };
        tokio::time::sleep_until((due + Duration::from_millis(1)).into()).await;
    }
    tokio::task::yield_now().await;
}
/// Looks at the fields of an earlier check once more. None when the page is another one by now.
pub fn again(p: &Rc<PageInner>, node: NodeId, c: &FieldCheck) -> Option<FieldCheck> {
    let (f, _) = frames::locate(&p.cur_frame(), node)?;
    let now: FieldCheck = serde_json::from_value(f.ask("checkedAgain", &json!([c.no])).ok()?).ok()?;
    now.parts.iter().map(|p| &p.field).eq(c.parts.iter().map(|p| &p.field)).then_some(now)
}
/// `kind`: type, fill, choose or tick.
pub async fn run(p: &Rc<PageInner>, kind: &str, mut node: Option<NodeId>, value: Value, secret: bool) -> Result<FieldCheck> {
    let f = frame_for(p, &mut node).await?;
    let first: FieldCheck = serde_json::from_value(p.action_in(f.clone(), "checked", json!([node, kind, value, secret])).await?)?;
    react(&f).await;
    if !f.alive.get() { return Ok(FieldCheck { left: true, ..first }) }
    Ok(serde_json::from_value(f.ask("checkedResult", &json!([first.no]))?).unwrap_or(first))
}
