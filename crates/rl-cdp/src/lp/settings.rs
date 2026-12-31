//! LP commands that change the settings of one CDP connection, and what becomes of downloads.
use super::*;
use rl_engine::downloads::DownloadEvent;
use tokio::io::AsyncWriteExt;
use rl_engine::{HttpVersion, Overrides, ResourceKind};

/// Settings of one connection. They hold for every page it is attached to, now and later.
#[derive(Default)]
pub(super) struct Conf { /// Network.setCacheDisabled is ignored
    pub keep_cache: bool, pub over: Option<Arc<Overrides>> }

/// An error in the form Lightpanda documents: its code, and the error name first.
pub(super) fn named(name: &str, text: impl std::fmt::Display) -> CdpError { CdpError { code: -31998, message: format!("{name}: {text}") } }
pub(super) fn invalid(text: impl std::fmt::Display) -> CdpError { named("InvalidParams", text) }
fn known(p: &Value, names: &[&str]) -> Res<()> {
    match p.as_object().into_iter().flatten().find(|(k, _)| !names.contains(&k.as_str())) { Some((k, _)) => Err(invalid(format!("{k} is not supported"))), None => Ok(()) }
}
fn flag(p: &Value, k: &str) -> Res<Option<bool>> { match p.get(k) { None => Ok(None), Some(Value::Bool(b)) => Ok(Some(*b)), Some(_) => Err(invalid(format!("{k}: boolean value expected"))) } }

const LOADING: &[(&str, ResourceKind)] = &[("subFrame", ResourceKind::Subdocument), ("externalStylesheets", ResourceKind::Stylesheet), ("images", ResourceKind::Image),
    ("beacon", ResourceKind::Ping), ("worker", ResourceKind::Worker), ("media", ResourceKind::Media)];

impl Conf {
    fn net(&mut self) -> &mut Overrides { Arc::make_mut(self.over.get_or_insert_with(Default::default)) }
    fn configure_cdp(&mut self, p: &Value) -> Res<()> {
        known(p, &["obeyRobots", "httpVersion", "disableSetCacheDisabled"])?;
        let (robots, keep) = (flag(p, "obeyRobots")?, flag(p, "disableSetCacheDisabled")?);
        let version = match p.get("httpVersion") { None => None, Some(v) => Some(match v.as_str() { Some("auto") => HttpVersion::Auto, Some("1.1") => HttpVersion::Http1, _ => return Err(invalid("httpVersion: \"auto\" or \"1.1\" expected")) }) };
        if robots.is_some() { self.net().obey_robots = robots; }
        if version.is_some() { self.net().http_version = version; }
        if let Some(k) = keep { self.keep_cache = k; }
        Ok(())
    }
    fn configure_loading(&mut self, p: &Value) -> Res<()> {
        known(p, &["subFrame", "worker", "externalStylesheets", "images", "beacon", "media", "blockedUrls", "extraHeaders"])?;
        let kinds = LOADING.iter().filter_map(|(k, kind)| flag(p, k).map(|on| on.map(|on| (*kind, on))).transpose()).collect::<Res<Vec<_>>>()?;
        for (kind, on) in kinds { self.net().set_load(kind, on); }
        Ok(())
    }
}

