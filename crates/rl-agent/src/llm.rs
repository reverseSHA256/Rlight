//! LLM providers and the OpenAI chat format, which most services speak. The other formats have their own files:
//! `anthropic`, `responses` (OpenAI), `gemini`. `vertex` adds addresses and logins of Google Cloud.
//! Keys come from the environment, live in memory only and are cut out of error texts.
use crate::{anthropic, attach, gemini, responses, vertex::{self, Vertex}};
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wire { Anthropic, /** chat completions */ OpenAi, /** OpenAI Responses */ Responses, Gemini }
#[derive(Debug)]
pub struct Provider {
    pub name: &'static str,
    pub model: &'static str, // default model; "" = first one the server lists
    pub keys: &'static [&'static str], // environment variables, first set one wins
    pub local: bool, // runs on this computer: a key is optional, and a set key does not choose it
    pub base_env: &'static str,
    pub base: &'static str,
    pub wire: Wire,
}
/// The one table of providers and default models, in detection order.
pub static PROVIDERS: &[Provider] = &[
    Provider { name: "anthropic", model: "claude-opus-5-6", keys: &["ANTHROPIC_API_KEY"], local: false, base_env: "ANTHROPIC_BASE_URL", base: "https://api.anthropic.com", wire: Wire::Anthropic },
    Provider { name: "openai", model: "gpt-6.2-sol", keys: &["OPENAI_API_KEY"], local: false, base_env: "OPENAI_BASE_URL", base: "https://api.openai.com/v1", wire: Wire::Responses },
    Provider { name: "gemini", model: "gemini-flash-latest", keys: &["GEMINI_API_KEY", "GOOGLE_API_KEY"], local: false, base_env: "GEMINI_BASE_URL", base: "https://generativelanguage.googleapis.com/v1beta", wire: Wire::Gemini },
    // Gemini and Claude models. `vertex.rs` has the other ways to log in; the base is the host without a path
    Provider { name: "vertex", model: "gemini-3.8-flash", keys: &["VERTEX_API_KEY", "VERTEX_ACCESS_TOKEN", "GOOGLE_ACCESS_TOKEN"], local: false, base_env: "VERTEX_BASE_URL", base: "", wire: Wire::Gemini },
    Provider { name: "mistral", model: "mistral-large-latest", keys: &["MISTRAL_API_KEY"], local: false, base_env: "MISTRAL_BASE_URL", base: "https://api.mistral.ai/v1", wire: Wire::OpenAi },
    Provider { name: "openrouter", model: "openrouter/auto", keys: &["OPENROUTER_API_KEY"], local: false, base_env: "OPENROUTER_BASE_URL", base: "https://openrouter.ai/api/v1", wire: Wire::OpenAi },
    Provider { name: "vercel", model: "openai/gpt-5.2", keys: &["AI_GATEWAY_API_KEY", "VERCEL_OIDC_TOKEN"], local: false, base_env: "AI_GATEWAY_BASE_URL", base: "https://ai-gateway.vercel.sh/v1", wire: Wire::OpenAi },
    Provider { name: "huggingface", model: "openai/gpt-oss-120b", keys: &["HF_TOKEN", "HUGGINGFACE_API_KEY"], local: false, base_env: "HF_BASE_URL", base: "https://router.huggingface.co/v1", wire: Wire::OpenAi },
    Provider { name: "ollama", model: "", keys: &[], local: true, base_env: "OLLAMA_HOST", base: "http://localhost:11434/v1", wire: Wire::OpenAi },
    Provider { name: "llmd", model: "", keys: &[], local: true, base_env: "LLMD_BASE_URL", base: "http://localhost:8000/v1", wire: Wire::OpenAi },
    Provider { name: "llamacpp", model: "", keys: &["LLAMA_API_KEY"], local: true, base_env: "LLAMACPP_BASE_URL", base: "http://localhost:9931/v1", wire: Wire::OpenAi },
];
pub fn provider_names() -> Vec<&'static str> { PROVIDERS.iter().map(|p| p.name).collect() }

fn find(name: &str) -> Result<&'static Provider> {
    let n = match name.to_ascii_lowercase().as_str() {
        "claude" => "anthropic".to_string(), "google" => "gemini".into(), "hf" | "hugging-face" => "huggingface".into(),
        "llama.cpp" | "llama-cpp" | "llama_cpp" => "llamacpp".into(), "vercel-ai-gateway" => "vercel".into(),
        "chatgpt" | "codex" => bail!("signing in with a ChatGPT subscription is not supported; set OPENAI_API_KEY and use provider openai"),
        o => o.to_string(),
    };
    PROVIDERS.iter().find(|p| p.name == n).ok_or_else(|| anyhow!("unknown provider \"{name}\"; known: {}", provider_names().join(", ")))
}
type Env<'a> = &'a dyn Fn(&str) -> Option<String>;
fn system_env(k: &str) -> Option<String> { std::env::var(k).ok().filter(|v| !v.trim().is_empty()) }

