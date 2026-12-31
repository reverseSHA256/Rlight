//! ES modules: graph loading, import maps, dynamic import, import.meta.
use crate::{ops, page::Frame};
use rl_net::Credentials;
use std::rc::Rc;
use url::Url;

pub fn resolve(frame: &Frame, spec: &str, base: &Url) -> Option<Url> {
    let map = frame.import_map.borrow();
    let abs = if spec.starts_with('/') || spec.starts_with("./") || spec.starts_with("../") { base.join(spec).ok() } else { Url::parse(spec).ok() };
    let look = |m: &Vec<(String, String)>| -> Option<Url> {
        let keys = [Some(spec.to_string()), abs.as_ref().map(|u| u.to_string())];
        for k in keys.iter().flatten() { if let Some(x) = m.iter().find(|x| &x.0 == k) { return Url::parse(&x.1).ok() } }
        let mut best: Option<(&String, &String, usize)> = None;
        for (k, v) in m { if k.ends_with('/') { for s in keys.iter().flatten() { if s.starts_with(k.as_str()) && best.is_none_or(|b| k.len() > b.0.len()) { best = Some((k, v, k.len())) } } } }
        best.and_then(|(k, v, _)| keys.iter().flatten().find(|s| s.starts_with(k.as_str())).and_then(|s| Url::parse(&format!("{v}{}", &s[k.len()..])).ok()))
    };
    let mut scopes: Vec<_> = map.scopes.iter().filter(|s| base.as_str().starts_with(&s.0)).collect();
    scopes.sort_by_key(|s| std::cmp::Reverse(s.0.len()));
    for s in scopes { if let Some(u) = look(&s.1) { return Some(u) } }
    look(&map.imports).or(abs)
}
#[derive(Default)]
pub struct ImportMap { pub imports: Vec<(String, String)>, pub scopes: Vec<(String, Vec<(String, String)>)> }
impl ImportMap {
    pub fn parse(text: &str, base: &Url) -> Self {
        let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        let norm = |m: &serde_json::Value| -> Vec<(String, String)> { m.as_object().map(|o| o.iter().filter_map(|(k, v)| {
            let k = if k.starts_with('/') || k.starts_with("./") || k.starts_with("../") { base.join(k).ok()?.to_string() } else { k.clone() };
            Some((k, base.join(v.as_str()?).ok()?.to_string())) }).collect()).unwrap_or_default() };
        ImportMap { imports: norm(&v["imports"]), scopes: v["scopes"].as_object().map(|o| o.iter().filter_map(|(k, v)| Some((base.join(k).ok()?.to_string(), norm(v)))).collect()).unwrap_or_default() }
    }
}
/// What the import asked for: `with { type: 'json' }`, `'css'`, or a script.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Type { Js, Json, Css }
impl Type {
    /// `step`: values per attribute in the list of V8, 3 for static imports (key, value, position) and 2 for dynamic ones
    fn of(s: &mut v8::PinScope, l: v8::Local<v8::FixedArray>, step: usize) -> Result<Type, String> {
        let mut t = Type::Js;
        for i in (0..l.length()).step_by(step) {
            let word = |i| l.get(s, i).and_then(|v| v8::Local::<v8::Value>::try_from(v).ok()).map(|v| v.to_rust_string_lossy(s)).unwrap_or_default(); let (k, v) = (word(i), word(i + 1));
            t = match (&*k, &*v) { ("type", "json") => Type::Json, ("type", "css") => Type::Css, ("type", _) => return Err(format!("\"{v}\" is not a valid module type.")), _ => return Err(format!("Invalid attribute key \"{k}\".")) }
        }
        Ok(t)
    }
    /// The name of a module in our lists: the same address can be loaded as several types. An address never holds a tab.
    fn key(self, u: &str) -> String { match self { Type::Js => u.into(), Type::Json => format!("{u}\tjson"), Type::Css => format!("{u}\tcss") } }
    fn split(key: &str) -> (&str, Type) { match key.split_once('\t') { Some((u, "json")) => (u, Type::Json), Some((u, _)) => (u, Type::Css), None => (key, Type::Js) } }
    /// Modules run only with the right type of file, so that a page cannot be made to run a text or an upload of somebody else.
    fn fits(self, mime: &str) -> Result<(), String> {
        let m = mime.trim().to_ascii_lowercase();
        let (ok, name) = match self { Type::Js => (is_js(&m), "JavaScript"), Type::Json => (m == "application/json" || m == "text/json" || m.contains('/') && m.ends_with("+json"), "JSON"), Type::Css => (m == "text/css", "CSS") };
        if ok { Ok(()) } else { Err(format!("Expected a {name} module script but the server responded with a MIME type of \"{mime}\".")) }
    }
}
/// The names of JavaScript in the MIME Sniffing standard
fn is_js(m: &str) -> bool {
    let Some((a, b)) = m.split_once('/') else { return false };
    matches!((a, b), ("application" | "text", "javascript" | "ecmascript" | "x-javascript" | "x-ecmascript") | ("text", "javascript1.0" | "javascript1.1" | "javascript1.2" | "javascript1.3" | "javascript1.4" | "javascript1.5" | "jscript" | "livescript"))
}
/// For the file that a worker of type module starts with
pub fn script_type(mime: &str) -> Result<(), String> { Type::Js.fits(mime) }
/// Every world has its own copy of a module.
fn slot(world: u32, key: &str) -> String { if world == 0 { key.into() } else { format!("{world} {key}") } }
/// Why a module cannot run
pub enum Fail { /** it, or one that it imports, did not come: the script element hears of it */ Load(String), /** its code is wrong: an error of the page */ Threw(Broken) }
/// The error that everybody gets who imports this module, and where the code is wrong
#[derive(Clone)]
pub struct Broken { pub value: v8::Global<v8::Value>, pub url: String, pub line: i32, pub column: i32 }
impl From<String> for Fail { fn from(e: String) -> Self { Fail::Load(e) } }
fn type_error(s: &mut v8::PinScope, base: &Url, text: &str) -> Fail {
    let m = ops::js_str(s, text); let m = v8::Local::<v8::String>::try_from(m).unwrap(); let e = v8::Exception::type_error(s, m); Fail::Threw(Broken { value: v8::Global::new(s, e), url: base.to_string(), line: 0, column: 0 })
}
/// Compile one module; returns the URLs it imports. `inline` modules get a unique key.
fn compile(frame: &Rc<Frame>, world: u32, key: &str, base: &Url, src: &str) -> Result<Vec<String>, Fail> {
    frame.js(world, |scope, _| {
        v8::tc_scope!(let tc, scope);
        let nm = ops::js_str(tc, base.as_str());
        let org = v8::ScriptOrigin::new(tc, nm, 0, 0, false, 0, None, false, false, true, None);
        let owned; let src = match Type::split(key).1 {
            Type::Js => src, Type::Json => { owned = format!("export default JSON.parse({});", serde_json::Value::String(src.into())); &owned }
            Type::Css => { owned = format!("const s = new CSSStyleSheet(); s.replaceSync({}); export default s;", serde_json::Value::String(src.into())); &owned } };
        let text = v8::String::new(tc, src).ok_or_else(|| Fail::Load("module too large".into()))?;
        let rt = &frame.page().rt;
        let h = crate::runtime::source_hash(base.as_str(), src);
        let (cached, keep) = if src.len() > 1024 { rt.code.look(h) } else { (None, false) };
        use v8::script_compiler as sc;
        let m = match &cached { Some(c) => { let mut s = sc::Source::new_with_cached_data(text, Some(&org), sc::CachedData::new(c)); sc::compile_module2(tc, &mut s, sc::CompileOptions::ConsumeCodeCache, sc::NoCacheReason::NoReason) }
            None => { let mut s = sc::Source::new(text, Some(&org)); sc::compile_module(tc, &mut s) } };
        let Some(m) = m else {
            let Some(e) = tc.exception() else { return Err(Fail::Load("module did not compile".into())) }; let at = tc.message(); let (line, column) = at.map_or((0, 0), |m| (m.get_line_number(tc).unwrap_or(0) as i32, m.get_start_column() as i32 + 1));
            return Err(Fail::Threw(Broken { value: v8::Global::new(tc, e), url: base.to_string(), line, column })) };
        if keep && let Some(c) = m.get_unbound_module_script(tc).create_code_cache() { rt.code.keep(h, &c) }
        let reqs = m.get_module_requests(); let mut out = vec![];
        for i in 0..reqs.length() { let r = v8::Local::<v8::ModuleRequest>::try_from(reqs.get(tc, i).unwrap()).unwrap(); let spec = r.get_specifier().to_rust_string_lossy(tc);
            let l = r.get_import_attributes(); let ty = match Type::of(tc, l, 3) { Ok(t) => t, Err(e) => return Err(type_error(tc, base, &e)) };
            match resolve(frame, &spec, base) { Some(u) => out.push(ty.key(u.as_str())), None => return Err(type_error(tc, base, &format!("Failed to resolve module specifier \"{spec}\""))) } }
        frame.modules.borrow_mut().insert(slot(world, key), v8::Global::new(tc, m));
        frame.module_urls.borrow_mut().push((m.get_identity_hash().get(), v8::Global::new(tc, m), base.clone()));
        Ok(out)
    }).map_err(String::from)?
}
/// Load a module and everything it imports, level by level and in parallel.
/// `cred`: whether the page sends cookies to other origins (`crossorigin` of the script element).
pub async fn load_graph(frame: &Rc<Frame>, world: u32, key: &str, base: &Url, src: Option<String>, cred: Credentials) -> Result<(), Fail> {
    let mut todo: Vec<String> = vec![];
    match src { Some(s) => todo.extend(compile(frame, world, key, base, &s)?), None => todo.push(key.to_string()) }
    let mut seen = rustc_hash::FxHashSet::default();
    while !todo.is_empty() {
        let mut wait = vec![];
        let mut others = vec![];
        for u in std::mem::take(&mut todo) {
            if !seen.insert(u.clone()) { continue }
            if let Some(b) = frame.broken_modules.borrow().get(&slot(world, &u)) { return Err(Fail::Threw(b.clone())) }
            if frame.modules.borrow().contains_key(&slot(world, &u)) { todo.extend(open_deps(frame, world, &u)?); continue }
            // another graph may be loading the same module: share the result
            let (cell, mine) = { let mut l = frame.loading.borrow_mut(); let k = slot(world, &u); match l.get(&k) { Some(c) => (c.clone(), false), None => { let c = Rc::new(tokio::sync::Notify::new()); l.insert(k, c.clone()); (c, true) } } };
            if mine && u != key && !frame.csp_import(world, key, Type::split(&u).0) { if let Some(n) = frame.loading.borrow_mut().remove(&slot(world, &u)) { n.notify_waiters() } return Err(Fail::Load(format!("{u}: net::ERR_BLOCKED_BY_CSP"))) }
            if mine { wait.push(async move { (u.clone(), frame.load_text(Type::split(&u).0, "Script", Some(cred)).await) }) } else { others.push((u, cell)) }
        }
        let got = futures::future::join_all(wait).await;
        let mut err = None;
        for (u, r) in got {
            let res = r.map_err(Fail::Load).and_then(|t| { let b = Url::parse(&t.url).map_err(|e| e.to_string())?; Type::split(&u).1.fits(&t.mime)?; compile(frame, world, &u, &b, &t.text) });
            if let Err(Fail::Threw(b)) = &res { frame.broken_modules.borrow_mut().insert(slot(world, &u), b.clone()); }
            if let Some(n) = frame.loading.borrow_mut().remove(&slot(world, &u)) { n.notify_waiters() }
            match res { Ok(v) => todo.extend(v), Err(e @ Fail::Threw(_)) => { err.get_or_insert(e); } Err(Fail::Load(e)) => { err.get_or_insert_with(|| Fail::Load(format!("{}: {e}", rl_net::hide_passwords(Type::split(&u).0)))); } }
        }
        if let Some(e) = err { return Err(e) }
        for (u, n) in others {
            let k = slot(world, &u); while frame.loading.borrow().contains_key(&k) { tokio::select! { _ = n.notified() => {}, _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {} } }
            if let Some(b) = frame.broken_modules.borrow().get(&k) { return Err(Fail::Threw(b.clone())) }
            if !frame.modules.borrow().contains_key(&k) { return Err(Fail::Load(format!("{}: module failed to load", rl_net::hide_passwords(Type::split(&u).0)))) }
            // its imports may still be on the way; walk them too
            todo.extend(open_deps(frame, world, &u)?);
        }
    }
    Ok(())
}
/// What a module that is here already imports, as long as it was not linked: some of that may still be on its way, or never came.
fn open_deps(frame: &Rc<Frame>, world: u32, u: &str) -> Result<Vec<String>, String> {
    frame.js(world, |s, _| { let m = v8::Local::new(s, &frame.modules.borrow()[&slot(world, u)]); if m.get_status() == v8::ModuleStatus::Uninstantiated { deps_of(frame, s, m) } else { vec![] } }).map_err(String::from)
}
fn deps_of(frame: &Frame, s: &mut v8::PinScope, m: v8::Local<v8::Module>) -> Vec<String> {
    let base = module_url(frame, s, m); let r = m.get_module_requests();
    (0..r.length()).filter_map(|i| { let q = v8::Local::<v8::ModuleRequest>::try_from(r.get(s, i)?).ok()?; let l = q.get_import_attributes(); let ty = Type::of(s, l, 3).ok()?; resolve(frame, &q.get_specifier().to_rust_string_lossy(s), base.as_ref()?).map(|u| ty.key(u.as_str())) }).collect()
}
fn module_url(frame: &Frame, s: &mut v8::PinScope, m: v8::Local<v8::Module>) -> Option<Url> {
    let h = m.get_identity_hash().get();
    frame.module_urls.borrow().iter().find(|x| x.0 == h && v8::Local::new(s, &x.1) == m).map(|x| x.2.clone())
}
#[allow(clippy::unnecessary_wraps)]
fn resolve_cb<'s>(ctx: v8::Local<'s, v8::Context>, spec: v8::Local<'s, v8::String>, a: v8::Local<'s, v8::FixedArray>, referrer: v8::Local<'s, v8::Module>) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe scope, ctx);
    let c = ops::cur()?; let sp = spec.to_rust_string_lossy(scope);
    let base = module_url(&c.frame, scope, referrer)?;
    let u = resolve(&c.frame, &sp, &base)?; let ty = Type::of(scope, a, 3).ok()?;
    let world = crate::frames::own(scope, c).map_or(c.world, |o| o.world); let g = c.frame.modules.borrow().get(&slot(world, &ty.key(u.as_str()))).cloned();
    match g { Some(g) => Some(v8::Local::new(scope, &g)), None => { ops::throw(scope, "TypeError", &format!("Failed to resolve module specifier \"{sp}\"")); None } }
}
/// Instantiate and evaluate. The returned promise settles when top-level await is done.
pub fn evaluate<'s>(frame: &Rc<Frame>, world: u32, scope: &mut v8::PinScope<'s, '_>, key: &str) -> Option<(v8::Local<'s, v8::Value>, v8::Local<'s, v8::Value>)> {
    let g = frame.modules.borrow().get(&slot(world, key)).cloned()?; let m = v8::Local::new(scope, &g);
    if m.get_status() == v8::ModuleStatus::Uninstantiated { m.instantiate_module(scope, resolve_cb)?; }
    if m.get_status() == v8::ModuleStatus::Errored { let e = m.get_exception(); scope.throw_exception(e); return None }
    let p = m.evaluate(scope)?;
    Some((p, m.get_module_namespace()))
}
pub fn dynamic_import<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>, _h: v8::Local<'s, v8::Data>, name: v8::Local<'s, v8::Value>, spec: v8::Local<'s, v8::String>, a: v8::Local<'s, v8::FixedArray>) -> Option<v8::Local<'s, v8::Promise>> {
    let r = v8::PromiseResolver::new(scope)?; let p = r.get_promise(scope);
    let c = ops::cur()?; let (frame, world) = match crate::frames::own(scope, c) { Some(o) => (o.frame, o.world), None => (c.frame.clone(), c.world) };
    let sp = spec.to_rust_string_lossy(scope);
    let base = Url::parse(&name.to_rust_string_lossy(scope)).unwrap_or_else(|_| frame.base_url());
    let Some(u) = resolve(&frame, &sp, &base) else { let m = v8::String::new(scope, &format!("Failed to resolve module specifier '{sp}'"))?; let e = v8::Exception::type_error(scope, m); r.reject(scope, e); return Some(p) };
    let ty = match Type::of(scope, a, 2) { Ok(t) => t, Err(e) => { let m = v8::String::new(scope, &e)?; let e = v8::Exception::type_error(scope, m); r.reject(scope, e); return Some(p) } };
    let key = ty.key(u.as_str()); let g = v8::Global::new(scope, r); let busy = frame.busy();
    tokio::task::spawn_local(async move {
        let _busy = busy;
        let res = if frame.csp_import(world, u.as_str(), u.as_str()) { load_graph(&frame, world, &key, &u, None, Credentials::SameOrigin).await } else { Err(Fail::Load(format!("{u}: net::ERR_BLOCKED_BY_CSP"))) };
        let _ = frame.clone().js(world, |scope, _| {
            let r = v8::Local::new(scope, &g);
            match res {
                Err(Fail::Load(e)) => { let m = v8::String::new(scope, &format!("Failed to fetch dynamically imported module: {e}")).unwrap(); let e = v8::Exception::type_error(scope, m); r.reject(scope, e); return }
                Err(Fail::Threw(b)) => { let e = v8::Local::new(scope, &b.value); r.reject(scope, e); return } Ok(()) => {} }
            v8::tc_scope!(let tc, scope);
            match evaluate(&frame, world, tc, &key) {
                Some((p, ns)) => {
                    // resolve with the namespace once evaluation (top-level await) is done
                    let f = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| { let _ = s; rv.set(a.data()) }).data(ns).build(tc).unwrap();
                    match v8::Local::<v8::Promise>::try_from(p) { Ok(p) => { if let Some(p2) = p.then(tc, f) { r.resolve(tc, p2.into()); } } Err(_) => { r.resolve(tc, ns); } }
                }
                None => { let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into()); tc.reset(); r.reject(tc, e); }
            }
        });
    });
    Some(p)
}
pub unsafe extern "C" fn import_meta(ctx: v8::Local<v8::Context>, m: v8::Local<v8::Module>, meta: v8::Local<v8::Object>) {
    v8::callback_scope!(unsafe scope, ctx);
    let Some(c) = ops::cur() else { return };
    let Some(u) = module_url(&c.frame, scope, m) else { return };
    let (k, v) = (ops::key(scope, "url"), ops::js_str(scope, u.as_str())); meta.create_data_property(scope, k.try_into().unwrap(), v);
    let f = v8::Function::builder(|s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue| {
        let Some(c) = ops::cur() else { return }; let b = a.data().to_rust_string_lossy(s); let sp = a.get(0).to_rust_string_lossy(s);
        match Url::parse(&b).ok().and_then(|b| resolve(&c.frame, &sp, &b)) { Some(u) => rv.set(ops::js_str(s, u.as_str())), None => ops::throw(s, "TypeError", "Failed to resolve module specifier") }
    }).data(v).build(scope).unwrap();
    let k = ops::key(scope, "resolve"); meta.create_data_property(scope, k.try_into().unwrap(), f.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_module_needs_the_right_type() {
        for m in ["text/javascript", "Application/JavaScript", "application/x-javascript", "text/ecmascript"] { assert!(Type::Js.fits(m).is_ok(), "{m}") }
        for m in ["", "text/plain", "text/html", "application/json", "image/png", "text/javascripts", "javascript"] { assert!(Type::Js.fits(m).is_err(), "{m}") }
        assert!(Type::Json.fits("application/ld+json").is_ok() && Type::Json.fits("text/javascript").is_err() && Type::Css.fits("text/css").is_ok() && Type::Css.fits("").is_err());
    }
    #[test] fn a_key_tells_address_and_type() { for t in [Type::Js, Type::Json, Type::Css] { assert_eq!(Type::split(&t.key("http://a.test/x")), ("http://a.test/x", t)) } }
}