impl Conn {
    fn own_targets(&self) -> Vec<Arc<Tgt>> {
        let mut l: Vec<Arc<Tgt>> = self.root.tgt().cloned().into_iter().collect();
        for x in lock(&self.sess).values() { if let Some(t) = x.tgt() { if !l.iter().any(|y| Arc::ptr_eq(t, y)) { l.push(t.clone()); } } }
        l
    }
    /// The commands that need no page. None = not one of them.
    pub(super) async fn conf_cmd(&self, x: &Arc<Sess>, m: &str, p: &Value) -> Option<Res> {
        Some(match m {
            "LP.version" => Ok(json!({ "product": "Rlight", "version": env!("CARGO_PKG_VERSION"), "protocolVersion": "1.3" })),
            "LP.configureCDP" => self.configure_cdp(p).await.map(|()| json!({})),
            "LP.configureLoading" => self.configure_loading(x, p).await.map(|()| json!({})),
            _ => return None,
        })
    }
    fn send_overrides(&self) { let o = lock(&self.conf).over.clone(); for t in self.own_targets() { t.page.set_overrides(o.clone()); } }
    async fn configure_cdp(&self, p: &Value) -> Res<()> {
        let keep = { let mut c = lock(&self.conf); c.configure_cdp(p)?; c.keep_cache };
        self.send_overrides();
        if keep { for t in self.own_targets() { if std::mem::take(&mut lock(&t.st).no_cache) { t.update_headers().await?; } } }
        Ok(())
    }
    async fn configure_loading(&self, x: &Arc<Sess>, p: &Value) -> Res<()> {
        // these two are additions of Rlight and belong to one page
        let page = || x.tgt().ok_or_else(|| err("blockedUrls and extraHeaders need the session of a page"));
        let blocked = p.get("blockedUrls").map(|l| l.as_array().and_then(|l| l.iter().map(|x| x.as_str().map(str::to_string)).collect::<Option<Vec<_>>>()).ok_or_else(|| invalid("blockedUrls: array of strings expected"))).transpose()?;
        if blocked.is_some() || p.get("extraHeaders").is_some() { page()?; }
        lock(&self.conf).configure_loading(p)?;
        self.send_overrides();
        if let Some(l) = blocked { let t = page()?; lock(&t.st).blocked = l; t.update_intercept().await?; }
        if let Some(h) = p.get("extraHeaders") { let t = page()?; let h = headers_obj(Some(h))?; lock(&t.st).headers = h; t.update_headers().await?; }
        Ok(())
    }
    /// The connection ends: its pages go back to the settings of the server.
    pub(super) fn reset_overrides(&self) { if lock(&self.conf).over.is_some() { for t in self.own_targets() { t.page.set_overrides(None); } } }
}

impl Server {
    /// Browser.setDownloadBehavior and Page.setDownloadBehavior, which knows no events of its own. `default` leaves attachments to the page.
    pub(super) fn set_downloads(&self, x: &Arc<Sess>, ctx: String, p: &Value, browser: bool) -> Res<()> {
        let dir = || -> Res<std::path::PathBuf> { Ok(s(p, "downloadPath").filter(|d| !d.is_empty()).ok_or_else(|| bad("downloadPath not provided"))?.into()) };
        let to = match need(p, "behavior")? {
            "stream" if !browser => return Err(bad("behavior stream belongs to Browser.setDownloadBehavior")),
            "stream" if b(p, "eventsEnabled") => Some(Files::Stream),
            "stream" => return Err(bad("behavior stream needs eventsEnabled: true")),
            "allow" => Some(Files::Save(dir()?, false)),
            "allowAndName" => Some(Files::Save(dir()?, true)),
            "deny" => Some(Files::Deny),
            "default" => None,
            o => return Err(bad(format!("behavior {o} is not supported"))),
        };
        let events = if browser { b(p, "eventsEnabled").then(|| Arc::downgrade(x)) } else { lock(&self.downloads).get(&ctx).and_then(|r| r.events.clone()) };
        let rule = to.map(|to| Rule { to, by: Arc::downgrade(x), events });
        let old = match &rule { Some(r) => lock(&self.downloads).insert(ctx.clone(), r.clone()), None => lock(&self.downloads).remove(&ctx) };
        if rule.is_none() && old.is_none() { return Ok(()); }
        for t in self.targets().iter().filter(|t| t.ctx == ctx) { match &rule { Some(r) => take_downloads(t, r.clone()), None => t.page.set_downloads(None) } }
        Ok(())
    }
    pub(super) fn drop_downloads(&self, x: &Arc<Sess>) {
        let mut gone = vec![];
        lock(&self.downloads).retain(|c, r| { let keep = !std::ptr::eq(r.by.as_ptr(), Arc::as_ptr(x)); if !keep { gone.push(c.clone()); } keep });
        if !gone.is_empty() { for t in self.targets().iter().filter(|t| gone.contains(&t.ctx)) { t.page.set_downloads(None); } }
    }
}
/// Where the downloads of a browser context go
#[derive(Clone)]
pub(super) enum Files { /// To the client, as LP.downloadData events
    Stream, /// Into a folder, under the name of the server or under the guid
    Save(std::path::PathBuf, bool), Deny }