/// Provider, key and base URL, from an explicit name or from what the environment holds.
fn resolve(name: Option<&str>, base_url: Option<&str>, env: Env) -> Result<(&'static Provider, Option<String>, String)> {
    let key = |p: &Provider| p.keys.iter().find_map(|k| env(k)).map(|k| k.trim().to_string());
    let p = match name {
        Some(n) => find(n)?,
        None if base_url.is_some() => find("openai")?,
        // The switch of Google's own libraries: its keys and projects are meant for Vertex
        None if env("GOOGLE_GENAI_USE_VERTEXAI").is_some_and(|v| matches!(v.trim(), "1" | "true" | "True")) && ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"].iter().all(|k| env(k).is_none()) => find("vertex")?,
        // A base URL alone is enough: local and self-hosted servers need no key
        None => PROVIDERS.iter().find(|p| (!p.local && key(p).is_some()) || (p.name != "anthropic" && env(p.base_env).is_some())).ok_or_else(|| anyhow!(
            "no LLM provider found. Set one of {}, or OLLAMA_HOST / LLAMACPP_BASE_URL for a local server",
            PROVIDERS.iter().filter(|p| !p.local).filter_map(|p| p.keys.first().copied()).collect::<Vec<_>>().join(", ")))?,
    };
    let custom = base_url.map(str::to_string).or_else(|| env(p.base_env)).map(|b| clean_base(p.name, &b));
    let key = key(p).filter(|_| p.name != "vertex");
    if p.name != "vertex" && key.is_none() && custom.is_none() && !p.local { bail!("provider {} needs {}", p.name, p.keys.join(" or ")); }
    let base = match custom {
        Some(b) => b,
        // Vertex picks the host by region
        None if p.name == "vertex" => return Ok((p, None, String::new())),
        None => p.base.to_string(),
    };
    url::Url::parse(&base).with_context(|| format!("the base URL of {} is not valid", p.name))?;
    Ok((p, key, base))
}
fn clean_base(name: &str, b: &str) -> String {
    let b = b.trim().trim_end_matches('/');
    if name == "gemini" { return b.trim_end_matches("/openai").to_string(); } // the address used before the native format
    if name != "ollama" { return b.to_string(); }
    // OLLAMA_HOST is often just host or host:port, and often the listen address
    let b = if b.contains("://") { b.to_string() } else if b.starts_with(':') { format!("http://127.0.0.1{b}") } else { format!("http://{b}") };
    let Ok(mut u) = url::Url::parse(&b) else { return b };
    if matches!(u.host_str(), Some("0.0.0.0" | "[::]")) { let _ = u.set_host(Some("127.0.0.1")); }
    if u.port().is_none() && u.scheme() == "http" { let _ = u.set_port(Some(11434)); }
    let b = u.as_str().trim_end_matches('/').to_string();
    if b.ends_with("/v1") { b } else { format!("{b}/v1") }
}

#[derive(Clone, Default)]
pub struct Tuning {
    pub system: Option<String>, // added to the built-in instructions
    pub temperature: Option<f64>,
    pub effort: Option<String>, // low, medium, high ...; sent as it is, the provider decides what it accepts
    pub stream: bool,
    /// Called with pieces of the answer while they arrive (stream only)
    pub on_text: Option<Arc<dyn Fn(&str) + Send + Sync>>,
}
/// Token counts. `input` holds everything the model read, `cached` the part of it that came from a cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Usage { pub input: u64, pub output: u64, pub cached: u64, pub requests: u64 }
impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, o: Usage) { self.input += o.input; self.output += o.output; self.cached += o.cached; self.requests += o.requests; }
}
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "tokens: {} in ({} cached), {} out, {} requests", self.input, self.cached, self.output, self.requests) }
}
fn read_usage(v: &Value) -> Usage {
    let (u, n) = (&v["usage"], |v: &Value| v.as_u64().unwrap_or(0));
    Usage { input: n(&u["prompt_tokens"]), output: n(&u["completion_tokens"]), cached: n(&u["prompt_tokens_details"]["cached_tokens"]), requests: 1 }
}

#[derive(Clone)]
pub struct Llm { provider: &'static Provider, wire: Wire, vertex: Option<Arc<Vertex>>, key: Option<String>, base: String, model: String, bill_to: Option<String>, http: reqwest::Client, pub tuning: Tuning }
impl std::fmt::Debug for Llm {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "Llm({}, {})", self.provider.name, self.model) }
}

pub(crate) struct ToolCall { pub id: String, pub name: String, pub args: Result<Value, String> }
pub(crate) struct Turn { pub text: String, pub calls: Vec<ToolCall>, /** goes back to the server unchanged */ pub message: Value, pub usage: Usage }
/// What a tool gave back. Gemini matches it by id and name, the others by id.
pub(crate) struct ToolResult { pub id: String, pub name: String, pub text: String, pub failed: bool }
/// Puts a streamed answer together again in the shape of a plain one.
pub(crate) trait Stream: Send {
    /// Take one event; returns new answer text.
    fn add(&mut self, v: &Value) -> Result<String, String>;
    fn ended(&self) -> bool;
    fn finish(self: Box<Self>) -> Value;
}
pub(crate) struct Tool { pub name: &'static str, pub description: &'static str, pub schema: Value }

impl Llm {
    /// `provider` None = detect from the environment, or OpenAI compatible when a base URL is given;
    /// `model` None = the default from the table, or for another base URL the first model it lists.
    pub async fn connect(provider: Option<&str>, model: Option<&str>, base_url: Option<&str>) -> Result<Llm> {
        let found = resolve(provider, base_url, &system_env);
        let (provider, key, base) = match found {
            // llama.cpp has no fixed port, so its address is looked for unless it is given
            Ok((p, ..)) if p.name == "llamacpp" && base_url.is_none() && system_env(p.base_env).is_none() => find_llama().await
                .ok_or_else(|| anyhow!("no llama.cpp server answers on port {}; start llama-server or set LLAMACPP_BASE_URL", llama_ports(&system_env).iter().map(u16::to_string).collect::<Vec<_>>().join(" or ")))?,
            Err(e) if provider.is_none() && base_url.is_none() => match find_local().await { Some(l) => l, None => return Err(e) },
            r => r?,
        };
        let http = rl_net::build_client(|| Ok(client(&base).connect_timeout(Duration::from_secs(15)).timeout(Duration::from_secs(600))))?;
        let bill_to = if provider.name == "huggingface" { system_env("HF_BILL_TO") } else { None };
        let vertex = if provider.name == "vertex" { Some(Arc::new(Vertex::from_env(&system_env, Some(base.as_str()).filter(|b| !b.is_empty()))?)) } else { None };
        let wire = wire_of(provider, &base, system_env("OPENAI_WIRE_API").as_deref())?;
        let mut llm = Llm { provider, wire, vertex, key, base, model: String::new(), bill_to, http, tuning: Tuning::default() };
        // The default model of OpenAI means nothing to a compatible server
        let foreign = provider.name == "openai" && llm.base != provider.base;
        llm.model = model.unwrap_or(if foreign { "" } else { provider.model }).to_string();
        if llm.model.is_empty() {
            llm.model = llm.first_model().await?;
        }
        Ok(llm)
    }
    pub fn provider(&self) -> &'static str { self.provider.name }
    pub fn model(&self) -> &str { &self.model }
    pub fn set_model(&mut self, m: &str) { self.model = m.to_string(); }

