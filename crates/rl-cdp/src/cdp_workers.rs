//! Web workers as DevTools targets: sessions below a page session, with the `Runtime` domain.
//! A worker's requests, console output and errors are reported on the session of its page.
use super::*;

/// A running dedicated worker of a page.
pub(super) struct Wkr { pub id: String, num: u64, url: String, name: String }
impl Wkr {
    pub fn info(&self, t: &Tgt) -> Value { json!({ "targetId": self.id, "type": "worker", "title": if self.name.is_empty() { &self.url } else { &self.name }, "url": self.url, "attached": true, "canAccessOpener": false, "parentFrameId": t.id, "browserContextId": t.ctx }) }
}
/// Workers have one context and never navigate.
const EPOCH: u64 = 1;

pub(super) fn started(srv: &Server, t: &Arc<Tgt>, num: u64, url: &str, name: &str) {
    let w = Arc::new(Wkr { id: new_id(), num, url: url.into(), name: name.into() }); lock(&t.workers).push(w.clone());
    for c in srv.conns() {
        let mut all: Vec<_> = lock(&c.sess).values().cloned().collect(); all.push(c.root.clone());
        for x in all { if matches!(&x.kind, Kind::Page(y) if Arc::ptr_eq(y, t)) { attach(&c, &x, t, &w); } }
    }
}
pub(super) fn stopped(srv: &Server, t: &Arc<Tgt>, num: u64) {
    lock(&t.workers).retain(|w| w.num != num);
    for c in srv.conns() { detach(&c, |y, w| Arc::ptr_eq(y, t) && w.num == num); }
}
/// `Target.setAutoAttach` on a page session, for the workers that already run.
pub(super) fn attach_running(c: &Conn, x: &Arc<Sess>, t: &Arc<Tgt>) { let l = lock(&t.workers).clone(); for w in l { attach(c, x, t, &w); } }
fn attach(c: &Conn, x: &Arc<Sess>, t: &Arc<Tgt>, w: &Arc<Wkr>) {
    if !lock(&x.auto_attach).as_ref().is_some_and(|a| a.filter.allows("worker")) || !lock(&x.children).insert(w.id.clone()) { return }
    let id = new_id(); let y = Sess::new(id.clone(), x.id.clone(), Kind::Worker(t.clone(), w.clone()), c.out.clone(), false); lock(&c.sess).insert(id.clone(), y.clone());
    // workers do not wait for the client: they are already running
    x.event("Target.attachedToTarget", json!({ "sessionId": id, "targetInfo": w.info(t), "waitingForDebugger": false }));
    // a command is answered only after the worker's script has run
    let (t, num) = (t.clone(), w.num);
    tokio::spawn(async move { if t.page.worker_runtime(num, RuntimeCmd::Evaluate { expression: "0".into(), return_by_value: true, await_promise: false, world: MAIN_WORLD }).await.is_ok() { y.event("Inspector.workerScriptLoaded", json!({})); } });
}
fn detach(c: &Conn, which: impl Fn(&Arc<Tgt>, &Wkr) -> bool) {
    let gone: Vec<Arc<Sess>> = { let mut m = lock(&c.sess); let ids: Vec<String> = m.iter().filter(|(_, x)| matches!(&x.kind, Kind::Worker(t, w) if which(t, w))).map(|x| x.0.clone()).collect(); ids.iter().filter_map(|i| m.remove(i)).collect() };
    for x in gone { if let Kind::Worker(_, w) = &x.kind { send(&c.out, &x.parent, json!({ "method": "Target.detachedFromTarget", "params": { "sessionId": x.id, "targetId": w.id } })); } }
}
/// The page is gone.
pub(super) fn page_gone(c: &Conn, t: &Arc<Tgt>) { detach(c, |y, _| Arc::ptr_eq(y, t)) }
/// A page session ended: its worker sessions go with it.
pub(super) fn parent_gone(c: &Conn, x: &Sess) { if matches!(x.kind, Kind::Page(_)) { lock(&c.sess).retain(|_, y| !(matches!(y.kind, Kind::Worker(..)) && y.parent == x.id)); } }

