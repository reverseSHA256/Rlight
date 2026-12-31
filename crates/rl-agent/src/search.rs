//! Web search through a search API. The key comes from the environment; <NAME>_BASE_URL replaces the address.
//! Keenable also answers without a key, with a limit per IP address, so there is always an engine.
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};

/// name, key variable, address
const ENGINES: &[(&str, &str, &str)] = &[
    ("brave", "BRAVE_API_KEY", "https://api.search.brave.com/res/v1/web/search"),
    ("tavily", "TAVILY_API_KEY", "https://api.tavily.com/search"),
    ("exa", "EXA_API_KEY", "https://api.exa.ai/search"),
    ("parallel", "PARALLEL_API_KEY", "https://api.parallel.ai/v1/search"),
    ("keenable", "KEENABLE_API_KEY", "https://api.keenable.ai/v1/search"),
];
static CHOSEN: Mutex<Option<&'static str>> = Mutex::new(None);
fn env(k: &str) -> Option<String> { std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) }

pub fn engine_names() -> Vec<&'static str> { ENGINES.iter().map(|e| e.0).chain(["auto"]).collect() }
/// Use this engine from now on; "auto" goes back to the first one with a key.
pub fn set_engine(name: &str) -> Result<()> {
    if name.eq_ignore_ascii_case("auto") { *CHOSEN.lock().unwrap() = None; return Ok(()); }
    let e = ENGINES.iter().find(|e| e.0.eq_ignore_ascii_case(name)).ok_or_else(|| anyhow!("search engine \"{name}\" is not supported; known: {}", engine_names().join(", ")))?;
    if e.0 != "keenable" && env(e.1).is_none() { bail!("search engine {} needs {}", e.0, e.1); }
    *CHOSEN.lock().unwrap() = Some(e.0);
    Ok(())
}
/// The chosen engine, or the first one with a key, or Keenable without one.
pub fn engine() -> &'static str { (*CHOSEN.lock().unwrap()).or_else(|| ENGINES.iter().find(|e| env(e.1).is_some()).map(|e| e.0)).unwrap_or("keenable") }
/// The engine in words, for the prompt.
pub(crate) fn current() -> String {
    let e = engine();
    if e == "keenable" && env("KEENABLE_API_KEY").is_none() { "keenable (no key: public address, limited per IP address, queries are stored there)".into() } else { e.into() }
}