    /// Vertex serves Gemini and Claude models, each in its own format.
    fn wire(&self) -> Wire { if self.vertex.is_some() && vertex::is_claude(&self.model) { Wire::Anthropic } else { self.wire } }

    pub async fn models(&self) -> Result<Vec<String>> {
        let mut out: Vec<String> = vec![];
        let publishers: &[&str] = match &self.vertex { Some(v) if v.has_login() => &["google", "anthropic"], Some(_) => &["google"], None => &[""] };
        for publisher in publishers {
            let mut page = String::new();
            for _ in 0..50 {
                let next = if page.is_empty() { String::new() } else { format!("&pageToken={}", url::form_urlencoded::byte_serialize(page.as_bytes()).collect::<String>()) };
                let v = match (&self.vertex, self.wire) {
                    (Some(x), _) => { let r = self.http.get(x.list_url(publisher, &page)); self.send(match x.project() { Some(p) if x.has_login() => r.header("x-goog-user-project", p), _ => r }).await? }
                    (_, Wire::Anthropic) => self.send(self.http.get(format!("{}/v1/models?limit=1000", self.base))).await?,
                    (_, Wire::Gemini) => self.send(self.http.get(format!("{}/models?pageSize=1000{next}", self.base))).await?,
                    _ => self.send(self.http.get(format!("{}/models", self.base))).await?,
                };
                match (&self.vertex, self.wire) {
                    (Some(_), _) => out.extend(vertex::names(&v)),
                    (_, Wire::Gemini) => out.extend(v["models"].as_array().context("the provider sent no model list")?.iter()
                        .filter(|m| m["supportedGenerationMethods"].as_array().is_none_or(|a| a.iter().any(|x| x == "generateContent")))
                        .filter_map(|m| m["name"].as_str()).map(|n| n.trim_start_matches("models/").to_string())),
                    _ => out.extend(model_names(self.provider.name, &v).context("the provider sent no model list")?),
                }
                page = v["nextPageToken"].as_str().unwrap_or("").to_string();
                if page.is_empty() { break; }
            }
        }
        if !self.provider.local { out.sort(); }
        Ok(out)
    }
    /// The model a server without a default gets: one that is there, can use tools and runs on this computer.
    async fn first_model(&self) -> Result<String> {
        if self.provider.name == "ollama" {
            let root = self.base.trim_end_matches("/v1");
            // Only Ollama itself has these addresses, a compatible server behind the same setting does not
            if let Ok(v) = self.send(self.http.get(format!("{root}/api/tags"))).await {
                let all = v["models"].as_array().map(Vec::as_slice).unwrap_or_default();
                if all.is_empty() { bail!("Ollama has no models installed; get one with `ollama pull <model>`"); }
                // A model with a remote host runs in a cloud: never picked without being asked for
                for name in all.iter().filter(|m| m["remote_host"].as_str().is_none_or(str::is_empty)).filter_map(|m| m["name"].as_str()) {
                    let ask = self.http.post(format!("{root}/api/show")).header("content-type", "application/json").body(json!({ "model": name }).to_string());
                    if self.send(ask).await?["capabilities"].as_array().is_none_or(|c| c.iter().any(|c| c == "tools")) { return Ok(name.into()); }
                }
                bail!("none of the models installed in Ollama can use tools; get one that can with `ollama pull <model>`, or name one with --model");
            }
        }
        self.models().await?.into_iter().next().ok_or_else(|| anyhow!("{} serves no model that can be used", self.provider.name))
    }

