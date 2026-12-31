//! The `login` tool: finds the form, fills and sends it, and then says success, failed or unknown from what the page shows.
use crate::{page_tools::{on_domain, record}, secrets::replace_any_case, snapshot::{self, clip, squash}, tools::{BrowserHost, Group, Session, find, need, frame_shown}};
use anyhow::{Context as _, Result, bail};
use rl_dom::{Document, NIL, NodeData, NodeId};
use rl_engine::{FieldValue, Page, PageView, Target, WaitUntil};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::{Duration, Instant}};

type Out = Result<Vec<Value>>;

/// (user name field, password field, button) of the login form. A password field that is not shown while one for the user name is
/// belongs to a later step, or only helps password managers. `hidden`: without a user name field to see, it counts all the same.
fn login_parts(view: &PageView, hidden: bool) -> (Option<NodeId>, Option<NodeId>, Option<NodeId>) {
    let (d, mut see) = (&*view.doc, snapshot::Sight::new(view));
    let kind = |n: NodeId| d.attr(n, "type").unwrap_or("text").to_ascii_lowercase();
    let inputs: Vec<NodeId> = d.descendants_deep().filter(|&n| d.tag(n) == "input" && d.attr(n, "disabled").is_none()).collect();
    let looks = |n: &NodeId| kind(*n) == "email" || ["name", "id", "autocomplete"].iter().any(|k| d.attr(*n, k).is_some_and(|v| { let v = v.to_lowercase(); ["user", "email", "login"].iter().any(|w| v.contains(w)) }));
    let is_pw = |n: &NodeId| kind(*n) == "password";
    let mut pw = inputs.iter().position(|n| is_pw(n) && see.shown(*n));
    if pw.is_none() && hidden && !inputs.iter().any(|n| !is_pw(n) && matches!(kind(*n).as_str(), "text" | "email" | "tel") && looks(n) && see.shown(*n)) { pw = inputs.iter().position(is_pw) }
    let form_of = |mut n: NodeId| { while n != NIL && d.tag(n) != "form" { n = d.node(n).parent; } n };
    let texts = |l: &[NodeId]| l.iter().copied().filter(|&n| matches!(kind(n).as_str(), "text" | "email" | "tel")).collect::<Vec<_>>();
    let user = match pw {
        Some(i) => { let f = form_of(inputs[i]); texts(&inputs[..i]).into_iter().rfind(|&n| form_of(n) == f) }
        None => {
            let l: Vec<NodeId> = texts(&inputs).into_iter().filter(looks).collect();
            l.iter().copied().find(|n| see.shown(*n)).or(l.first().copied())
        }
    };
    let form = pw.map(|i| inputs[i]).or(user).map(form_of).filter(|&f| f != NIL);
    let button = form.and_then(|f| d.query(f, "button[type=submit],input[type=submit],button:not([type])").ok().flatten());
    (user, pw.map(|i| inputs[i]), button)
}
type Parts = (Option<NodeId>, Option<NodeId>, Option<NodeId>);
/// `login_parts` of one frame, with the numbers its nodes have in the whole page. 0 = the page itself.
async fn parts_in(p: &Page, frame: u32, hidden: bool) -> Result<Parts> {
    if frame == 0 { return p.with_view(move |v| login_parts(v, hidden)).await }
    let base = p.frames().await?.iter().find(|f| f.id == frame).context("the frame with the login form is gone")?.base;
    let (u, pw, b) = p.with_frame_view(frame, move |v| login_parts(v, hidden)).await?;
    let all = |n: Option<NodeId>| n.map(|n| base | n);
    Ok((all(u), all(pw), all(b)))
}
/// The login form and the frame that holds it. A password field of the page itself comes first, then one in a frame that is shown.
/// A frame of another site gets nothing by itself: anybody who can put a frame into a page could ask for the password.
async fn find_form(p: &Page) -> Result<(u32, Parts)> {
    let main = parts_in(p, 0, true).await?;
    if main.1.is_some() { return Ok((0, main)) }
    let all = p.frames().await?;
    let (mut step, mut foreign) = (None, None);
    for f in all.iter().skip(1) {
        // A frame can go away while the others are read
        let Ok(parts) = parts_in(p, f.id, false).await else { continue };
        if parts.0.is_none() && parts.1.is_none() || !frame_shown(p, &all, f).await { continue }
        let ours = f.origin == all[0].origin || matches!((url::Url::parse(&f.origin), url::Url::parse(&all[0].origin)), (Ok(a), Ok(b)) if rl_net::same_site(&a, &b));
        if !ours { if parts.1.is_some() { foreign.get_or_insert(clip(&f.url, 200)); } continue }
        if parts.1.is_some() { return Ok((f.id, parts)) }
        step.get_or_insert((f.id, parts));
    }
    if main.0.is_some() { return Ok((0, main)) }
    if let Some(x) = step { return Ok(x) }
    if let Some(u) = foreign { bail!("the login form is in a frame of another site, {u}. Nothing was filled in. When this site may have the password, use the refs of browser_snapshot with fill and click") }
    Ok((0, main))
}
pub async fn login(h: &BrowserHost, g: &Group, s: &Session, a: &Value) -> Out {
    let (p, before) = (&s.page, s.log(|l| l.nav));
    let end = Instant::now() + h.opts.timeout * 2 - h.opts.timeout.min(Duration::from_secs(2)) / 2;
    let ((user, hide_user), (pass, _)) = (h.given(need(a, "username")?)?, h.given(need(a, "password")?)?);
    let given = async |k: &str| -> Result<Option<NodeId>> { Ok(match a[k].as_str() { Some(c) => Some(find(p, c).await?), None => None }) };
    // Every action becomes a step with the text as it was given: names, not values.
    let steps: Mutex<Vec<(&str, Value)>> = Default::default();
    let step = async |op: &'static str, n: NodeId, k: &str, v: &Value| -> Result<()> {
        let at = crate::recording::at(p, n).await;
        let mut x = at.clone().unwrap_or(Value::Null);
        if !k.is_empty() && at.is_some() { x[k] = v.clone(); }
        steps.lock().unwrap().push(if at.is_some() { (op, x) } else { ("note", "not recorded: a login field inside a shadow tree".into()) });
        Ok(())
    };
    let send = async |b: Option<NodeId>, field: NodeId| match b {
        Some(b) => { step("click", b, "", &Value::Null).await?; p.click(Target::Node(b)).await }
        None => { step("press", field, "key", &"Enter".into()).await?; p.press_key(Some(Target::Node(field)), "Enter").await }
    };
    // Selectors look in the page itself, and fields of two documents are no form
    let named = ["username_selector", "password_selector", "submit_selector"].iter().any(|k| a[*k].is_string());
    let (frame, (u, pw, b)) = if named { (0, parts_in(p, 0, true).await?) } else { find_form(p).await? };
    let u = given("username_selector").await?.or(u);
    let b = given("submit_selector").await?.or(b);
    let pw = given("password_selector").await?.or(pw);
    if u.is_none() { if pw.is_none() { bail!("no login form was found on this page; give username_selector and password_selector") } bail!("no user name field was found; give username_selector") }
    let u = u.context("no user name field was found; give username_selector")?;
    let name = p.with_node(u, |v, n| key(v.doc, n)).await?;
    step("fill", u, "value", &a["username"]).await?;
    let c = p.fill_checked(Target::Node(u), FieldValue::Text(user.clone()), hide_user).await?;
    if !c.changed() && !c.matches() { bail!("the user name was not taken, so the form was not sent: {}", c.seen()) }
    // The password comes on the next page or in the next step
    let (pw, b, only) = match pw {
        Some(pw) => (pw, b, None),
        None => {
            let start = Start::now(g, s, frame, u, &name).await?;
            send(b, u).await?;
            let wait = async {
                if let Some(c) = a["password_selector"].as_str() { let n = p.wait_for_selector(c, h.opts.timeout).await?; return Ok((n, parts_in(p, 0, true).await?.2)) }
                let end = Instant::now() + h.opts.timeout;
                loop {
                    // While one page gives way to the next it cannot be read
                    if let Ok((_, Some(n), b)) = parts_in(p, frame, false).await { return Ok((n, b)) }
                    if Instant::now() >= end { bail!("no password field was found; give password_selector") }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            // An error about the user name ends the wait
            let next = tokio::select! { r = wait => Ok(r.context("no password field came after the user name")?), v = outcome(g, s, &start, end, true) => Err(v?) };
            match next {
                Err(v) => (u, None, Some(v)),
                Ok((pw, b)) => {
                    let css = a["password_selector"].as_str().unwrap_or("input[type=password]");
                    steps.lock().unwrap().push(("waitForSelector", json!({"selector": css, "timeout": h.opts.timeout.as_millis() as u64})));
                    (pw, b, None)
                }
            }
        }
    };
    let v = match only {
        Some(v) => v,
        None => {
            step("fill", pw, "value", &a["password"]).await?;
            let c = p.fill_checked(Target::Node(pw), FieldValue::Text(pass.clone()), true).await?;
            if !c.matches() { bail!("the password was not taken as it is, so the form was not sent: {}", c.seen()) }
            let start = Start::now(g, s, frame, pw, &name).await?;
            send(b, pw).await?;
            outcome(g, s, &start, end, false).await?
        }
    };
    record(g, g.tabs.lock().unwrap().active, steps.into_inner().unwrap());
    let mut out = h.after(s, before, &format!("{}: {}", v.result, v.seen)).await?;
    let mut hidden = vec![(pass, "(password)")]; if hide_user { hidden.push((user, "(user name)")) }
    for t in out.iter_mut() { if let Some(x) = t["text"].as_str() { t["text"] = scrub(x, &hidden).into() } }
    crate::tools::flag(Ok(out), v.result != "success")
}

/// Pages repeat what was sent, also in another case or as part of an address.
fn scrub(s: &str, hidden: &[(String, &str)]) -> String {
    let mut s = s.to_string();
    for (v, name) in hidden.iter().filter(|h| h.0.trim().len() > 2) {
        let mut forms = rl_agent::url_forms(v); forms.extend([v.clone(), squash(v)]); forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
        for f in forms { s = replace_any_case(&s, &f, name); }
    }
    s
}

/// What the page shows about the login. Only things a user can see, except for `exits_all`.
#[derive(Clone, Default, PartialEq, Debug)]
struct Evidence {
    /// a password field, the field the last value went into, the field the user name went into, a field for a one-time code
    password: bool, own: bool, user: bool, code: bool,
    /// texts of elements marked as an error, those of them that are only announced (role=alert), and other texts with the words of an error
    marked: Vec<String>, alerts: Vec<String>, worded: Vec<String>,
    /// text about a second factor
    factor: Vec<String>,
    /// controls to log out: seen, and also those in closed menus
    exits: Vec<String>, exits_all: Vec<String>,
    /// controls to log in, a link to the account, and an address the page wants to go on to
    enters: Vec<String>, account: bool, next: Option<String>,
    text: u64, url: String,
}
const HIDDEN: &str = "Hidden on the page, for example in a closed menu, is";
#[derive(Clone, PartialEq, Debug)]
struct Verdict { result: &'static str, seen: String, /// more waiting would not change it
    sure: bool }

const WRONG: [&str; 45] = ["unsuccessful", "incorrect", "invalid", "wrong", "not match", "n't match", "not correct", "not right", "not valid", "not recogni", "n't recogni", "not found", "n't find", "no account", "not exist", "n't exist", "unknown user", "not know", "failed", "failure", "denied", "try again",
    "too many", "locked", "suspended", "expired", "account is disabled", "account has been disabled", "account is blocked", "account has been blocked", "unable to", "could not", "couldn't", "cannot", "can't", "falsch", "ung\u{fc}ltig", "fehlgeschlagen", "stimmt nicht", "incorrect", "inv\u{e1}lid", "invalide", "erreur", "errat", "onjuist"];
/// The page asks for it now. The other words of FACTOR can also stand in the settings of an account.
const FACTOR_NOW: [&str; 13] = ["enter the code", "enter code", "digit code", "sent a code", "sent you a code", "check your phone", "approve the sign", "approve this sign", "approve sign", "approve the login", "verify your identity", "confirm your identity", "confirm it's you"];
const FACTOR: [&str; 17] = ["two-factor", "two factor", "2-factor", "two-step", "2-step", "2fa", "verification code", "security code", "one-time code", "one-time password", "authenticator", "check your email", "sent you a", "sent a notification", "sent you an", "verify it's you", "passkey"];
const EXIT: [&str; 11] = ["log out", "logout", "log off", "logoff", "sign out", "signout", "abmelden", "cerrar sesi\u{f3}n", "d\u{e9}connexion", "uitloggen", "sair da conta"];
const ENTER: [&str; 12] = ["log in", "login", "sign in", "sign-in", "signin", "anmelden", "einloggen", "iniciar sesi\u{f3}n", "se connecter", "inloggen", "entrar", "accedi"];
const HUMAN: [&str; 6] = ["captcha", "not a robot", "you are human", "you are a human", "just a moment", "checking your browser"];
const GOOD: [&str; 7] = ["success", "welcome", "redirecting", "logged in", "signed in", "signing in", "logging in"];
/// Announced, but no bad news: "Login successful, redirecting"
fn is_good(s: &str) -> bool { any(s, &GOOD) && !any(s, &WRONG) && !any(s, &["not ", "must", "please log", "please sign", "n't "]) }
fn any(s: &str, l: &[&str]) -> bool { let s = s.to_lowercase().replace('\u{2019}', "'"); l.iter().any(|w| s.contains(w)) }

/// What a refusal of a login speaks of
const LOGIN: [&str; 26] = ["password", "passcode", "login", "log in", "logging in", "sign in", "sign-in", "signing in", "credential", "username", "user name", "user id", "unknown user", "this user", "attempts", "access denied", "your details", "these details",
    "passwort", "kennwort", "anmeldung", "benutzername", "contrase\u{f1}a", "mot de passe", "wachtwoord", "senha"];
/// Does a text say that signing in went wrong? "3 failed login attempts since your last visit" speaks of the past, and "If you
/// cannot sign in, call us" of nothing that happened. "Invalid email address" can come from a box for a newsletter.
fn denies(t: &str) -> bool {
    t.to_lowercase().split_inclusive(['.', '!', '?', '\n']).map(str::trim).any(|s| any(s, &WRONG) && !s.starts_with("if ") && !s.contains(" since ")
        && (any(s, &LOGIN) || (s.contains("your account") || s.contains("this account")) && any(s, &["locked", "suspended", "expired", "disabled", "blocked"]) || any(s, &["no account", "account not found", "account does not exist", "account doesn't exist"])))
}

fn is_announced(d: &Document, n: NodeId) -> bool { d.attr(n, "role") == Some("alert") || d.attr(n, "aria-live") == Some("assertive") }
fn is_error_mark(d: &Document, n: NodeId) -> bool {
    let words = |k: &str| d.attr(n, k).unwrap_or("").to_ascii_lowercase();
    format!("{} {}", words("class"), words("id")).split_whitespace().any(|w| ["error", "invalid-feedback", "danger", "failure"].iter().any(|m| w.contains(m)) && !w.contains("no-error"))
}
fn asks_code(d: &Document, n: NodeId, kind: &str) -> bool {
    if matches!(kind, "hidden" | "password" | "submit" | "button" | "checkbox" | "radio") { return false }
    let l = ["autocomplete", "name", "id"].map(|k| d.attr(n, k).unwrap_or("").to_ascii_lowercase()); let v = l.join(" ");
    l.iter().any(|x| matches!(x.as_str(), "code" | "pin" | "token")) || ["one-time-code", "otp", "2fa", "mfa", "twofactor", "two-factor", "two_factor", "verification", "passcode", "authcode", "auth_code", "auth-code", "smscode", "sms_code", "sms-code", "securitycode", "security_code", "security-code"].iter().any(|w| v.contains(w))
}
/// Is this the text of a control that logs out? "How to log out everywhere" and "Newsletter abmelden" are none, so more than the
/// words themselves is taken only after a sign ("Ann (log out)") or as one of a few endings.
fn logs_out(t: &str) -> bool {
    let t = t.to_lowercase(); let t = t.trim_matches(|c: char| !c.is_alphanumeric());
    EXIT.iter().any(|w| match (t.strip_prefix(w), t.strip_suffix(w)) {
        (Some(""), _) => true,
        (Some(rest), _) if ["(", ":", ",", "|", "\u{b7}", "- ", "\u{2013}", "now", "of ", "from ", "all ", "everywhere"].iter().any(|s| rest.trim_start().starts_with(s)) && !rest.contains('?') => true,
        (_, Some(rest)) => rest.trim_end() == "click here to" || rest.trim_end().ends_with(['(', ':', ',', '|', '\u{b7}', '-', '\u{2013}', '/']),
        _ => false,
    })
}
/// Does the address log out? The last part of the path says so, or a value such as `?action=logout`. A page of help about it does not.
fn exit_address(to: &str) -> bool {
    const PATHS: [&str; 8] = ["logout", "log-out", "log_out", "logoff", "signout", "sign-out", "sign_out", "signoff"];
    let to = to.split('#').next().unwrap_or(""); let (path, query) = to.split_once('?').unwrap_or((to, ""));
    let mut parts = path.trim_end_matches('/').rsplit('/'); let last = parts.next().unwrap_or(""); let is = |s: &str| PATHS.contains(&s);
    (is(last.split('.').next().unwrap_or("")) || query.split('&').any(|p| is(p.rsplit('=').next().unwrap_or("")))) && !parts.any(|p| ["help", "support", "faq", "docs", "article", "articles", "blog", "wiki", "hc"].contains(&p))
}
/// Is this the text of a control that leads to the login?
fn leads_in(t: &str) -> bool { let t = t.to_lowercase(); let t = ["back to ", "return to ", "go to "].iter().find_map(|p| t.strip_prefix(p)).unwrap_or(&t); ENTER.contains(&t) }
/// Name and id of a field, to know it again on the next page.
type Key = (String, String);
fn key(d: &Document, n: NodeId) -> Key { let k = |k: &str| d.attr(n, k).unwrap_or("").to_string(); (k("name"), k("id")) }
/// `own`: the field that got the last value; it may show the password as plain text. `user`: the one of the user name.
fn evidence(view: &PageView, own: &Key, user: &Key) -> Evidence {
    use std::hash::{Hash, Hasher};
    let (d, mut e, mut h) = (&*view.doc, Evidence { url: view.url.clone(), ..Default::default() }, std::hash::DefaultHasher::new());
    let mut see = snapshot::Sight::new(view);
    let push = |l: &mut Vec<String>, t: String| if !t.is_empty() && l.len() < 50 && !l.iter().any(|x| x.contains(&t)) { l.push(t) };
    let mut digits = 0;
    for n in d.descendants_deep() {
        if let NodeData::Text(t) = &d.node(n).data {
            t.hash(&mut h);
            if t.len() < 4 || t.len() > 2000 || ![&WRONG[..], &FACTOR, &FACTOR_NOW, &HUMAN].iter().any(|l| any(t, l)) { continue }
            let up = d.node(n).parent;
            // Links and buttons offer something ("can't sign in?"), they do not report
            if up == NIL || !d.is_element(up) || std::iter::successors(Some(up), |&x| Some(d.node(x).parent).filter(|&x| x != NIL)).any(|x| matches!(d.tag(x), "a" | "button" | "option" | "label" | "script" | "style")) || !see.shown(up) { continue }
            let all = clip(&see.text(up), 300);
            if any(&all, &FACTOR) || any(&all, &FACTOR_NOW) { push(&mut e.factor, all.clone()) }
            push(&mut e.worded, all); continue
        }
        if !d.is_element(n) { continue }
        let tag = d.tag(n);
        if tag == "input" {
            d.attr(n, "value").hash(&mut h);
            let kind = d.attr(n, "type").unwrap_or("text").to_ascii_lowercase();
            let is = |k: &Key| !(k.0.is_empty() && k.1.is_empty()) && key(d, n) == *k;
            let (mine, name, code, digit) = (is(own), is(user), asks_code(d, n, &kind), d.attr(n, "maxlength") == Some("1"));
            if (kind == "password" || mine || name || code || digit) && see.shown(n) { e.password |= kind == "password"; e.own |= mine; e.user |= name; e.code |= code && !mine; digits += digit as u32; }
        }
        if matches!(tag, "a" | "button" | "input") || d.attr(n, "role").is_some_and(|r| matches!(r, "button" | "menuitem" | "link")) {
            let t = if tag == "input" { if matches!(d.attr(n, "type"), Some("submit" | "button")) { d.attr(n, "value").unwrap_or("").into() } else { String::new() } } else { squash(&d.text_content(n)) };
            let to = if tag == "a" { d.attr(n, "href").unwrap_or("").to_ascii_lowercase() } else { String::new() };
            if logs_out(&t) || exit_address(&to) && !any(&t, &EXIT) {
                let t = if t.is_empty() { "a link to log out".into() } else { format!("\"{}\"", clip(&t, 60)) };
                if see.found(n) { push(&mut e.exits, t.clone()) }
                push(&mut e.exits_all, t);
            } else if (leads_in(&t) || matches!(to.split(['?', '#']).next().and_then(|p| p.rsplit('/').next()), Some("login" | "signin" | "sign-in" | "log-in"))) && see.shown(n) {
                push(&mut e.enters, if t.is_empty() { "a link to the login".into() } else { format!("\"{}\"", clip(&t, 60)) });
            } else if t.eq_ignore_ascii_case("my account") && see.found(n) { e.account = true }
        }
        if tag == "meta" && d.attr(n, "http-equiv").is_some_and(|v| v.eq_ignore_ascii_case("refresh")) && let Some(i) = d.attr(n, "content").and_then(|c| c.to_ascii_lowercase().find("url=").map(|i| c[i + 4..].trim_matches(['\'', '"', ' ']).to_string())) { e.next = Some(clip(&i, 200)) }
        if d.attr(n, "aria-invalid") == Some("true") && see.shown(n) {
            let said: Vec<String> = ["aria-errormessage", "aria-describedby"].iter().flat_map(|k| d.attr(n, k).unwrap_or("").split_whitespace()).filter_map(|i| d.query(snapshot::top(d, n), &format!("[id=\"{}\"]", i.replace(['"', '\\'], ""))).ok().flatten()).filter_map(|x| if see.shown(x) { Some(see.text(x)) } else { None }).filter(|t| !t.is_empty()).collect();
            push(&mut e.marked, if said.is_empty() { format!("the field {} is marked as wrong", d.attr(n, "name").or(d.attr(n, "id")).unwrap_or("")) } else { clip(&said.join(" "), 300) });
        }
        // A mark around whole fields says which one is wrong, not why
        let error = is_error_mark(d, n);
        if (error || is_announced(d, n)) && !matches!(tag, "body" | "html" | "form" | "input" | "select" | "textarea") && see.shown(n) && d.query(n, "input:not([type=hidden]),form").ok().flatten().is_none() {
            let t = clip(&see.text(n), 300);
            if !is_good(&t) { if !error { push(&mut e.alerts, t.clone()) } push(&mut e.marked, t) }
        }
    }
    e.code |= digits > 3; // one box for each digit
    e.text = h.finish(); e
}

/// `evidence` of the page, and of the frame that held the form while it is shown. The answer can come in either of them.
async fn evidence_in(p: &Page, frame: u32, own: Key, user: Key) -> Result<Evidence> {
    if frame == 0 { return p.with_view(move |v| evidence(v, &own, &user)).await }
    let mut e = p.with_view(|v| evidence(v, &Key::default(), &Key::default())).await?;
    let all = p.frames().await?;
    let Some(f) = all.iter().find(|f| f.id == frame) else { return Ok(e) };
    if !frame_shown(p, &all, f).await { return Ok(e) }
    let x = p.with_frame_view(frame, move |v| evidence(v, &own, &user)).await?;
    e.password |= x.password; e.own |= x.own; e.user |= x.user; e.code |= x.code; e.account |= x.account;
    for (l, m) in [(&mut e.marked, x.marked), (&mut e.alerts, x.alerts), (&mut e.worded, x.worded), (&mut e.factor, x.factor), (&mut e.exits, x.exits), (&mut e.exits_all, x.exits_all), (&mut e.enters, x.enters)] { l.extend(m) }
    e.next = e.next.or(x.next); e.text = e.text.rotate_left(1) ^ x.text; e.url = format!("{} {}", e.url, x.url);
    Ok(e)
}

/// The state right before the form is sent.
struct Start { /// that holds the form; 0 = the page itself
    frame: u32, e: Evidence, cookies: HashMap<(String, String), String>, nav: u64, last: u64, dialogs: usize, own: Key, user: Key, at: Instant }
impl Start {
    /// `field` got the last value, and `user` is the key of the field for the user name.
    async fn now(g: &Group, s: &Session, frame: u32, field: NodeId, user: &Key) -> Result<Start> {
        let user = user.clone();
        let own = s.page.with_node(field, |v, n| key(v.doc, n)).await?;
        let e = evidence_in(&s.page, frame, own.clone(), user.clone()).await?;
        let (nav, last, dialogs) = s.log(|l| (l.nav, l.last_request(), l.dialogs().len()));
        Ok(Start { frame, e, cookies: cookies(g, "").into_iter().collect(), nav, last, dialogs, own, user, at: Instant::now() })
    }
}
/// All cookies of one host, or of every host.
fn cookies(g: &Group, host: &str) -> Vec<((String, String), String)> { g.ctx.cookies().into_iter().filter(|c| host.is_empty() || on_domain(&c.domain, host)).map(|c| ((c.name, c.domain), c.value)).collect() }
/// New or changed cookies that look like a login.
fn new_cookies(g: &Group, start: &Start, url: &str) -> Vec<String> {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let likely = |n: &str| { let n = n.to_ascii_lowercase(); ["sess", "sid", "auth", "token", "jwt", "login", "user", "remember"].iter().any(|w| n.contains(w)) && !["csrf", "xsrf"].iter().any(|w| n.contains(w)) };
    let mut l: Vec<String> = cookies(g, &host).into_iter().filter(|(k, v)| likely(&k.0) && !v.is_empty() && start.cookies.get(k) != Some(v)).map(|(k, _)| k.0).collect();
    l.sort(); l.dedup(); l
}
/// What the network and dialogs said since the form was sent.
#[derive(Default)]
struct Net { left: bool, any: bool, status: Option<u16>, dialogs: Vec<String> }

/// Decides from evidence only. `first`: only the user name was sent so far.
fn judge(e: &Evidence, start: &Start, net: &Net, cookies: &[String], first: bool) -> Verdict {
    let b = &start.e;
    let moved = net.left || e.url != b.url;
    let status = net.status.filter(|s| *s >= 400);
    let refused = matches!(status, Some(401 | 403));
    // An old notice of the page is no answer. After a new page or a refusal it can be the same error again, when it reads like one.
    let mut errors: Vec<&String> = net.dialogs.iter().filter(|t| any(t, &WRONG)).chain(e.marked.iter().filter(|t| !b.marked.contains(t) || (net.left || refused) && any(t, &WRONG))).collect();
    let fresh = |t: &&String| any(t, &WRONG) && !b.worded.contains(t);
    if errors.is_empty() { errors = e.worded.iter().filter(fresh).collect() }
    let said = errors.iter().take(3).map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
    let code = status.map(|s| format!("the server answered {s}"));
    let with = |a: String| match &code { Some(c) => format!("{a}; {c}"), None => a };
    let v = |result, seen: String, sure| Verdict { result, seen, sure };
    let factor = e.factor.iter().find(|t| !b.factor.contains(t));
    let form = e.password || e.own;
    let human = e.worded.iter().find(|t| any(t, &HUMAN) && !b.worded.contains(t));
    // "Checking your details" is announced too: without the words or the mark of an error the page gets time to go on
    let sure = refused || errors.iter().any(|t| any(t, &WRONG) || !e.alerts.contains(t));
    if first {
        return if form && !errors.is_empty() { v("failed", with(format!("the page shows {said} after the user name was sent")), sure) }
            else if form && refused { v("failed", with("the user name was refused, without an error text".into()), true) } else { v("unknown", String::new(), false) };
    }
    if e.code && !b.code { return v("unknown", "the page asks for a second factor (a field for a code)".into(), true) }
    if let Some(f) = factor.filter(|f| any(f, &FACTOR_NOW)) { return v("unknown", format!("the page asks for a second factor: \"{f}\""), true) }
    let exit = e.exits.iter().find(|t| !b.exits.contains(t));
    let cookie = cookies.iter().take(3).map(|c| format!("new cookie \"{}\"", clip(c, 60))).collect::<Vec<_>>().join(", ");
    // Some sites show the way out to everybody. A page that has it and refuses the login as well proves neither.
    let denied = net.dialogs.iter().chain(e.marked.iter().filter(|t| net.left || !b.marked.contains(t))).chain(e.worded.iter().filter(|t| !b.worded.contains(t))).find(|t| denies(t));
    if let (Some(x), Some(t), false) = (exit, denied, form || refused) { return v("unknown", with(format!("the page now has {x}, but it also shows \"{t}\"")), true) }
    if let (Some(x), Some(_), false) = (exit, status, form && !errors.is_empty() || refused) { return v("unknown", with(format!("the page now has {x}")), true) }
    if let Some(x) = exit && !(form && !errors.is_empty()) && !refused {
        let mut l = vec![format!("the page now has {x}")]; if !form { l.push("the password field is gone".into()) } if !cookie.is_empty() { l.push(cookie) }
        return v("success", l.join(", "), true);
    }
    if form {
        if !errors.is_empty() { return v("failed", with(format!("the login form is still there and the page shows {said}")), sure) }
        if refused { return v("failed", with("the login form is still there, without an error text".into()), true) }
        if let Some(f) = factor { return v("unknown", format!("the page speaks of a second factor: \"{f}\""), true) }
        if let Some(t) = human { return v("unknown", format!("the page wants a check that a human is there: \"{t}\""), true) }
        if let Some(t) = net.dialogs.last() { return v("unknown", with(format!("the password field is still there, and a dialog said \"{}\"", clip(t, 300))), false) }
        if !moved && !net.any && e == b && cookies.is_empty() { return v("unknown", "no_effect: nothing in the page changed after the form was sent, and nothing went to the server".into(), false) }
        let old = b.marked.iter().find(|t| any(t, &WRONG) && e.marked.contains(t));
        return v("unknown", with(match old { Some(t) => format!("the password field is still there, and the page shows \"{t}\" as before"), None => "the password field is still there, without an error text".into() }), false);
    }
    if refused { return v("failed", with(if said.is_empty() { "the password field is gone".into() } else { format!("the page shows {said}") }), true) }
    if status.is_some() { return v("unknown", with(format!("the password field is gone{}", if said.is_empty() { String::new() } else { format!(" and the page shows {said}") })), true) }
    if let Some(f) = factor { return v("unknown", format!("the page speaks of a second factor: \"{f}\""), true) }
    if let Some(t) = human { return v("unknown", format!("the password field is gone, but the page wants a check that a human is there: \"{t}\""), true) }
    // Without the form such words can be about anything, unless they are marked as an error or speak of the login
    if errors.iter().any(|t| any(t, &WRONG)) {
        if !cookie.is_empty() { return v("unknown", format!("the password field is gone and the page shows {said}, but there is a {cookie}"), true) }
        let clear = errors.iter().any(|t| any(t, &WRONG) && !any(t, &[" since your last"]) && (e.marked.contains(t) || any(t, &["password", "login", "log in", "sign in", "sign-in", "credential", "username", "user name"])));
        return if clear { v("failed", format!("the page shows {said}"), true) } else { v("unknown", format!("the password field is gone and the page shows {said}"), true) };
    }
    // Only a sign that nobody is logged in can speak against it now, and a marked text can be bad news in any language
    let against = if !errors.is_empty() { Some(format!("shows {said}")) } else if e.user { Some("asks for the user name again".into()) } else if let Some(t) = e.enters.first() { Some(format!("offers to log in: {t}")) }
        else { e.next.as_ref().map(|u| format!("wants to go on to {u}")) };
    if let Some(x) = against { let c = if cookie.is_empty() { String::new() } else { format!(", but there is a {cookie}") }; return v("unknown", format!("the password field is gone, and the page {x}{c}"), false) }
    let account = e.account && !b.account;
    let mut l = vec!["the password field is gone".to_string()]; if moved { l.push("the page left the login form".into()) } if account { l.push("the page now has \"My account\"".into()) } if !cookie.is_empty() { l.push(cookie) }
    if account { return v("success", l.join(", "), false) }
    // A new page and a new session are no proof: many servers give both to everybody who sends the form, and the error can be in any language
    // Nor is what a user cannot see: a closed menu may be closed because nobody is logged in
    let menu = e.exits_all.iter().find(|t| !b.exits_all.contains(t)).map(|t| format!(". {HIDDEN} {t}")).unwrap_or_default();
    v("unknown", format!("{}, but there is no sign of a login on the page, such as a way to log out or a link to the account{menu}", l.join(", ")), false)
}

/// Looks again and again until the answer is certain, the page is at rest, or the time is over. With `first` it only returns for an error.
async fn outcome(g: &Group, s: &Session, start: &Start, end: Instant, first: bool) -> Result<Verdict> {
    let (mut last, mut same, mut since): (Option<Verdict>, u32, Instant) = (None, 0, Instant::now());
    loop {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let rest = s.page.wait_state(WaitUntil::Settled, Duration::from_millis(100)).await.unwrap_or(false);
        if s.log(|l| l.closed()) { bail!("the page was closed after the form was sent") }
        let (left, loading, (any, open, sending, status), dialogs) = s.log(|l| (l.nav > start.nav, l.nav > start.nav && l.busy(), l.answers(start.last, l.nav > start.nav), l.dialogs().split_off(start.dialogs.min(l.dialogs().len()))));
        let (own, user) = (start.own.clone(), start.user.clone());
        // While one page gives way to the next it cannot be read
        let Ok(e) = evidence_in(&s.page, start.frame, own, user).await else { if Instant::now() >= end { bail!("the page could not be read after the form was sent") } continue };
        let v = judge(&e, start, &Net { left, any, status, dialogs }, &new_cookies(g, start, &e.url), first);
        if last.as_ref() == Some(&v) && !loading { same += 1 } else { same = 0; since = Instant::now() }
        // The answer to what was sent is waited for. Other requests may never end: many pages always have one open to hear of news.
        let (now, waited) = (Instant::now(), start.at.elapsed());
        // A new error that has been there for 4 seconds is the answer, also when a request that sent data never ends
        let told = v.result == "failed" && v.sure && since.elapsed() >= Duration::from_secs(4);
        let quiet = !loading && (v.result != "failed" && v.sure || (!sending || told) && (!open || waited >= Duration::from_secs(if v.sure { 2 } else { 8 })));
        let done = if v.sure { quiet && same >= 2 } else if v.result == "success" { !loading && (left || !sending) && since.elapsed() >= Duration::from_millis(300) && (rest || waited >= Duration::from_secs(5)) }
            // with a way out in a closed menu the page is drawn: longer waiting would not open it
            else { quiet && since.elapsed() >= Duration::from_secs(1) && (rest || waited >= Duration::from_secs(if v.seen.contains(HIDDEN) { 2 } else { 5 })) };
        if done && !(first && v.result != "failed") { return Ok(v) }
        if now >= end { return Ok(if v.sure { v } else { Verdict { seen: format!("{}; the page was not at rest when the time was over", if v.seen.is_empty() { "no answer came" } else { &v.seen }), result: "unknown", sure: false } }) }
        last = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn start() -> Start { Start { frame: 0, e: Evidence { password: true, own: true, marked: vec!["Old notice".into()], url: "a".into(), ..Default::default() }, cookies: HashMap::new(), nav: 0, last: 0, dialogs: 0, own: Default::default(), user: Default::default(), at: Instant::now() } }
    fn is(e: Evidence, net: Net, cookies: &[&str]) -> &'static str { judge(&e, &start(), &net, &cookies.iter().map(|c| c.to_string()).collect::<Vec<_>>(), false).result }
    #[test]
    fn only_evidence_decides() {
        let form = || start().e; let gone = || Evidence { url: "b".into(), ..Default::default() };
        assert!(judge(&form(), &start(), &Net::default(), &[], false).seen.starts_with("no_effect:"));
        assert_eq!(is(form(), Net { left: true, any: true, status: Some(200), ..Default::default() }, &["sid"]), "unknown"); // a cookie alone is no login
        assert_eq!(is(form(), Net { any: true, status: Some(401), ..Default::default() }, &[]), "failed");
        assert_eq!(is(gone(), Net { left: true, any: true, status: Some(200), ..Default::default() }, &[]), "unknown");
        assert_eq!(is(gone(), Net { left: true, any: true, status: Some(200), ..Default::default() }, &["sid"]), "unknown"); // a failed login can give both
        assert_eq!(is(Evidence { account: true, ..gone() }, Net { left: true, ..Default::default() }, &[]), "success");
        assert_eq!(is(gone(), Net { left: true, any: true, status: Some(503), ..Default::default() }, &["sid"]), "unknown");
        let out = || vec!["\"Log out\"".to_string()];
        assert_eq!(is(Evidence { exits: out(), ..gone() }, Net { left: true, any: true, status: Some(500), ..Default::default() }, &["sid"]), "unknown");
        assert_eq!(is(Evidence { exits: out(), ..gone() }, Net { left: true, any: true, status: Some(200), ..Default::default() }, &["sid"]), "success");
        assert_eq!(is(Evidence { marked: vec!["Wrong password".into()], ..gone() }, Net { left: true, ..Default::default() }, &[]), "failed");
        assert_eq!(is(Evidence { code: true, exits: vec!["\"Log out\"".into()], ..gone() }, Net { left: true, ..Default::default() }, &["sid"]), "unknown");
        assert_eq!(is(Evidence { exits: vec!["\"Log out\"".into()], ..form() }, Net::default(), &[]), "success"); // an account page with a form to change the password
    }
    #[test]
    fn a_way_out_is_named_as_one() {
        for t in ["Log out", "LOGOUT", "\u{2192} Sign out", "Log out (Ann)", "Ann (log out)", "Hi Ann | Log out", "Abmelden", "Log out of all devices", "Click here to log out"] { assert!(logs_out(t), "{t}"); }
        for t in ["How to log out everywhere", "Log out problems", "Can't log out?", "Newsletter abmelden", "Wie kann ich mich abmelden", "Why did you log out?", "Logout successful", ""] { assert!(!logs_out(t), "{t}"); }
        for t in ["/logout", "/users/sign_out", "https://a.b/logout.php?x=1", "/wp-login.php?action=logout&_wpnonce=1", "/auth/logout/"] { assert!(exit_address(t), "{t}"); }
        for t in ["/help/logout", "/how-to-logout", "/logout-help", "/", "", "/login"] { assert!(!exit_address(t), "{t}"); }
    }
    #[test]
    fn a_refusal_is_about_the_login() {
        for t in ["Login failed: wrong password.", "Sorry. The password is incorrect", "Your account is locked", "Your account has been blocked", "Access denied", "Too many attempts, try again later", "No account with this address", "Anmeldung fehlgeschlagen", "Login failed. If you need help, call us"] { assert!(denies(t), "{t}"); }
        for t in ["3 failed login attempts since your last visit", "Invalid email address", "If you cannot sign in, call us", "Your bank account could not be reached", "Your payment failed", "Password changed", ""] { assert!(!denies(t), "{t}"); }
        let e = |marked: &[&str], worded: &[&str]| Evidence { exits: vec!["\"Log out\"".into()], marked: marked.iter().map(|t| t.to_string()).collect(), worded: worded.iter().map(|t| t.to_string()).collect(), url: "b".into(), ..Default::default() };
        let net = || Net { left: true, any: true, status: Some(200), ..Default::default() };
        assert_eq!(is(e(&["Invalid email address"], &[]), net(), &["sid"]), "success");
        assert_eq!(is(e(&["Invalid email address"], &["Login failed"]), net(), &["sid"]), "unknown");
    }
    #[test]
    fn what_was_sent_is_scrubbed() {
        assert_eq!(scrub("No A&B c, /?p=a%26b+c and a&b C", &[("a&b c".into(), "(password)")]), "No (password), /?p=(password) and (password)");
        assert_eq!(scrub("\u{130}stanbul ABC", &[("abc".into(), "x")]), "\u{130}stanbul x");
    }
}
