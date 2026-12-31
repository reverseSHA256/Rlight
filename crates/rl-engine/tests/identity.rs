//! What pages see of an identity.
use rl_engine::*;
use serde_json::{Value, json};

fn cfg(stealth: bool, platform: Option<&str>, identity: IdentityOptions) -> BrowserConfig {
    BrowserConfig { workers: 1, stealth, platform: platform.map(Into::into), identity, ..Default::default() }
}
async fn eval(c: BrowserConfig, url: &str, js: &str) -> Value {
    rl_engine::set_layout_provider(Box::new(rl_layout::Provider));
    let p = Browser::new(c).unwrap().new_page(PageOptions::default()).await.unwrap();
    p.goto(url, NavOptions { html: Some("<html><body><canvas id=c width=8 height=8></canvas></body></html>".into()), ..Default::default() }).await.unwrap();
    p.eval(&format!("(async()=>{{{js}}})().then(v=>new Promise(r=>setTimeout(r,1,v)))")).await.unwrap()
}
const LOOK: &str = "const h=await navigator.userAgentData.getHighEntropyValues(['model','platformVersion','formFactors']);
    return [/Android.*Mobile/.test(navigator.userAgent), navigator.platform, navigator.maxTouchPoints, 'ontouchstart' in window, innerWidth, devicePixelRatio, h.mobile, h.platform, h.model, matchMedia('(pointer: coarse)').matches, screen.width, screen.orientation.type, navigator.webdriver]";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn android_is_a_phone_everywhere() {
    let v = eval(cfg(true, Some("android"), Default::default()), "https://ex.com/", LOOK).await;
    assert_eq!(v, json!([true, "Linux armv81", 5, true, 360, 3, true, "Android", "SM-S911B", true, 360, "portrait-primary", false]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows_is_a_desktop_everywhere() {
    let v = eval(cfg(true, Some("windows"), Default::default()), "https://ex.com/", LOOK).await;
    assert_eq!(v, json!([false, "Win32", 0, false, 1280, 1, false, "Windows", "", false, 1920, "landscape-primary", false]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn seed_fixes_the_random_values() {
    const JS: &str = "const x=c.getContext('2d'); x.fillStyle='#456'; x.fillRect(0,0,8,8); const b=await navigator.getBattery(); return [c.toDataURL(), b.level, b.charging, c.toDataURL()===c.toDataURL()]";
    let go = |stealth, seed| eval(cfg(stealth, None, IdentityOptions { seed, ..Default::default() }), "https://ex.com/", JS);
    let (a, b, c, plain) = (go(true, Some(7)).await, go(true, Some(7)).await, go(true, Some(8)).await, go(false, None).await);
    assert_eq!(a, b); assert_ne!(a[0], c[0]); assert_ne!(a[1], c[1]); assert_ne!(a[0], plain[0]);
    assert_eq!((&a[3], &plain[1]), (&json!(true), &json!(1)));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn geolocation_uses_the_set_place() {
    const JS: &str = "const p=await navigator.permissions.query({name:'geolocation'}); return [p.state, await new Promise(r=>navigator.geolocation.getCurrentPosition(p=>r([p.coords.latitude,p.coords.longitude,p.coords.accuracy,p.timestamp>1e12]),e=>r(e.code)))]";
    let geo = || IdentityOptions { geolocation: Some([52.52, 13.405, 20.0]), ..Default::default() };
    assert_eq!(eval(cfg(false, None, geo()), "https://ex.com/", JS).await, json!(["granted", [52.52, 13.405, 20, true]]));
    assert_eq!(eval(cfg(false, None, geo()), "http://ex.com/", JS).await[1], json!(1), "plain http is not a secure context");
    assert_eq!(eval(cfg(false, None, Default::default()), "https://ex.com/", JS).await, json!(["prompt", 1]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn time_zone_and_locale() {
    let o = IdentityOptions { timezone: Some("Asia/Tokyo".into()), locale: Some("de-DE".into()), ..Default::default() };
    let v = eval(cfg(false, None, o), "https://ex.com/", "const r=Intl.DateTimeFormat().resolvedOptions(); return [r.timeZone, r.locale, new Date(0).getHours(), new Date(0).getTimezoneOffset(), (1234.5).toLocaleString(), navigator.language, navigator.languages]").await;
    assert_eq!(v, json!(["Asia/Tokyo", "de-DE", 9, -540, "1.234,5", "de-DE", ["de-DE", "de", "en-US", "en"]]));
    // another browser in the same process, and contexts and pages of their own
    const LOOK: &str = "(()=>{const r=Intl.DateTimeFormat().resolvedOptions();return [r.timeZone,r.locale,new Date(0).getHours(),new Date(2024,6,1).getTime(),navigator.language].join()})()";
    let b = Browser::new(cfg(false, None, IdentityOptions { timezone: Some("Europe/Paris".into()), ..Default::default() })).unwrap();
    let c = b.new_context(ContextOptions { place: Place::new(Some("America/New_York"), Some("fr-FR")).unwrap(), ..Default::default() }).unwrap();
    let (p, q) = (b.new_page(Default::default()).await.unwrap(), c.new_page(Default::default()).await.unwrap());
    let html = || NavOptions { html: Some("<p>".into()), ..Default::default() }; p.goto("https://a.com/", html()).await.unwrap(); q.goto("https://a.com/", html()).await.unwrap();
    assert_eq!((p.eval(LOOK).await.unwrap(), q.eval(LOOK).await.unwrap()), (json!("Europe/Paris,en-US,1,1719784800000,en-US"), json!("America/New_York,fr-FR,19,1719806400000,fr-FR")));
    q.set_timezone(Some("UTC")).await.unwrap(); assert_eq!(q.eval(LOOK).await.unwrap(), json!("UTC,fr-FR,0,1719792000000,fr-FR"));
    q.set_timezone(None).await.unwrap(); assert_eq!(q.eval(LOOK).await.unwrap(), json!("America/New_York,fr-FR,19,1719806400000,fr-FR"));
    assert_eq!(q.set_timezone(Some("Mars/Base")).await.unwrap_err().to_string(), "Invalid timezone ID: Mars/Base");
    let bad = Browser::new(cfg(false, None, IdentityOptions { timezone: Some("Mars/Base".into()), ..Default::default() }));
    assert!(bad.err().unwrap().to_string().contains("unknown time zone"));
}