pub(super) async fn cmd(x: &Arc<Sess>, t: &Arc<Tgt>, w: &Wkr, m: &str, p: &Value) -> Res {
    let run = |c: RuntimeCmd| t.page.worker_runtime(w.num, c);
    let check = |k: &str| match p.get(k) { None | Some(Value::Null) => Ok(()), Some(i) if i.as_u64() == Some(enc_ctx(EPOCH, MAIN_WORLD)) => Ok(()), _ => Err(err("Cannot find context with specified id")) };
    let finish = |mut v: Value| { wrap_result(EPOCH, &mut v); if let (Some(g), Some(o)) = (s(p, "objectGroup"), v.pointer("/result/objectId").and_then(Value::as_str)) { lock(&x.flags).groups.entry(g.into()).or_default().push(o.into()); } v };
    Ok(match m {
        "Runtime.enable" => {
            if !std::mem::replace(&mut lock(&x.flags).runtime, true) {
                let origin = url::Url::parse(&w.url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
                x.event("Runtime.executionContextCreated", json!({ "context": { "id": enc_ctx(EPOCH, MAIN_WORLD), "origin": origin, "name": w.name, "uniqueId": format!("{}.0", w.id), "auxData": { "isDefault": true, "type": "worker" } } }));
            }
            json!({})
        }
        "Runtime.disable" => { lock(&x.flags).runtime = false; json!({}) }
        "Runtime.runIfWaitingForDebugger" => json!({}),
        "Runtime.evaluate" | "Runtime.callFunctionOn" if b(p, "throwOnSideEffect") => return Err(unsup("throwOnSideEffect")),
        "Runtime.evaluate" => {
            check("contextId")?;
            let r = run(RuntimeCmd::Evaluate { expression: need(p, "expression")?.into(), return_by_value: b(p, "returnByValue"), await_promise: b(p, "awaitPromise"), world: MAIN_WORLD });
            finish(match p.get("timeout").and_then(Value::as_f64) { Some(ms) => tokio::time::timeout(crate::header_check::limit(ms), r).await.map_err(|_| CdpError { code: -32603, message: "Execution timed out".into() })??, None => r.await? })
        }
        "Runtime.callFunctionOn" => {
            check("executionContextId")?; let this = s(p, "objectId").map(|o| dec_obj(EPOCH, o)).transpose()?;
            let mut args = p.get("arguments").and_then(Value::as_array).cloned().unwrap_or_default();
            for a in &mut args { if let Some(o) = s(a, "objectId") { let o = dec_obj(EPOCH, o)?; a["objectId"] = json!(o); } }
            finish(run(RuntimeCmd::CallFunctionOn { function: need(p, "functionDeclaration")?.into(), this, args, return_by_value: b(p, "returnByValue"), await_promise: b(p, "awaitPromise"), world: MAIN_WORLD }).await?)
        }
        "Runtime.getProperties" => { let object_id = dec_obj(EPOCH, need(p, "objectId")?)?; let r = finish(run(RuntimeCmd::GetProperties { object_id, own_only: b(p, "ownProperties") }).await?); if b(p, "accessorPropertiesOnly") { accessors(&r) } else { r } }
        "Runtime.releaseObject" => { let object_id = dec_obj(EPOCH, need(p, "objectId")?)?; run(RuntimeCmd::ReleaseObject { object_id }).await?; json!({}) }
        "Runtime.releaseObjectGroup" => { let l = lock(&x.flags).groups.remove(need(p, "objectGroup")?).unwrap_or_default(); for o in l { if let Ok(object_id) = dec_obj(EPOCH, &o) { run(RuntimeCmd::ReleaseObject { object_id }).await?; } } json!({}) }
        _ => return Err(no_method(m)),
    })
}