    fn scrub(&self, s: String) -> String {
        let s = match &self.vertex { Some(v) => v.scrub(s), None => s };
        match &self.key { Some(k) if k.len() > 3 => s.replace(k.as_str(), "[key]"), _ => s }
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value> {
        let body = self.open(req).await?.text().await.map_err(|e| self.broken(e))?;
        serde_json::from_str(&body).with_context(|| format!("{} sent an answer that is not JSON", self.provider.name))
    }
    fn broken(&self, e: reqwest::Error) -> anyhow::Error { anyhow!("{} broke off the answer: {}", self.provider.name, self.scrub(e.to_string())) }
    /// Add the key or token. `fresh` = the server refused the last token.
    async fn sign(&self, req: reqwest::RequestBuilder, fresh: bool) -> Result<reqwest::RequestBuilder> {
        if let Some(v) = &self.vertex {
            if let Some(k) = v.api_key.as_ref().filter(|_| v.by_key(&self.model)) { return Ok(req.header("x-goog-api-key", secret(k)?)); }
            let token = v.token(&self.http, fresh).await.map_err(|e| anyhow!(self.scrub(format!("{e:#}"))))?;
            return Ok(req.header("authorization", secret(&format!("Bearer {token}"))?));
        }
        let req = match (&self.key, self.wire) {
            (Some(k), Wire::Anthropic) => req.header("x-api-key", secret(k)?),
            (Some(k), Wire::Gemini) => req.header("x-goog-api-key", secret(k)?),
            (Some(k), _) => req.header("authorization", secret(&format!("Bearer {k}"))?),
            _ => req,
        };
        let req = match &self.bill_to { Some(b) => req.header("x-hf-bill-to", b), None => req };
        Ok(if self.wire == Wire::Anthropic { req.header("anthropic-version", "2023-06-01") } else { req })
    }
    /// Send, repeat when the server is busy, and return a good response with its body unread.
    async fn open(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let (mut tries, mut fresh, mut renewed) = (0, false, false);
        loop {
            let r = self.sign(req.try_clone().context("request cannot be repeated")?, std::mem::take(&mut fresh)).await?.send().await
                .map_err(|e| anyhow!("cannot reach {}: {}", self.provider.name, self.scrub(format!("{:#}", anyhow::Error::from(e)))))?;
            let status = r.status().as_u16();
            if (200..300).contains(&status) { return Ok(r); }
            let header = |k: &str| r.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
            let (after, again) = (header("retry-after"), header("x-should-retry"));
            let body = r.text().await.map_err(|e| self.broken(e))?;
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let v = if v.is_array() { v[0].clone() } else { v };
            if status == 401 && !renewed && self.vertex.as_ref().is_some_and(|v| v.can_renew() && !v.by_key(&self.model)) { (fresh, renewed) = (true, true); continue; }
            let wait = wait_time(after.as_deref(), &v);
            if (status == 429 || status >= 500) && tries < 2 && wait.unwrap_or(0.0) <= 60.0 && again.as_deref() != Some("false") && !out_of_money(&v["error"]) {
                tries += 1;
                tokio::time::sleep(Duration::from_secs_f64(wait.unwrap_or(f64::from(1 << tries)))).await;
                continue;
            }
            let text = reason(&v).unwrap_or(body);
            let short: String = text.chars().take(500).collect();
            bail!("{} answered {status}: {}", self.provider.name, self.scrub(short));
        }
    }

    /// One model turn. `history` holds messages in this provider's own format and is not changed.
    pub(crate) async fn turn(&self, system: &str, history: &[Value], tools: &[Tool]) -> Result<Turn> {
        let (wire, (url, body)) = (self.wire(), self.request(system, history, tools)?);
        let req = self.http.post(url).header("content-type", "application/json").body(body.to_string());
        if !self.tuning.stream { return parse_turn(wire, &self.send(req).await?); }
        let mut r = self.open(req).await?;
        let (mut lines, mut done) = (SseLines::default(), false);
        let mut whole: Box<dyn Stream> = match wire { Wire::Anthropic => Box::<anthropic::Events>::default(), Wire::Responses => Box::<responses::Events>::default(), Wire::Gemini => Box::<gemini::Chunks>::default(), Wire::OpenAi => Box::<Assembled>::default() };
        while let Some(chunk) = r.chunk().await.map_err(|e| self.broken(e))? {
            for data in lines.push(&chunk) {
                if data == "[DONE]" { done = true; continue; }
                let v: Value = serde_json::from_str(&data).with_context(|| format!("{} sent a stream event that is not JSON", self.provider.name))?;
                if let Some(e) = v.get("error").filter(|e| !e.is_null()) { bail!("the provider failed: {}", self.scrub(e["message"].as_str().unwrap_or("no reason given").into())); }
                let text = whole.add(&v).map_err(|e| anyhow!(self.scrub(e)))?;
                if let (Some(f), false) = (&self.tuning.on_text, text.is_empty()) { f(&text); }
            }
        }
        if !done && !whole.ended() { bail!("{} ended the stream before the answer was complete", self.provider.name); }
        parse_turn(wire, &whole.finish())
    }
    /// A user message with files: (name, bytes). Text goes in as text, everything else as base64.
    pub(crate) fn user_message(&self, text: &str, files: &[(String, Vec<u8>)]) -> Result<Value> {
        let wire = self.wire();
        if files.is_empty() && wire != Wire::Gemini { return Ok(json!({ "role": "user", "content": text })); }
        let mut parts = files.iter().map(|(name, bytes)| attach::part(self.provider.name, wire, name, bytes)).collect::<Result<Vec<_>>>()?;
        parts.push(attach::text_part(wire, text));
        Ok(if wire == Wire::Gemini { json!({ "role": "user", "parts": parts }) } else { json!({ "role": "user", "content": parts }) })
    }
    fn request(&self, system: &str, history: &[Value], tools: &[Tool]) -> Result<(String, Value)> {
        if let Some(level) = self.tuning.effort.as_deref() {
            let allowed = match self.wire() {
                Wire::Anthropic => &["low", "medium", "high", "xhigh", "max"][..],
                _ => &["none", "minimal", "low", "medium", "high", "xhigh", "max"][..],
            };
            if !allowed.contains(&level) { bail!("unknown effort {level:?} for {}. Choose {}", self.provider.name, allowed.join(", ")); }
        }
        let system = &match &self.tuning.system { Some(s) => format!("{system}\n\n{s}"), None => system.to_string() };
        let stream = self.tuning.stream;
        Ok(match self.wire() {
            Wire::Anthropic => {
                let mut body = anthropic::body(&self.model, system, history, tools, &self.tuning);
                let Some(v) = &self.vertex else { return Ok((format!("{}/v1/messages", self.base), body)) };
                body.as_object_mut().unwrap().shift_remove("model"); // the address names it
                body["anthropic_version"] = "vertex-2023-10-16".into();
                (v.url(&self.model, stream)?, body)
            }
            Wire::Responses => (format!("{}/responses", self.base), responses::body(&self.model, system, history, tools, &self.tuning)),
            Wire::Gemini => {
                let name = self.model.trim_start_matches("models/");
                let url = match &self.vertex { Some(v) => v.url(name, stream)?, None => format!("{}/models/{}:{}", self.base, plain_name(name)?, if stream { "streamGenerateContent?alt=sse" } else { "generateContent" }) };
                (url, gemini::body(name.rsplit('/').next().unwrap_or(name), system, history, tools, &self.tuning)?)
            }
            Wire::OpenAi => (format!("{}/chat/completions", self.base), self.chat(system, history, tools)),
        })
    }
    /// The body of a chat completions request.
    fn chat(&self, system: &str, history: &[Value], tools: &[Tool]) -> Value {
        let mut messages = vec![json!({ "role": "system", "content": system })];
        messages.extend_from_slice(history);
        trim_old(messages.iter_mut().filter(|m| m["role"] == "tool").map(|m| &mut m["content"]).collect());
        let mut body = json!({
            "model": self.model, "messages": messages,
            "tools": tools.iter().map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.schema } })).collect::<Vec<_>>(),
        });
        if let Some(t) = self.tuning.temperature { body["temperature"] = t.into(); }
        if let Some(e) = &self.tuning.effort { body["reasoning_effort"] = e.as_str().into(); }
        if self.tuning.stream { body["stream"] = true.into(); if self.provider.name != "mistral" { body["stream_options"] = json!({ "include_usage": true }); } }
        body
    }
    /// Tool results as history messages.
    pub(crate) fn results(&self, results: Vec<ToolResult>) -> Vec<Value> {
        match self.wire() {
            Wire::Anthropic => vec![anthropic::results(results)],
            Wire::Gemini => vec![gemini::results(results)],
            Wire::Responses => responses::results(results),
            Wire::OpenAi => results.into_iter().map(|r| json!({ "role": "tool", "tool_call_id": r.id, "content": r.text })).collect(),
        }
    }
}
/// OpenAI itself gets the Responses API: its newer models take tools only there. Other servers behind OPENAI_BASE_URL
/// mostly know chat completions alone. OPENAI_WIRE_API=responses|chat decides otherwise.
fn wire_of(p: &Provider, base: &str, wish: Option<&str>) -> Result<Wire> {
    if p.name != "openai" { return Ok(p.wire); }
    Ok(match wish.map(str::trim) {
        Some("responses") => Wire::Responses,
        Some("chat") => Wire::OpenAi,
        Some(o) => bail!("OPENAI_WIRE_API is \"{o}\"; it has to be responses or chat"),
        None if base == p.base => Wire::Responses,
        None => Wire::OpenAi,
    })
}
/// A name that goes into an address must not change the address.
pub(crate) fn plain_name(n: &str) -> Result<&str> {
    if n.is_empty() || n.contains("..") || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.@:".contains(&b)) { bail!("\"{n}\" is not a valid name"); }
    Ok(n)
}
/// Seconds the server asks to wait: the header, or the detail Google puts into the body.
fn wait_time(header: Option<&str>, body: &Value) -> Option<f64> {
    let delay = || body["error"]["details"].as_array()?.iter().find_map(|d| d["retryDelay"].as_str()?.strip_suffix('s')?.parse().ok());
    header.and_then(|h| h.trim().parse::<f64>().ok()).or_else(delay).filter(|s| s.is_finite() && *s >= 0.0)
}
/// Limits that a second try cannot get past.
fn out_of_money(e: &Value) -> bool {
    [&e["code"], &e["type"]].iter().filter_map(|c| c.as_str()).any(|c| c == "insufficient_quota" || c == "credit_balance_exhausted" || c.ends_with("spend_limit_exceeded") || c.ends_with("usage_limit_exceeded"))
}
pub(crate) fn append(to: &mut Value, more: &str) { match to { Value::String(s) => s.push_str(more), o => *o = more.into() } }
/// Arguments of a call, which the OpenAI formats send as JSON text.
pub(crate) fn arguments(v: &Value) -> Result<Value, String> {
    match v {
        Value::String(s) if s.trim().is_empty() => Ok(json!({})),
        Value::String(s) => serde_json::from_str(s).map_err(|e| format!("arguments are not valid JSON: {e}")),
        Value::Null => Ok(json!({})),
        o => Ok(o.clone()),
    }
}
/// Old page dumps are the bulk of a long chat and many models have small contexts, so all but the newest results are
/// dropped. Takes the texts of all results. Anthropic histories stay as they are: thinking blocks are tied to them.
pub(crate) fn trim_old(texts: Vec<&mut Value>) {
    const KEEP: usize = 200_000;
    let mut room = KEEP;
    for t in texts.into_iter().rev() {
        let n = t.as_str().map_or(0, str::len);
        if n > room && room < KEEP { *t = "[old page content removed; read the page again if needed]".into(); room = 0; } else { room = room.saturating_sub(n); }
    }
}
/// Server-sent events cut into their `data` payloads. Chunks may end anywhere, also inside a character.
#[derive(Default)]
struct SseLines { rest: Vec<u8> }
impl SseLines {
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.rest.extend_from_slice(chunk);
        let mut out = vec![];
        while let Some(end) = self.rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            if let Some(d) = String::from_utf8_lossy(&line).trim_end().strip_prefix("data:") { if !d.trim().is_empty() { out.push(d.trim().to_string()); } }
        }
        out
    }
}
/// A streamed chat completion. Slot 0 holds the answer text, tool calls start at 1.
#[derive(Default)]
struct Assembled { blocks: Vec<Value>, json: Vec<String>, stop: Value, usage: Value, details: Value, /** thoughts a gateway wants back with the tool results */ reasoning: Vec<Value>, ended: bool }
impl Assembled {
    /// Pieces of one thought carry the same type and index; encrypted ones arrive whole.
    fn reason(&mut self, piece: &Value) {
        let last = self.reasoning.last_mut().filter(|l| l["type"] == piece["type"] && l["index"] == piece["index"] && piece["type"] != "reasoning.encrypted");
        let (Some(last), Some(piece)) = (last, piece.as_object()) else { self.reasoning.push(piece.clone()); return };
        for (k, v) in piece.iter().filter(|(_, v)| !v.is_null()) {
            last[k] = match (k.as_str(), last[k].as_str(), v.as_str()) { ("text" | "summary", Some(a), Some(b)) => format!("{a}{b}").into(), _ => v.clone() };
        }
    }
    fn slot(&mut self, i: usize) -> usize {
        while self.blocks.len() <= i.min(1000) { self.blocks.push(Value::Null); self.json.push(String::new()); }
        i.min(1000)
    }
    fn json_text(&mut self) -> &mut String { let i = self.slot(0); &mut self.json[i] }
}
impl Stream for Assembled {
    fn add(&mut self, v: &Value) -> Result<String, String> {
        
        if v["usage"].is_object() { self.usage = v["usage"].clone(); }
        let c = &v["choices"][0];
        // Some servers never send [DONE]
        if c["finish_reason"].is_string() { self.stop = c["finish_reason"].clone(); self.ended = true; }
        let d = &c["delta"];
        let text = plain_text(&d["content"]); self.json_text().push_str(&text);
        for piece in d["reasoning_details"].as_array().into_iter().flatten() { self.reason(piece); }
        if let Some(s) = d["refusal"].as_str() { append(&mut self.details, s); }
        for call in d["tool_calls"].as_array().into_iter().flatten() {
            let last = self.blocks.len().max(2) - 1;
            let i = self.slot(call["index"].as_u64().map_or(last, |n| n as usize + 1));
            for (k, x) in call.as_object().into_iter().flatten().filter(|(k, x)| *k != "index" && *k != "function" && !x.is_null()) { self.blocks[i][k] = x.clone(); }
            if let Some(n) = call["function"]["name"].as_str().filter(|n| !n.is_empty()) { self.blocks[i]["function"]["name"] = n.into(); }
            if let Some(a) = call["function"]["arguments"].as_str() { self.json[i].push_str(a); }
        }
        Ok(text)
    }
    fn ended(&self) -> bool { self.ended }
    fn finish(mut self: Box<Self>) -> Value {
        let text = std::mem::take(self.json_text());
        let calls: Vec<Value> = self.blocks.into_iter().zip(self.json).skip(1).filter(|(b, _)| !b.is_null()).map(|(mut b, j)| { b["function"]["arguments"] = j.into(); b }).collect();
        json!({ "choices": [{ "finish_reason": self.stop, "message": { "content": text, "tool_calls": calls, "refusal": self.details, "reasoning_details": self.reasoning } }], "usage": self.usage })
    }
}
fn plain_text(content: &Value) -> String {
    match content { Value::String(s) => s.clone(), Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect(), _ => String::new() }
}
/// The words in an error answer. Every service puts them somewhere else.
pub(crate) fn reason(v: &Value) -> Option<String> {
    let v = if v.is_array() { &v[0] } else { v };
    let of = |v: &Value| v.as_str().map(str::to_string).or_else(|| {
        let l = v.as_array()?.iter().filter_map(|d| d["msg"].as_str()).collect::<Vec<_>>();
        (!l.is_empty()).then(|| l.join("; "))
    });
    [&v["error"]["message"], &v["error"]["detail"], &v["message"], &v["message"]["detail"], &v["detail"], &v["detail"]["error"], &v["error"]].into_iter().find_map(of)
}
/// Models from a list that an agent can use: they chat and take tools. A list that does not say so is left as it is.
fn model_names(provider: &str, v: &Value) -> Option<Vec<String>> {
    let has = |list: &Value, x: &str| list.as_array().is_none_or(|l| l.iter().any(|i| i == x));
    // Ollama sends null when nothing is installed
    let list = match v.get("data")? { Value::Null => &[][..], d => d.as_array()? };
    let mut fit: Vec<&Value> = list.iter().filter(|m| match provider {
        "mistral" => ["completion_chat", "function_calling"].iter().all(|c| m["capabilities"][c] != false),
        "huggingface" => m["providers"].as_array().is_none_or(|p| p.iter().any(|p| p["supports_tools"] != false)),
        "vercel" => m["type"].as_str().is_none_or(|t| t == "language") && has(&m["tags"], "tool-use") && !m["id"].as_str().is_some_and(|i| i.ends_with("-batch")),
        "openrouter" => has(&m["supported_parameters"], "tools"),
        "llamacpp" => has(&m["architecture"]["output_modalities"], "text"),
        _ => true,
    }).collect();
    // A llama.cpp router lists models it would have to load first
    if provider == "llamacpp" { fit.sort_by_key(|m| m["status"]["value"].as_str().is_some_and(|s| s != "loaded")); }
    Some(fit.iter().filter_map(|m| m["id"].as_str()).map(|s| s.trim_start_matches("models/").to_string()).collect())
}

