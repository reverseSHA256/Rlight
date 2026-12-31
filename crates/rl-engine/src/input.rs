//! Input on pages with child frames: finds the frame that a point, a node number, the keyboard or the wheel belongs to,
//! and takes care of what the frames around it notice: pointer, focus and scrolling.
use crate::{Outcome, frames, page::{Frame, PageInner}};
use anyhow::{Result, anyhow};
use rl_dom::NodeId;
use serde_json::{Value, json};
use std::{cell::Cell, rc::Rc};

/// Content box of an iframe in the window of its parent. The child window gets this size.
fn sized(c: &Rc<Frame>, v: &Value) -> [f64; 4] { let b = [0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(0.0)); c.fit(b[2], b[3]); b }
/// Where the window of `f` starts in the window of the page. `show` scrolls the iframes around it into view.
pub async fn place(f: &Rc<Frame>, show: bool) -> Result<(f64, f64)> {
    let (mut up, mut c) = (vec![], f.clone()); while let Some((p, n)) = c.holder() { up.push((p.clone(), n, c)); c = p }
    let mut at = (0.0, 0.0);
    for (p, n, c) in up.into_iter().rev() { p.load_sheets().await; let b = sized(&c, &p.ask("frameBox", &json!([n, show]))?); at.0 += b[0]; at.1 += b[1] }
    Ok(at)
}
/// The pointer went to a point of a child frame: the frames around it have it over their iframes, so the next turn of the wheel finds it.
fn enter(f: &Rc<Frame>, mut at: [f64; 2]) -> Result<()> { let mut c = f.clone(); while let Some((q, n)) = c.holder() { let b = q.ask("frameBox", &json!([n, false]))?; for i in 0..2 { at[i] += b[i].as_f64().unwrap_or(0.0) } q.ask("frameOver", &json!([n, at[0], at[1]]))?; c = q } Ok(()) }
type Path = Vec<(Rc<Frame>, NodeId, f64, f64)>;
/// The innermost frame at a point, the point in its window, and the iframes on the way there.
async fn frame_at(root: &Rc<Frame>, mut x: f64, mut y: f64) -> Result<(Rc<Frame>, f64, f64, Path)> {
    let (mut f, mut path) = (root.clone(), vec![]);
    while f.has_children() {
        f.load_sheets().await; let v = f.ask("into", &json!([x, y]))?;
        let Some(n) = v[0].as_u64().map(|n| n as NodeId) else { break }; let Some(c) = f.child(n) else { break };
        let b = sized(&c, &v[1]); let (cx, cy) = (x - b[0], y - b[1]); if cx < 0.0 || cy < 0.0 || cx >= b[2] || cy >= b[3] { break } // on the border
        path.push((f, n, x, y)); (f, x, y) = (c, cx, cy);
    }
    Ok((f, x, y, path))
}
/// The frame that has the keyboard.
pub fn keyboard(mut f: Rc<Frame>) -> Rc<Frame> { loop { let n = f.dom.borrow().focus; let Some(c) = f.child(n) else { return f }; f = c } }
/// Every action of the front ends comes through here.
pub async fn action(p: &Rc<PageInner>, name: &str, mut a: Value) -> Result<Value> {
    let root = p.cur_frame(); let pointed = matches!(name, "mouse" | "nodeAt" | "dragEvent");
    if let Some(id) = a[0].as_u64().filter(|id| !pointed && *id > frames::LOCAL as u64) {
        let (f, n) = frames::locate(&root, id as NodeId).ok_or_else(|| anyhow!("No such element"))?;
        place(&f, true).await?; a[0] = json!(n); frames::focused(&f);
        let mut result = p.action_in(f.clone(), name, a).await?;
        if name == "scrollNode" {
            if let Some(n) = result[2].as_u64() { result[2] = json!(frames::public(&f, n as NodeId)); }
        }
        return Ok(result);
    }
    if !root.has_children() { return p.action_in(root, name, a).await }
    if pointed {
        let i = (name != "nodeAt") as usize; let kind = a[0].as_str().unwrap_or("").to_ascii_lowercase();
        // A button that is down holds the mouse in the frame where it was pressed, also when the pointer leaves it.
        if name == "mouse" && !kind.contains("down") && !kind.contains("wheel") {
            let held = p.grab.borrow().as_ref().and_then(|g| g.upgrade()).filter(|g| g.alive.get()); if kind.contains("up") { *p.grab.borrow_mut() = None }
            if let Some(g) = held { let at = place(&g, false).await?; a[1] = json!(a[1].as_f64().unwrap_or(0.0) - at.0); a[2] = json!(a[2].as_f64().unwrap_or(0.0) - at.1); return p.action_in(g, name, a).await }
        }
        let (f, x, y, path) = frame_at(&root, a[i].as_f64().unwrap_or(0.0), a[i + 1].as_f64().unwrap_or(0.0)).await?;
        a[i] = json!(x); a[i + 1] = json!(y);
        if name == "nodeAt" { let r = p.action_in(f.clone(), name, a).await?; return Ok(match r.as_u64() { Some(n) => json!(frames::public(&f, n as NodeId)), None => r }) }
        let mut old = frames::pointer(&root, &f);
        while let Some(o) = old { if Rc::ptr_eq(&o, &f) || path.iter().any(|s| Rc::ptr_eq(&s.0, &o)) { break } if o.alive.get() { o.ask("leave", &json!([]))?; } old = o.holder().map(|h| h.0) }
        for (q, n, x, y) in &path { q.ask("frameOver", &json!([n, x, y]))?; }
        if a[0].as_str().is_some_and(|k| k.contains("down") || k.contains("Pressed")) { frames::focused(&f); *p.grab.borrow_mut() = Some(Rc::downgrade(&f)) }
        return p.action_in(f, name, a).await;
    }
    let f = if matches!(name, "keyEvent" | "type" | "press") && !a[0].is_u64() { keyboard(root) } else { root };
    p.action_in(f, name, a).await
}
fn pair(v: &Value) -> [f64; 2] { [0, 1].map(|i| v[i].as_f64().unwrap_or(0.0)) }
/// "40 px right and 600 px down"
fn way(d: [f64; 2]) -> String {
    let l: Vec<String> = [(d[0], "right", "left"), (d[1], "down", "up")].iter().filter(|x| x.0.abs() >= 0.5).map(|x| format!("{} px {}", x.0.abs().round(), if x.0 > 0.0 { x.1 } else { x.2 })).collect(); if l.is_empty() { "0 px".into() } else { l.join(" and ") }
}
/// Turns the wheel over the box that holds the node, or over what is under the pointer; what a frame cannot scroll goes to the one
/// around it. Says which box moved and how far.
pub async fn scroll(p: &Rc<PageInner>, node: Option<NodeId>, dx: f64, dy: f64) -> Result<Outcome> {
    let (mut f, mut quiet, mut to) = (p.cur_frame(), false, Value::Null);
    if let Some(id) = node { let (c, n) = frames::locate(&f, id).ok_or_else(|| anyhow!("No such element"))?; if c.holder().is_some() { place(&c, true).await?; c.load_sheets().await; let v = c.ask("spot", &json!([n]))?; if !v.is_null() { enter(&c, pair(&v))? } } (f, to) = (c, json!(n)) }
    else { loop { let n = f.dom.borrow().hover; let Some(c) = f.child(n) else { break }; f = c } }
    let mut tried: Vec<String> = vec![]; let mut o = Outcome::default();
    loop {
        let r = p.action_in(f.clone(), "scroll", json!([dx, dy, quiet, to])).await?; let up = f.holder();
        let frame = up.as_ref().map(|(q, n)| format!("the frame {}", crate::action_proof::describe(&q.dom.borrow(), *n))); let named = |s: &str| match &frame { Some(f) => s.replacen("the page", f, 1), None => s.to_string() };
        let name = named(r["name"].as_str().unwrap_or("the page")); if o.did.is_empty() { o.did = name.clone() }
        if r["prevented"] == true { p.proof.wait(p).await; o.seen = p.proof.seen().list(); o.did = if o.changed() { format!("turned the wheel over {name}, which handled it itself") } else { format!("tried to scroll {name}: the page handled the wheel itself and did nothing with it") }; o.facts.insert("element".into(), name.into()); return Ok(o) }
        if let Some(n) = r["node"].as_i64() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await; // a scroll listener may move it again
            let (from, max) = (pair(&r["from"]), pair(&r["max"])); let now = pair(&f.ask("position", &json!([n])).unwrap_or(Value::Null)); let d = [now[0] - from[0], now[1] - from[1]];
            for (k, v) in [("element", json!(name)), ("dx", json!(d[0])), ("dy", json!(d[1])), ("at", json!(now)), ("max", json!(max))] { o.facts.insert(k.into(), v); }
            if d[0].abs() < 0.01 && d[1].abs() < 0.01 { o.did = format!("tried to scroll {name}: it moved back at once"); return Ok(o) }
            let (i, axis) = if d[1] != 0.0 { (1, "y") } else { (0, "x") }; o.did = format!("scrolled {name}"); o.seen.push(format!("it moved {}, now at {axis} {} of {}", way(d), now[i].round(), max[i].round())); return Ok(o)
        }
        tried.extend(r["tried"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).map(named)); let Some((q, _)) = up.filter(|_| node.is_none() && r["stop"] != true) else { break }; (f, quiet) = (q, true);
    }
    o.facts.insert("element".into(), o.did.clone().into()); o.facts.insert("why".into(), json!(tried)); o.did = format!("tried to scroll {} by {}: {}", o.did, way([dx, dy]), tried.join(", ")); Ok(o)
}
/// Presses a key and says what came of it. `args` as for the action `press`, without a node: the focus is where it belongs.
pub async fn press(p: &Rc<PageInner>, key: &str, args: Value) -> Result<Outcome> {
    let f = keyboard(p.cur_frame()); let state = || if f.alive.get() { f.ask("keyState", &json!([])).unwrap_or(Value::Null) } else { Value::Null };
    let before = state(); p.proof.begin(p); let r = action(p, "press", args).await; p.proof.stop(p); r?; p.proof.wait(p).await;
    let mut o = Outcome { did: format!("pressed {key}"), ..Default::default() }; o.seen = p.proof.seen().list(); o.facts.insert("key".into(), key.into());
    if !o.seen.iter().any(|s| s.starts_with("the focus")) && state() != before { o.seen.insert(0, "the element with the focus changed".into()) }
    if !o.changed() { o.did += ", but no change was seen in the page or the field, no request, dialog or window" } Ok(o)
}
pub struct Click { pub node: NodeId, pub at: Option<(f64, f64)>, pub button: i32, pub count: u32 }
/// Clicks an element where nothing covers it, or a point. A cover gets a second to go away; then the error names it.
/// `wait`: also give the timers that the click started a moment to show what they do.
pub async fn click(p: &Rc<PageInner>, f: Rc<Frame>, c: Click, wait: bool) -> Result<Outcome> {
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(1); let inner = f.holder().is_some();
    loop {
        let at = if inner { let at = place(&f, c.at.is_none()).await?; frames::focused(&f); at } else { (0.0, 0.0) };
        let (x, y) = c.at.map_or((Value::Null, Value::Null), |(x, y)| (json!(x - at.0), json!(y - at.1)));
        if let Some(p) = c.at.filter(|_| inner) { enter(&f, [p.0 - at.0, p.1 - at.1])? }
        let mut cover = if inner && c.at.is_none() { frame_cover(&f, c.node).await? } else { None }; let mut why = Value::Null;
        if cover.is_none() {
            let r = p.action_in(f.clone(), "click", json!([c.node, x, y, c.button, c.count])).await?; let name = r["name"].as_str().unwrap_or("the page").to_string();
            if r["cover"].is_null() && r["why"].is_null() {
                if wait { p.proof.wait(p).await } let point = [r["x"].as_f64().unwrap_or(0.0) + at.0, r["y"].as_f64().unwrap_or(0.0) + at.1].map(|v| (v * 10.0).round() / 10.0);
                let how = match (c.button, c.count) { (1, _) => " with the middle button", (2, _) => " with the right button", (_, n) if n > 1 => " with a double click", _ => "" }; let mut o = Outcome::default();
                for (k, v) in r["changed"].as_object().into_iter().flatten() { o.seen.push(format!("{k} is now {}", v.as_str().map_or_else(|| v.to_string(), String::from))) } o.seen.extend(p.proof.seen().list());
                o.did = format!("clicked {name} at ({}, {}){how}", point[0], point[1]); if !o.changed() { o.did += ", but nothing changed: the page and the scroll position are as before, no request, dialog, window or timer"; if let Some(f) = p.proof.seen().focused() { o.did += &format!(" (only {f})") } }
                o.facts.insert("element".into(), name.into()); o.facts.insert("at".into(), json!(point)); for (k, n) in [("changed", "changed"), ("to", "through")] { if !r[k].is_null() && r[k] != json!({}) { o.facts.insert(n.into(), r[k].clone()); } }
                return Ok(o)
            }
            why = r["why"].clone(); cover = r["cover"].as_str().map(|s| (name.clone(), format!("{s}{}", if r["modal"] == true { ", an open dialog that blocks the rest of the page" } else { "" }))); if cover.is_none() { cover = Some((name, String::new())) }
        }
        let now = tokio::time::Instant::now(); if now < end { tokio::time::sleep(std::time::Duration::from_millis(100)).await; continue }
        let (name, over) = cover.unwrap_or_default(); return Err(match why.as_str() { Some(w) => anyhow!("{name} cannot be clicked: it {w}"), None => anyhow!("{name} cannot be clicked: it is covered by {over}") })
    }
}
/// Moves the mouse over an element. As for a click, a cover gets a second to go away; then the error names it.
pub async fn hover(p: &Rc<PageInner>, id: NodeId) -> Result<()> {
    let (f, n) = frames::locate(&p.cur_frame(), id).ok_or_else(|| anyhow!("No such element"))?; let inner = f.holder().is_some(); let end = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        if inner { place(&f, true).await?; } let cover = if inner { frame_cover(&f, n).await? } else { None };
        let r = match &cover { Some((name, c)) => json!({ "name": name, "cover": c }), None => p.action_in(f.clone(), "hover", json!([n])).await? };
        if r["cover"].is_null() && r["why"].is_null() { if inner { enter(&f, [&r["x"], &r["y"]].map(|v| v.as_f64().unwrap_or(0.0)))? } return Ok(()) }
        if tokio::time::Instant::now() < end { tokio::time::sleep(std::time::Duration::from_millis(100)).await; continue }
        let name = r["name"].as_str().unwrap_or("the element"); return Err(match r["cover"].as_str() { Some(c) => anyhow!("{name} cannot be hovered: it is covered by {c}{}", if r["modal"] == true { ", an open dialog that blocks the rest of the page" } else { "" }), None => anyhow!("{name} cannot be hovered: it {}", r["why"].as_str().unwrap_or("cannot be reached")) })
    }
}
/// Presses the mouse on an element, moves it to another one or to a point, and lets go: starts a drag of the page's own or one of
/// HTML drag and drop. Counts only what became of the element and of the target: order, parent, position, value, text.
pub async fn drag(p: &Rc<PageInner>, from: NodeId, to: std::result::Result<NodeId, (f64, f64)>) -> Result<Outcome> {
    let root = p.cur_frame(); let find = |id| frames::locate(&root, id).ok_or_else(|| anyhow!("No such element")); let (f, n) = find(from)?;
    let m = match to { Ok(id) => { let (g, m) = find(id)?; if !Rc::ptr_eq(&f, &g) { return Err(anyhow!("cannot drag from one frame into another")) } Some(m) } Err(_) => None };
    let end = tokio::time::Instant::now() + std::time::Duration::from_secs(1); let inner = f.holder().is_some(); let tick = || tokio::time::sleep(std::time::Duration::from_millis(16));
    let (r, at) = loop {
        let at = if inner { place(&f, true).await? } else { (0.0, 0.0) }; let r = p.action_in(f.clone(), "dragFrom", json!([n, m])).await?;
        let cover = if inner { frame_cover(&f, n).await?.map(|c| c.1) } else { None }.or_else(|| r["cover"].as_str().map(String::from)); if cover.is_none() && r["why"].is_null() { break (r, at) }
        if tokio::time::Instant::now() < end { tokio::time::sleep(std::time::Duration::from_millis(100)).await; continue }
        let name = r["name"].as_str().unwrap_or("the element"); return Err(match cover { Some(c) => anyhow!("cannot drag: {name} is covered by {c}{}", if r["modal"] == true { ", an open dialog that blocks the rest of the page" } else { "" }), None => anyhow!("cannot drag: {name} {}", r["why"].as_str().unwrap_or("cannot be reached")) })
    };
    let (x, y) = (r["x"].as_f64().unwrap_or(0.0) + at.0, r["y"].as_f64().unwrap_or(0.0) + at.1); let same = Rc::as_ptr(&f.dom); let (first, flat) = (Cell::new(true), Cell::new(false));
    let mouse = async |kind: &str, x: f64, y: f64| { if first.replace(false) { p.proof.begin(p) } else { p.proof.go_on(p) } let r = action(p, "mouse", json!([kind, x, y, 0, 1])).await; p.proof.stop(p); r };
    action(p, "mouse", json!(["mousemove", x, y, 0, 0])).await?; mouse("mousedown", x, y).await?;
    let moved = async {
        let (tx, ty) = match (m, &to) { (Some(m), _) => { let v = p.action_in(f.clone(), "dragTo", json!([m])).await?; if let Some(w) = v["why"].as_str() { return Err(anyhow!("cannot drag to {}: when the drag had started, it {w}", v["name"].as_str().unwrap_or("the target"))) } flat.set(v[2] == true); let (v, at) = (pair(&v), if inner { place(&f, false).await? } else { (0.0, 0.0) }); (v[0] + at.0, v[1] + at.1) } (_, Err(at)) => *at, _ => (x, y) };
        let (dx, dy) = (tx - x, ty - y); let far = dx.abs().max(dy.abs()); let mut steps = vec![(5.0 / far.max(5.0)).min(1.0)]; steps.extend((1..=8).map(|i| i as f64 / 8.0)); steps.push(1.0);
        for s in steps { tick().await; mouse("mousemove", x + dx * s, y + dy * s).await?; } tick().await; Ok((tx, ty))
    }.await;
    let (tx, ty) = match moved { Ok(at) => at, Err(e) => { let _ = mouse("mouseup", x, y).await; return Err(e) } }; let before = p.proof.seen().requests(); mouse("mouseup", tx, ty).await?;
    let name = r["name"].as_str().unwrap_or("the element"); let goal = r["to"].as_str().map_or_else(|| format!("({}, {})", tx.round(), ty.round()), String::from);
    let mut o = Outcome { did: format!("dragged {name} to {goal}"), ..Default::default() }; for (k, v) in [("element", json!(name)), ("target", json!(goal)), ("from", json!([x.round(), y.round()])), ("to", json!([tx.round(), ty.round()]))] { o.facts.insert(k.into(), v); }
    // The page may finish the move a little later, or take it back
    let end = tokio::time::Instant::now() + std::time::Duration::from_millis(600); let mut last = Value::Null;
    loop {
        if !f.alive.get() || Rc::as_ptr(&p.cur_frame().dom) != same && !inner { break } let ours = p.proof.seen().acted(); let v = f.ask("dragSeen", &json!([r["was"], n, m, ours]))?; let some = v["seen"].as_array().is_some_and(|l| !l.is_empty());
        if some && v == last || tokio::time::Instant::now() >= end { last = if some && (ours || v == last) { v } else { Value::Null }; break } last = v; tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    o.seen = last["seen"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect(); if let Some(m) = last["facts"].as_object() { o.facts.extend(m.clone()) }
    let also = p.proof.seen(); if let Some(u) = also.gone_to() { o.seen.push(format!("the page went to {u}")) }
    // The server may be the only one that learns of the drop. Requests on the way there are no proof.
    if !o.changed() && also.requests() > before { o.seen.push(format!("the drop sent a request: {}", also.last_request())) }
    if !o.changed() { let l: Vec<String> = also.list().into_iter().filter(|s| s != "the page changed").collect(); o.did += ", but nothing moved: its order, its parent, its position and the target are as before"; if flat.get() { o.did += "; the target is empty and has no area on which something can be dropped" } if !l.is_empty() { o.did += &format!(" (seen on the way: {})", l.join(", ")) } }
    Ok(o)
}
/// What covers an element of a child frame in the documents around that frame
async fn frame_cover(f: &Rc<Frame>, n: NodeId) -> Result<Option<(String, String)>> {
    f.load_sheets().await; let v = f.ask("spot", &json!([n]))?; if v.is_null() { return Ok(None) } let [mut x, mut y] = pair(&v); let mut c = f.clone();
    while let Some((q, i)) = c.holder() { let b = q.ask("frameBox", &json!([i, false]))?; x += b[0].as_f64().unwrap_or(0.0); y += b[1].as_f64().unwrap_or(0.0); if let Some(s) = q.ask("coverOf", &json!([i, x, y]))?.as_str() { return Ok(Some((crate::action_proof::describe(&f.dom.borrow(), n), s.into()))) } c = q }
    enter(f, pair(&v))?; Ok(None)
}
/// Border box of a node in the coordinates of the main document.
pub async fn rect(p: &Rc<PageInner>, id: NodeId) -> Result<[f32; 4]> {
    let (f, n) = frames::locate(&p.cur_frame(), id).ok_or_else(|| anyhow!("No node with given id found"))?;
    f.load_sheets().await; let at = if f.holder().is_none() { (0.0, 0.0) } else { place(&f, false).await? };
    let (v, s) = (f.window_rect(n), p.cur_frame().scrolls.borrow().window); Ok([v[0] + at.0 as f32 + s[0], v[1] + at.1 as f32 + s[1], v[2], v[3]])
}