pub(crate) async fn search(query: &str) -> Result<Value> {
    let name = engine();
    let e = ENGINES.iter().find(|e| e.0 == name).context("unknown search engine")?;
    let key = env(e.1);
    if key.is_none() && name != "keenable" { bail!("search engine {name} needs {}", e.1); }
    let address = env(&format!("{}_BASE_URL", name.to_uppercase())).unwrap_or(e.2.into());
    let http = rl_net::build_client(|| Ok(reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(30))))?;
    let key = key.as_deref();
    let r = http.execute(request(&http, name, &address, key, query)?).await.map_err(|e| anyhow!("cannot reach {name}: {}", e.without_url()))?;
    let status = r.status().as_u16();
    let body = r.text().await.map_err(|e| anyhow!("{name} broke off the answer: {}", e.without_url()))?;
    if !(200..300).contains(&status) {
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let mut text = crate::llm::reason(&v).unwrap_or(body);
        if let Some(fix) = v["fix"].as_str() { text = format!("{text}. {fix}"); }
        if let Some(k) = key { text = text.replace(k, "[key]"); }
        bail!("{name} answered {status}: {}", text.chars().take(300).collect::<String>());
    }
    results(&serde_json::from_str(&body).with_context(|| format!("{name} sent an answer that is not JSON"))?).with_context(|| format!("{name} sent no result list"))
}
/// The request as each service documents it.
fn request(http: &reqwest::Client, name: &str, address: &str, key: Option<&str>, query: &str) -> Result<reqwest::Request> {
    let mut url = url::Url::parse(address).context("the search address is not valid")?;
    if name == "brave" { url.query_pairs_mut().append_pair("q", query).append_pair("count", "10").append_pair("text_decorations", "false"); } // else words come in <strong>
    if key.is_none() { url.path_segments_mut().map_err(|_| anyhow!("the search address is not valid"))?.pop_if_empty().push("public"); }
    let body = match name {
        "brave" => None,
        "tavily" => Some(json!({ "query": query, "max_results": 10 })),
        "exa" => Some(json!({ "query": query, "numResults": 10, "contents": { "text": { "maxCharacters": 500 } } })),
        // Its docs ask not to send the same text as `objective` too
        "parallel" => Some(json!({ "search_queries": [query], "advanced_settings": { "max_results": 10 } })),
        _ => Some(json!({ "query": query, "max_results": 10 })),
    };
    let req = match body { None => http.get(url).header("accept", "application/json"), Some(b) => http.post(url).header("content-type", "application/json").body(b.to_string()) };
    let hide = |v: &str| { let mut h = reqwest::header::HeaderValue::from_str(v).map_err(|_| anyhow!("the key of {name} holds characters that cannot be sent"))?; h.set_sensitive(true); anyhow::Ok(h) };
    Ok(match (name, key) {
        (_, None) => req.header("x-keenable-title", "Rlight"), // calls without a key must name the program
        ("brave", Some(k)) => req.header("x-subscription-token", hide(k)?),
        ("tavily", Some(k)) => req.header("authorization", hide(&format!("Bearer {k}"))?),
        (_, Some(k)) => req.header("x-api-key", hide(k)?),
    }.build()?)
}
fn results(v: &Value) -> Option<Value> {
    let list = v["web"]["results"].as_array().or(v["results"].as_array())?;
    Some(list.iter().map(|r| {
        let mut text: Vec<&str> = ["description", "content", "text", "snippet"].iter().filter_map(|k| r[k].as_str()).collect();
        for k in ["extra_snippets", "excerpts"] { text.extend(r[k].as_array().into_iter().flatten().filter_map(Value::as_str)); }
        json!({ "title": r["title"], "url": r["url"], "text": text.join(" ").chars().take(500).collect::<String>() })
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requests_go_to_the_documented_addresses() {
        let http = reqwest::Client::new();
        let make = |name: &str, key: Option<&str>| request(&http, name, ENGINES.iter().find(|e| e.0 == name).unwrap().2, key, "a b").unwrap();
        for (name, header, url) in [("brave", "x-subscription-token", "https://api.search.brave.com/res/v1/web/search?q=a+b&count=10&text_decorations=false"), ("tavily", "authorization", "https://api.tavily.com/search"),
            ("exa", "x-api-key", "https://api.exa.ai/search"), ("parallel", "x-api-key", "https://api.parallel.ai/v1/search"), ("keenable", "x-api-key", "https://api.keenable.ai/v1/search")] {
            let r = make(name, Some("secret"));
            assert_eq!(r.url().as_str(), url);
            assert!(r.headers()[header].is_sensitive() && !format!("{r:?}").contains("secret"), "{name}");
        }
        let open = make("keenable", None);
        assert_eq!((open.url().as_str(), &open.headers()["x-keenable-title"]), ("https://api.keenable.ai/v1/search/public", &reqwest::header::HeaderValue::from_static("Rlight")));
    }
    #[test]
    fn reads_every_result_shape() {
        let want = json!([{ "title": "t", "url": "u", "text": "x" }]);
        for v in [json!({ "web": { "results": [{ "title": "t", "url": "u", "description": "x" }] } }), json!({ "results": [{ "title": "t", "url": "u", "content": "x" }] }),
            json!({ "results": [{ "title": "t", "url": "u", "text": "x" }] }), json!({ "results": [{ "title": "t", "url": "u", "excerpts": ["x"] }] }), json!({ "results": [{ "title": "t", "url": "u", "snippet": "x" }] })] { assert_eq!(results(&v).unwrap(), want); }
        assert!(results(&json!({ "error": 1 })).is_none());
        assert!(set_engine("nope").unwrap_err().to_string().contains("not supported"));
    }
}