/// Redirects are off: a key must never follow one to another host. A server on this computer is never asked through a proxy.
fn client(base: &str) -> reqwest::ClientBuilder {
    let c = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let here = url::Url::parse(base).is_ok_and(|u| match u.host() { Some(url::Host::Domain(d)) => d == "localhost", Some(url::Host::Ipv4(a)) => a.is_loopback(), Some(url::Host::Ipv6(a)) => a.is_loopback(), None => false });
    if here { c.no_proxy() } else { c }
}
/// The port llama-server was told to use, or its default now and before.
fn llama_ports(env: Env) -> Vec<u16> {
    env("LLAMA_ARG_PORT").and_then(|p| p.trim().parse().ok()).map_or_else(|| vec![9931, 8080], |p| vec![p])
}
/// Is this address answered, and by whom? Asked without a key: at this point the server is not known.
async fn asks(url: String) -> Option<reqwest::Response> { rl_net::build_client(|| Ok(client(&url).timeout(Duration::from_millis(1500)))).ok()?.get(url).send().await.ok() }
async fn find_llama() -> Option<(&'static Provider, Option<String>, String)> {
    for port in llama_ports(&system_env) {
        // The address is public and answers 503 while a model loads. Other servers use port 8080 too, so the name must fit.
        let Some(r) = asks(format!("http://127.0.0.1:{port}/health")).await else { continue };
        if r.headers().get("server").is_some_and(|s| s == "llama.cpp") { return resolve(Some("llamacpp"), Some(&format!("http://127.0.0.1:{port}/v1")), &system_env).ok(); }
    }
    None
}
/// No key and no address in the environment: a local server that runs is used, Ollama first.
async fn find_local() -> Option<(&'static Provider, Option<String>, String)> {
    if let Some(r) = asks("http://127.0.0.1:11434/api/tags".into()).await {
        let models: Value = serde_json::from_str(&r.text().await.ok()?).unwrap_or_default();
        if models["models"].as_array().is_some_and(|m| !m.is_empty()) { return resolve(Some("ollama"), None, &system_env).ok(); }
    }
    find_llama().await
}
fn secret(s: &str) -> Result<reqwest::header::HeaderValue> {
    let mut h = reqwest::header::HeaderValue::from_str(s).map_err(|_| anyhow!("the API key holds characters that cannot be sent"))?;
    h.set_sensitive(true);
    Ok(h)
}

