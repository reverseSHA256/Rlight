//! Vertex AI: addresses, the model list and the ways to a Google Cloud token.
//! Order of the logins: a token in the environment, GOOGLE_APPLICATION_CREDENTIALS, the file of
//! `gcloud auth application-default login`, then `gcloud auth print-access-token`.
use anyhow::{Context as _, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, sync::Mutex, time::{Duration, Instant, SystemTime}};

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;
const TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const HOW: &str = "provider vertex found no Google Cloud login. Set GOOGLE_APPLICATION_CREDENTIALS to a key file, run `gcloud auth application-default login`, install and log in to gcloud, or set VERTEX_ACCESS_TOKEN or VERTEX_API_KEY";

enum Login {
    Token(String),
    User { id: String, secret: String, refresh: String, uri: String },
    Robot { email: String, key: Vec<u8>, key_id: Value, uri: String },
    Gcloud(PathBuf),
}
pub(crate) struct Vertex {
    root: String,
    place: String,
    project: Option<String>,
    login: Option<Login>,
    pub api_key: Option<String>,
    cache: tokio::sync::Mutex<Option<(String, Instant)>>,
    /// Everything that must not get into a message
    secrets: Mutex<Vec<String>>,
}
/// (publisher, model id) of a name such as gemini-3.8-flash, google/gemini-3.8-flash or publishers/anthropic/models/claude-opus-5-6.
fn split(model: &str) -> Result<(&str, &str)> {
    let m = model.trim_start_matches("publishers/");
    let (publisher, id) = m.split_once('/').map(|(p, id)| (p, id.trim_start_matches("models/"))).unwrap_or((if m.starts_with("claude") { "anthropic" } else { "google" }, m));
    if !matches!(publisher, "google" | "anthropic") { bail!("models of \"{publisher}\" on Vertex are not supported, only Gemini and Claude models"); }
    Ok((publisher, crate::llm::plain_name(id)?))
}
pub(crate) fn is_claude(model: &str) -> bool { split(model).is_ok_and(|m| m.0 == "anthropic") }

impl Vertex {
    pub fn from_env(env: Env, root: Option<&str>) -> Result<Vertex> {
        let token = ["VERTEX_ACCESS_TOKEN", "GOOGLE_ACCESS_TOKEN", "CLOUDSDK_AUTH_ACCESS_TOKEN"].iter().find_map(|k| env(k));
        let mut project = env("GOOGLE_CLOUD_PROJECT");
        // GOOGLE_API_KEY often belongs to the Gemini API, so it counts only when nothing points to a project
        let api_key = env("VERTEX_API_KEY").or_else(|| env("GOOGLE_API_KEY").filter(|_| project.is_none() && token.is_none())).map(|k| k.trim().to_string());
        let login = match token {
            Some(t) => Ok(Login::Token(t.trim().to_string())),
            None => find_login(env, &mut project),
        };
        let login = if api_key.is_some() { login.ok() } else { Some(login?) };
        if project.is_none() && api_key.is_none() { bail!("provider vertex needs GOOGLE_CLOUD_PROJECT"); }
        if let Some(p) = &project { crate::llm::plain_name(p).context("GOOGLE_CLOUD_PROJECT is not a project id")?; }
        let place = env("GOOGLE_CLOUD_LOCATION").unwrap_or_else(|| "global".into());
        crate::llm::plain_name(&place).context("GOOGLE_CLOUD_LOCATION is not a region")?;
        let root = root.map(str::to_string).unwrap_or_else(|| match place.as_str() {
            "global" => "https://aiplatform.googleapis.com".into(),
            "us" | "eu" => format!("https://aiplatform.{place}.rep.googleapis.com"),
            p => format!("https://{p}-aiplatform.googleapis.com"),
        });
        let mut secrets: Vec<String> = api_key.iter().cloned().collect();
        match &login { Some(Login::Token(t)) => secrets.push(t.clone()), Some(Login::User { secret, refresh, .. }) => secrets.extend([secret.clone(), refresh.clone()]), _ => {} }
        Ok(Vertex { root, place, project, login, api_key, cache: Default::default(), secrets: Mutex::new(secrets) })
    }
    pub fn scrub(&self, mut s: String) -> String {
        for k in self.secrets.lock().unwrap().iter().filter(|k| k.len() > 3) { s = s.replace(k.as_str(), "[key]"); }
        s
    }
    /// The API key works for Gemini models only, without a project in the address.
    pub fn by_key(&self, model: &str) -> bool { self.api_key.is_some() && !is_claude(model) }
    pub fn url(&self, model: &str, stream: bool) -> Result<String> {
        let (publisher, id) = split(model)?;
        let verb = match (publisher, stream) { ("anthropic", false) => "rawPredict", ("anthropic", true) => "streamRawPredict", (_, false) => "generateContent", _ => "streamGenerateContent?alt=sse" };
        if self.by_key(model) { return Ok(format!("{}/v1/publishers/{publisher}/models/{id}:{verb}", self.root)); }
        let project = self.project.as_deref().filter(|_| self.login.is_some()).context("Claude models on Vertex need GOOGLE_CLOUD_PROJECT and a Google Cloud login, an API key is not enough")?;
        Ok(format!("{}/v1/projects/{project}/locations/{}/publishers/{publisher}/models/{id}:{verb}", self.root, self.place))
    }
    /// Address of one page of the model list, and the project the call counts for.
    pub fn list_url(&self, publisher: &str, page: &str) -> String { format!("{}/v1beta1/publishers/{publisher}/models?pageSize=200{}", self.root, if page.is_empty() { String::new() } else { format!("&pageToken={}", url::form_urlencoded::byte_serialize(page.as_bytes()).collect::<String>()) }) }
    pub fn project(&self) -> Option<&str> { self.project.as_deref() }
    pub fn has_login(&self) -> bool { self.login.is_some() }
    /// A refused token can be replaced, unless it was given as it is.
    pub fn can_renew(&self) -> bool { !matches!(self.login, None | Some(Login::Token(_))) }