#[derive(Clone)]
pub(super) struct Rule { to: Files, /// The rule ends with the session that made it
    by: Weak<Sess>, /// Who gets the Browser.download* events
    events: Option<Weak<Sess>> }

/// A file on its way to a folder: written under a name of its own, renamed when it is whole.
/// The first megabyte is held back, so that a small file is never seen half in the folder.
struct Saving { part: std::path::PathBuf, held: Vec<u8>, file: Option<tokio::fs::File> }
impl Saving {
    async fn start(dir: &std::path::Path, guid: &str) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(dir).await?;
        Ok(Self { part: dir.join(format!("{guid}.crdownload")), held: vec![], file: None })
    }
    async fn write(&mut self, b: &[u8]) -> std::io::Result<()> {
        if let Some(f) = &mut self.file { return f.write_all(b).await; }
        self.held.extend_from_slice(b);
        if self.held.len() > 1 << 20 { self.open().await } else { Ok(()) }
    }
    async fn open(&mut self) -> std::io::Result<()> {
        let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&self.part).await?;
        let r = f.write_all(&std::mem::take(&mut self.held)).await; self.file = Some(f); r
    }
    /// Like Chrome, an older download of the same name is replaced. A link of that name is replaced too, not followed.
    async fn end(mut self, to: &std::path::Path) -> std::io::Result<()> {
        let Some(f) = &mut self.file else {
            // in one go: who looks into the folder should not meet the other name
            let to = to.to_path_buf();
            return tokio::task::spawn_blocking(move || {
                let r = std::fs::OpenOptions::new().write(true).create_new(true).open(&self.part).and_then(|mut f| std::io::Write::write_all(&mut f, &self.held)).and_then(|_| std::fs::rename(&self.part, to));
                if r.is_err() { let _ = std::fs::remove_file(&self.part); }
                r
            }).await.unwrap_or_else(|e| Err(std::io::Error::other(e)));
        };
        let r = match f.flush().await { Ok(()) => tokio::fs::rename(&self.part, to).await, e => e };
        if r.is_err() { self.stop().await; }
        r
    }
    async fn stop(self) { if self.file.is_some() { let _ = tokio::fs::remove_file(&self.part).await; } }
}
struct Open { guid: String, name: String, size: u64, got: u64, file: Option<Saving> }