fn parse_turn(wire: Wire, v: &Value) -> Result<Turn> {
    match wire { Wire::Anthropic => anthropic::parse(v), Wire::Responses => responses::parse(v), Wire::Gemini => gemini::parse(v), Wire::OpenAi => parse_chat(v) }
}
fn parse_chat(v: &Value) -> Result<Turn> {
    let choice = &v["choices"][0];
    match choice["finish_reason"].as_str().unwrap_or("") {
        "error" => bail!("the provider failed: {}", reason(choice).or_else(|| reason(v)).unwrap_or_else(|| "no reason given".into())),
        "length" | "model_length" => bail!("the model's answer was cut off at the length limit"),
        r if ["abort", "aborted", "cancelled", "canceled"].contains(&r) => bail!("the server stopped the answer before its end ({r})"),
        "content_filter" => bail!("the provider's content filter stopped the answer"),
        _ => {}
    }
    let m = choice["message"].as_object().ok_or_else(|| match v["error"]["message"].as_str() {
        Some(e) => anyhow!("the provider failed: {e}"), None => anyhow!("the model sent no message") })?;
    if let Some(r) = m.get("refusal").and_then(Value::as_str) { bail!("the model declined this request: {r}"); }
    let text = match m.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(|p| p["text"].as_str()).collect(),
        _ => String::new(),
    };
    let calls: Vec<ToolCall> = m.get("tool_calls").and_then(Value::as_array).into_iter().flatten().map(|c| {
        let f = &c["function"];
        ToolCall { id: c["id"].as_str().unwrap_or("").into(), name: f["name"].as_str().unwrap_or("").into(), args: arguments(&f["arguments"]) }
    }).collect();
    // Only fields servers accept back. Tool calls stay whole: Gemini keeps its thought signatures inside them.
    let mut message = json!({ "role": "assistant", "content": m.get("content").cloned().unwrap_or(Value::Null) });
    for k in ["tool_calls", "reasoning_details"] {
        if let Some(x) = m.get(k).filter(|x| x.as_array().is_some_and(|a| !a.is_empty())) { message[k] = x.clone(); }
    }
    if message["content"].is_null() { message["content"] = "".into(); }
    Ok(Turn { text, calls, message, usage: read_usage(v) })
}