    /// A token for the next request; `fresh` drops the one in use.
    pub async fn token(&self, http: &reqwest::Client, fresh: bool) -> Result<String> {
        let login = self.login.as_ref().context(HOW)?;
        if let Login::Token(t) = login { return Ok(t.clone()); }
        let mut cache = self.cache.lock().await;
        if let Some((t, end)) = cache.as_ref().filter(|_| !fresh) { if Instant::now() < *end { return Ok(t.clone()); } }
        let (token, life) = match login {
            Login::Gcloud(program) => (gcloud(program).await?, 300),
            Login::User { id, secret, refresh, uri } => self.exchange(http, uri, &[("grant_type", "refresh_token"), ("client_id", id), ("client_secret", secret), ("refresh_token", refresh)]).await?,
            Login::Robot { email, key, key_id, uri } => {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?.as_secs();
                let jwt = signed(key, &json!({ "alg": "RS256", "typ": "JWT", "kid": key_id }), &json!({ "iss": email, "scope": "https://www.googleapis.com/auth/cloud-platform", "aud": uri, "iat": now, "exp": now + 3600 }))?;
                self.exchange(http, uri, &[("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"), ("assertion", &jwt)]).await?
            }
            Login::Token(_) => unreachable!(),
        };
        self.secrets.lock().unwrap().push(token.clone());
        *cache = Some((token.clone(), Instant::now() + Duration::from_secs(life)));
        Ok(token)
    }
    async fn exchange(&self, http: &reqwest::Client, uri: &str, form: &[(&str, &str)]) -> Result<(String, u64)> {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let r = http.post(uri).header("content-type", "application/x-www-form-urlencoded").body(body).timeout(Duration::from_secs(30)).send().await
            .map_err(|e| anyhow!("cannot get a Google Cloud token: {}", self.scrub(format!("{:#}", anyhow::Error::from(e)))))?;
        let status = r.status().as_u16();
        let text = r.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        match v["access_token"].as_str().filter(|_| status == 200) {
            Some(t) => Ok((t.to_string(), v["expires_in"].as_u64().unwrap_or(600).saturating_sub(60))),
            None => {
                let e = &v["error"];
                let why = [e.as_str().or(e["message"].as_str()), v["error_description"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(": ");
                bail!("Google Cloud gave no token, it answered {status}: {}", self.scrub(if why.is_empty() { "no reason given".into() } else { why.chars().take(300).collect() }))
            }
        }
    }
}

fn find_login(env: Env, project: &mut Option<String>) -> Result<Login> {
    if let Some(f) = env("GOOGLE_APPLICATION_CREDENTIALS") { return read_file(Path::new(&f), project); }
    let folder = env("CLOUDSDK_CONFIG").map(PathBuf::from).or_else(|| if cfg!(windows) { env("APPDATA").map(|d| Path::new(&d).join("gcloud")) } else { env("HOME").map(|d| Path::new(&d).join(".config/gcloud")) });
    if let Some(f) = folder.map(|d| d.join("application_default_credentials.json")).filter(|f| f.is_file()) { return read_file(&f, project); }
    let name = if cfg!(windows) { "gcloud.cmd" } else { "gcloud" };
    // Only absolute folders: a program in the current folder must not be started by accident
    let program = env("PATH").and_then(|p| std::env::split_paths(&p).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|f| f.is_file()));
    program.map(Login::Gcloud).context(HOW)
}
fn read_file(f: &Path, project: &mut Option<String>) -> Result<Login> {
    let text = std::fs::read_to_string(f).with_context(|| format!("cannot read the Google Cloud login {}", f.display()))?;
    // The text of the JSON error could show a part of the file
    let v: Value = serde_json::from_str(&text).map_err(|_| anyhow!("the Google Cloud login {} is not valid JSON", f.display()))?;
    let get = |k: &str| v[k].as_str().map(str::to_string).with_context(|| format!("the Google Cloud login {} has no {k}", f.display()));
    let uri = v["token_uri"].as_str().unwrap_or(TOKEN_URI).to_string();
    let u = url::Url::parse(&uri).with_context(|| format!("token_uri in {} is not valid", f.display()))?;
    let own = match u.host() { Some(url::Host::Ipv4(a)) => a.is_loopback(), Some(url::Host::Ipv6(a)) => a.is_loopback(), Some(url::Host::Domain(d)) => d == "localhost", None => false };
    if u.scheme() != "https" && !own { bail!("token_uri in {} has to use https", f.display()); }
    if project.is_none() { *project = v["project_id"].as_str().or(v["quota_project_id"].as_str()).map(str::to_string); }
    Ok(match v["type"].as_str().unwrap_or("") {
        "authorized_user" => Login::User { id: get("client_id")?, secret: get("client_secret")?, refresh: get("refresh_token")?, uri },
        "service_account" => {
            let key: String = get("private_key")?.lines().filter(|l| !l.starts_with("-----")).collect();
            Login::Robot { email: get("client_email")?, key: STANDARD.decode(key.trim()).map_err(|_| anyhow!("the private key in {} is not valid", f.display()))?, key_id: v["private_key_id"].clone(), uri }
        }
        o => bail!("Google Cloud logins of the type \"{o}\" are not supported; use a service account key, a user login or VERTEX_ACCESS_TOKEN"),
    })
}
async fn gcloud(program: &Path) -> Result<String> {
    let run = tokio::process::Command::new(program).args(["auth", "print-access-token"]).stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(Duration::from_secs(30), run).await.context("gcloud gave no token within 30 s")?.context("cannot start gcloud")?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || token.is_empty() || token.contains(char::is_whitespace) {
        bail!("`gcloud auth print-access-token` failed: {}", String::from_utf8_lossy(&out.stderr).trim().chars().take(300).collect::<String>());
    }
    Ok(token)
}
fn signed(key: &[u8], head: &Value, claims: &Value) -> Result<String> {
    use aws_lc_rs::{rand::SystemRandom, signature::{RSA_PKCS1_SHA256, RsaKeyPair}};
    let key = RsaKeyPair::from_pkcs8(key).map_err(|_| anyhow!("the private key of the service account cannot be used"))?;
    let text = format!("{}.{}", URL_SAFE_NO_PAD.encode(head.to_string()), URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut sig = vec![0; key.public_modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), text.as_bytes(), &mut sig).map_err(|_| anyhow!("cannot sign with the key of the service account"))?;
    Ok(format!("{text}.{}", URL_SAFE_NO_PAD.encode(sig)))
}
/// Names in one page of the publisher list: Gemini and Claude models, older Claude models with their date.
pub(crate) fn names(v: &Value) -> Vec<String> {
    v["publisherModels"].as_array().into_iter().flatten().filter_map(|m| {
        let id = m["name"].as_str()?.rsplit('/').next()?;
        let date = m["versionId"].as_str().filter(|d| id.starts_with("claude") && !id.contains('@') && d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()));
        (id.starts_with("gemini") || id.starts_with("claude")).then(|| date.map_or(id.to_string(), |d| format!("{id}@{d}")))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn with(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> { move |k| vars.iter().find(|v| v.0 == k).map(|v| v.1.to_string()) }
    #[test]
    fn addresses() {
        let v = |vars| Vertex::from_env(&with(vars), None).unwrap();
        let a = v(&[("GOOGLE_ACCESS_TOKEN", "t"), ("GOOGLE_CLOUD_PROJECT", "p")]);
        assert_eq!(a.url("gemini-x", true).unwrap(), "https://aiplatform.googleapis.com/v1/projects/p/locations/global/publishers/google/models/gemini-x:streamGenerateContent?alt=sse");
        assert_eq!(a.url("anthropic/claude-haiku-4-5@20251001", false).unwrap(), "https://aiplatform.googleapis.com/v1/projects/p/locations/global/publishers/anthropic/models/claude-haiku-4-5@20251001:rawPredict");
        assert!(a.url("meta/llama", false).is_err() && a.url("gemini/../x", false).is_err() && a.url("gemini-x?y", false).is_err());
        assert!(v(&[("GOOGLE_ACCESS_TOKEN", "t"), ("GOOGLE_CLOUD_PROJECT", "p"), ("GOOGLE_CLOUD_LOCATION", "eu")]).url("claude-x", true).unwrap().starts_with("https://aiplatform.eu.rep.googleapis.com/v1/projects/p/locations/eu/"));
        assert!(v(&[("GOOGLE_ACCESS_TOKEN", "t"), ("GOOGLE_CLOUD_PROJECT", "p"), ("GOOGLE_CLOUD_LOCATION", "us-east5")]).url("claude-x", true).unwrap().starts_with("https://us-east5-aiplatform.googleapis.com/"));
        let k = v(&[("VERTEX_API_KEY", "secret-k")]);
        assert_eq!(k.url("gemini-x", false).unwrap(), "https://aiplatform.googleapis.com/v1/publishers/google/models/gemini-x:generateContent");
        assert!(k.url("claude-x", false).unwrap_err().to_string().contains("GOOGLE_CLOUD_PROJECT"));
        assert_eq!(k.scrub("no secret-k here".into()), "no [key] here");
    }
    #[test]
    fn missing_logins_name_the_ways() {
        let e = |vars| Vertex::from_env(&with(vars), None).err().unwrap().to_string();
        assert!(e(&[("GOOGLE_CLOUD_PROJECT", "p")]).contains("gcloud auth application-default login"));
        assert!(e(&[("VERTEX_ACCESS_TOKEN", "t")]).contains("GOOGLE_CLOUD_PROJECT"));
        assert!(e(&[("VERTEX_ACCESS_TOKEN", "t"), ("GOOGLE_CLOUD_PROJECT", "p"), ("GOOGLE_CLOUD_LOCATION", "x.example.com/")]).contains("region"));
    }
    #[test]
    fn model_names() {
        let v = json!({ "publisherModels": [{ "name": "publishers/anthropic/models/claude-haiku-4-5", "versionId": "20251001" }, { "name": "publishers/google/models/gemini-x", "versionId": "001" }, { "name": "publishers/google/models/imagen-4" }] });
        assert_eq!(names(&v), ["claude-haiku-4-5@20251001", "gemini-x"]);
        assert!(is_claude("publishers/anthropic/models/claude-x") && is_claude("claude-x") && !is_claude("gemini-x"));
    }
}