/// Follows the downloads of one page and does with them what the rule says.
pub(super) fn take_downloads(t: &Arc<Tgt>, rule: Rule) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    t.page.set_downloads(Some(tx));
    let (frame, tgt, stream) = (t.id.clone(), Arc::downgrade(t), matches!(rule.to, Files::Stream));
    tokio::spawn(async move {
        let mut open: HashMap<u64, Open> = HashMap::new();
        let tell = |name: &str, v: Value, path: Option<String>| {
            if let Some(t) = tgt.upgrade().filter(|_| !stream) { for x in lock(&t.sess).iter().filter(|x| lock(&x.flags).page) { x.event(&format!("Page.{name}"), v.clone()); } }
            if let Some(x) = rule.events.as_ref().and_then(Weak::upgrade) { let mut v = v; if let Some(p) = path { v["filePath"] = json!(p); } x.event(&format!("Browser.{name}"), v); }
        };
        let progress = |o: &Open, state: &str, path: Option<String>| tell("downloadProgress", json!({ "guid": o.guid, "totalBytes": o.size, "receivedBytes": o.got, "state": state }), path);
        while let Some(e) = rx.recv().await {
            if rule.by.strong_count() == 0 { break }
            match e {
                DownloadEvent::Begin(d) => {
                    let mut o = Open { guid: new_id(), name: d.name, size: d.size.unwrap_or(0), got: 0, file: None };
                    let mut v = json!({ "frameId": frame, "guid": o.guid, "url": d.url, "suggestedFilename": o.name });
                    if stream { v["contentType"] = json!(d.mime); }
                    tell("downloadWillBegin", v, None);
                    match &rule.to {
                        Files::Stream => {}
                        Files::Deny => { progress(&o, "canceled", None); continue; }
                        Files::Save(dir, _) => match Saving::start(dir, &o.guid).await { Ok(f) => o.file = Some(f), Err(e) => { eprintln!("a download cannot be saved in {}: {e}", dir.display()); progress(&o, "canceled", None); continue; } },
                    }
                    open.insert(d.id, o);
                }
                DownloadEvent::Data(id, b) => if let Some(o) = open.get_mut(&id) {
                    if let Some(f) = &mut o.file && let Err(e) = f.write(&b).await {
                        eprintln!("a download cannot be saved: {e}");
                        if let Some(o) = open.remove(&id) { progress(&o, "canceled", None); if let Some(f) = o.file { f.stop().await; } }
                        continue;
                    }
                    o.got += b.len() as u64;
                    if let (true, Some(x)) = (stream, rule.by.upgrade()) { x.event("LP.downloadData", json!({ "guid": o.guid, "data": B64.encode(&b) })); }
                    progress(o, "inProgress", None);
                },
                DownloadEvent::End(id, error) => if let Some(mut o) = open.remove(&id) {
                    let (mut ok, mut path) = (error.is_none(), None);
                    if let (Some(f), Files::Save(dir, named)) = (o.file.take(), &rule.to) {
                        let to = dir.join(if *named { &o.guid } else { &o.name });
                        if !ok { f.stop().await; }
                        else if let Err(e) = f.end(&to).await { eprintln!("a download cannot be saved as {}: {e}", to.display()); ok = false; }
                        else { path = Some(to.display().to_string()); }
                    }
                    if ok { o.size = o.got; }
                    progress(&o, if ok { "completed" } else { "canceled" }, path);
                },
            }
        }
        // the client went away in the middle: nothing half stays
        for f in open.into_values().filter_map(|o| o.file) { f.stop().await; }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_settings_change() {
        let mut c = Conf::default();
        c.configure_loading(&json!({})).unwrap(); c.configure_cdp(&json!({ "disableSetCacheDisabled": true })).unwrap();
        assert!(c.over.is_none() && c.keep_cache);
        c.configure_loading(&json!({ "images": false, "worker": false, "media": true })).unwrap(); c.configure_loading(&json!({ "beacon": true, "worker": true })).unwrap();
        c.configure_cdp(&json!({ "obeyRobots": true })).unwrap(); c.configure_cdp(&json!({ "httpVersion": "1.1" })).unwrap();
        let n = c.over.clone().unwrap();
        assert_eq!((n.loads(ResourceKind::Image), n.loads(ResourceKind::Ping), n.loads(ResourceKind::Subdocument), n.loads(ResourceKind::Worker), n.loads(ResourceKind::Media)), (Some(false), Some(true), None, Some(true), Some(true)));
        assert_eq!((n.obey_robots, n.http_version, c.keep_cache), (Some(true), Some(HttpVersion::Http1), true));
    }
    #[test]
    fn wrong_settings_change_nothing() {
        let mut c = Conf::default();
        for p in [json!({ "images": false, "beacon": "no" }), json!({ "images": false, "media": 1 }), json!({ "images": false, "fonts": true })] { assert!(c.configure_loading(&p).is_err(), "{p}"); }
        for p in [json!({ "obeyRobots": true, "httpVersion": "3" }), json!({ "obeyRobots": true, "x": 1 }), json!({ "obeyRobots": null })] { assert!(c.configure_cdp(&p).is_err(), "{p}"); }
        assert!(c.over.is_none());
    }
}