/// Model names of one provider (None = detect).
pub async fn list_models(provider: Option<&str>, base_url: Option<&str>) -> Result<Vec<String>> {
    Llm::connect(provider, Some("unused"), base_url).await?.models().await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn with(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| vars.iter().find(|v| v.0 == k).map(|v| v.1.to_string())
    }
    #[test]
    fn detects_providers() {
        let (p, k, b) = resolve(None, None, &with(&[("OPENAI_BASE_URL", "http://127.0.0.1:9/v1/")])).unwrap();
        assert_eq!((p.name, k, b.as_str()), ("openai", None, "http://127.0.0.1:9/v1"));
        assert_eq!(resolve(None, None, &with(&[("GOOGLE_API_KEY", "k"), ("ANTHROPIC_API_KEY", "a")])).unwrap().0.name, "anthropic");
        assert_eq!(resolve(None, None, &with(&[("OLLAMA_HOST", "0.0.0.0")])).unwrap().2, "http://127.0.0.1:11434/v1");
        assert_eq!(resolve(None, None, &with(&[("VERTEX_API_KEY", "t")])).unwrap().0.name, "vertex");
        assert_eq!(resolve(None, None, &with(&[("GOOGLE_API_KEY", "t"), ("GOOGLE_GENAI_USE_VERTEXAI", "1")])).unwrap().0.name, "vertex");
        assert_eq!(resolve(Some("gemini"), Some("http://h/v1beta/openai/"), &with(&[])).unwrap().2, "http://h/v1beta");
        assert_eq!(resolve(None, Some("http://h/v1"), &with(&[("ANTHROPIC_API_KEY", "a")])).unwrap().0.name, "openai");
        assert!(resolve(None, None, &with(&[])).is_err());
        assert!(resolve(Some("mistral"), None, &with(&[])).unwrap_err().to_string().contains("MISTRAL_API_KEY"));
        assert!(resolve(Some("chatgpt"), None, &with(&[])).unwrap_err().to_string().contains("not supported"));
    }
    #[test]
    fn addresses_are_the_documented_ones() {
        let at = |n: &str, k: &'static str| { let env = move |v: &str| (v == k).then(|| "key".to_string()); resolve(None, None, &env).map(|r| { assert_eq!(r.0.name, n); r.2 }).unwrap() };
        assert_eq!(at("mistral", "MISTRAL_API_KEY"), "https://api.mistral.ai/v1");
        assert_eq!(at("openrouter", "OPENROUTER_API_KEY"), "https://openrouter.ai/api/v1");
        assert_eq!(at("vercel", "AI_GATEWAY_API_KEY"), "https://ai-gateway.vercel.sh/v1");
        assert_eq!(at("huggingface", "HF_TOKEN"), "https://router.huggingface.co/v1");
        // A key for a local server does not say that one is wanted
        assert!(resolve(None, None, &with(&[("LLAMA_API_KEY", "k")])).is_err());
        assert_eq!(resolve(Some("vercel"), None, &with(&[("VERCEL_OIDC_TOKEN", "o"), ("AI_GATEWAY_API_KEY", "k")])).unwrap().1.as_deref(), Some("k"));
    }
    #[test]
    fn local_addresses() {
        assert_eq!(clean_base("ollama", ":5000"), "http://127.0.0.1:5000/v1");
        assert_eq!(clean_base("ollama", "[::]:11434"), "http://127.0.0.1:11434/v1");
        assert_eq!(llama_ports(&with(&[])), [9931, 8080]);
        assert_eq!(llama_ports(&with(&[("LLAMA_ARG_PORT", "7000")])), [7000]);
    }
    #[test]
    fn model_lists_without_details_stay_whole() {
        let plain = json!({ "data": [{ "id": "a" }, { "id": "b" }] });
        for p in ["mistral", "huggingface", "vercel", "openrouter", "llamacpp", "ollama"] { assert_eq!(model_names(p, &plain).unwrap(), ["a", "b"], "{p}"); }
        assert!(model_names("ollama", &json!({ "data": null })).unwrap().is_empty());
        assert!(model_names("ollama", &json!({ "error": 1 })).is_none());
    }
    #[test]
    fn finds_the_words_of_an_error() {
        for v in [json!({ "error": { "message": "no" } }), json!([{ "error": { "message": "no" } }]), json!({ "error": "no" }), json!({ "message": "no" }), json!({ "detail": "no" }), json!({ "detail": { "error": "no" } }),
            json!({ "detail": [{ "msg": "no" }] }), json!({ "message": { "detail": [{ "msg": "no" }] } }), json!({ "error": { "code": "X", "detail": "no" } })] { assert_eq!(reason(&v).as_deref(), Some("no"), "{v}"); }
        assert_eq!(reason(&json!({ "x": 1 })), None);
    }
    #[test]
    fn keys_stay_out_of_texts() {
        let l = Llm { provider: &PROVIDERS[1], wire: Wire::Responses, vertex: None, bill_to: None, key: Some("sk-secret".into()), base: "http://x".into(), model: "m".into(), http: reqwest::Client::new(), tuning: Tuning::default() };
        assert!(!format!("{l:?}").contains("sk-secret"));
        assert_eq!(l.scrub("bad key sk-secret".into()), "bad key [key]");
        assert!(!l.request("s", &[], &[]).unwrap().1.to_string().contains("sk-secret"));
        assert!(!format!("{:?}", secret("sk-secret").unwrap()).contains("sk-secret"));
    }
    #[test]
    fn streams_split_inside_characters() {
        let mut l = SseLines::default();
        let bytes = "data: {\"é\":1}\r\n\n: ping\n".as_bytes();
        let got: Vec<String> = bytes.iter().flat_map(|b| l.push(&[*b])).collect();
        assert_eq!(got, ["{\"é\":1}"]);
    }
    #[test]
    fn old_results_are_dropped_first() {
        let mut m: Vec<Value> = (0..4).map(|i| json!({ "role": "tool", "tool_call_id": i, "content": "x".repeat(90_000) })).collect();
        trim_old(m.iter_mut().map(|m| &mut m["content"]).collect());
        let kept: Vec<bool> = m.iter().map(|m| m["content"].as_str().unwrap().len() == 90_000).collect();
        assert_eq!(kept, [false, false, true, true]);
    }
    #[tokio::test]
    async fn effort_is_validated_before_sending() {
        let mut l = Llm::connect(Some("anthropic"), Some("test"), Some("http://localhost")).await.unwrap();
        for level in ["none", "minimal", "typo"] {
            l.tuning.effort = Some(level.into());
            assert!(l.request("", &[], &[]).is_err());
        }
        l.tuning.effort = Some("medium".into());
        assert_eq!(l.request("", &[], &[]).unwrap().1["output_config"]["effort"], "medium");
    }
    #[test]
    fn openai_picks_its_api() {
        let (p, w) = (&PROVIDERS[1], |base: &str, wish| wire_of(&PROVIDERS[1], base, wish));
        assert_eq!(w(p.base, None).unwrap(), Wire::Responses);
        assert_eq!(w("http://x/v1", None).unwrap(), Wire::OpenAi);
        assert_eq!((w("http://x/v1", Some("responses")).unwrap(), w(p.base, Some("chat")).unwrap()), (Wire::Responses, Wire::OpenAi));
        assert!(w(p.base, Some("grpc")).is_err());
    }
    #[test]
    fn waits_as_long_as_the_server_says() {
        let google = json!({ "error": { "details": [{ "@type": "x" }, { "retryDelay": "1.5s" }] } });
        assert_eq!((wait_time(Some("7"), &google), wait_time(None, &google), wait_time(Some("soon"), &json!({}))), (Some(7.0), Some(1.5), None));
        assert!(out_of_money(&json!({ "code": "project_spend_limit_exceeded" })) && out_of_money(&json!({ "type": "insufficient_quota" })) && !out_of_money(&json!({ "code": "slow_down" })));
    }
    #[test]
    fn rejects_partial_chat_on_provider_error() {
        for message in [Value::Null, json!({"content": "partial"})] {
            let v = json!({"choices": [{"finish_reason": "error", "error": {"message": "disconnected"}, "message": message}]});
            assert_eq!(parse_chat(&v).err().unwrap().to_string(), "the provider failed: disconnected");
        }
    }
    #[test]
    fn reads_chat_completions() {
        let calls = json!([{ "id": "c", "type": "function", "function": { "name": "goto", "arguments": "{\"url\":\"u\"}" }, "extra_content": { "google": 1 } },
            { "id": "d", "type": "function", "function": { "name": "goto", "arguments": "{bad" } }]);
        let t = parse_chat(&json!({ "choices": [{ "finish_reason": "stop", "message": { "content": null, "tool_calls": calls, "audio": null } }] })).unwrap();
        assert_eq!(t.calls[0].args.as_ref().unwrap()["url"], "u");
        assert!(t.calls[1].args.is_err());
        assert_eq!(t.message, json!({ "role": "assistant", "content": "", "tool_calls": calls }));
        assert!(parse_chat(&json!({ "error": { "message": "x" } })).is_err());
    }
}
