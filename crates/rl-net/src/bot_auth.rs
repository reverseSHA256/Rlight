//! Web Bot Auth: HTTP Message Signatures (RFC 9421) that tell a site which bot is calling.
use crate::NetError;
use base64::{Engine, engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL}};
use reqwest::header::{HeaderMap, HeaderValue};
use rustls::{SignatureScheme, crypto::{SecureRandom, aws_lc_rs::{default_provider, sign::any_eddsa_type}}, pki_types::{PrivatePkcs8KeyDer, pem::PemObject}};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::{SystemTime, UNIX_EPOCH}};
use url::Url;

#[derive(Clone, Debug)]
pub struct BotAuth {
    /// Ed25519 private key, PKCS#8 in PEM.
    pub key_file: PathBuf,
    /// Only compared with the key: the id that is sent is always its JWK thumbprint.
    pub key_id: Option<String>,
    /// Host that serves the key directory; None = no Signature-Agent header.
    pub domain: Option<String>,
    /// Signature-Agent as a dictionary (newest draft) instead of a string.
    pub dictionary: bool,
}

const LABEL: &str = "sig1";
const LIFE: u64 = 60; // seconds; short, because a captured signature can be replayed to the same host until then

struct Agent { header: HeaderValue, component: String, value: String }
/// Holds the private key: do not derive Debug.
pub(crate) struct Signer { key: Box<dyn rustls::sign::Signer>, id: String, agent: Option<Agent>, random: &'static dyn SecureRandom }
impl Signer {
    pub fn new(o: &BotAuth) -> anyhow::Result<Self> {
        let file = o.key_file.display();
        let pem = std::fs::read(&o.key_file).map_err(|e| anyhow::anyhow!("Web Bot Auth key file {file}: {e}"))?;
        let agent = o.domain.as_deref().map(origin).transpose()?.map(|a| (a, o.dictionary.then_some(LABEL)));
        let s = Self::from_pem(&pem, agent).map_err(|e| anyhow::anyhow!("Web Bot Auth key file {file}: {e}"))?;
        if let Some(k) = &o.key_id { anyhow::ensure!(*k == s.id, "Web Bot Auth key id \"{k}\" does not belong to the key in {file}, whose JWK thumbprint is {}", s.id) }
        Ok(s)
    }
    /// `agent`: origin of the key directory, and the member name when it is sent as a dictionary.
    fn from_pem(pem: &[u8], agent: Option<(String, Option<&str>)>) -> anyhow::Result<Self> {
        let bad = || anyhow::anyhow!("no Ed25519 private key in PEM form (PKCS#8, \"BEGIN PRIVATE KEY\") in it");
        let der = PrivatePkcs8KeyDer::from_pem_slice(pem).map_err(|_| bad())?;
        let key = any_eddsa_type(&der).map_err(|_| bad())?;
        // The last 32 bytes of the public key's DER form are the key itself.
        let public = key.public_key().and_then(|k| k.last_chunk::<32>().copied()).ok_or_else(bad)?;
        let id = B64URL.encode(Sha256::digest(format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#, B64URL.encode(public))));
        let agent = agent.map(|(url, member)| {
            let value = format!("\"{url}\"");
            let (header, component) = match member { Some(m) => (format!("{m}={value}"), format!("\"signature-agent\";key=\"{m}\"")), None => (value.clone(), "\"signature-agent\"".into()) };
            Ok::<_, anyhow::Error>(Agent { header: HeaderValue::from_str(&header)?, component, value })
        }).transpose()?;
        Ok(Self { key: key.choose_scheme(&[SignatureScheme::ED25519]).ok_or_else(bad)?, id, agent, random: default_provider().secure_random })
    }
    /// The signature parameters, and the text to sign (RFC 9421, 2.5).
    fn base(&self, authority: &str, created: u64, expires: u64, nonce: &str) -> (String, String) {
        let (parts, line) = match &self.agent {
            Some(a) => (format!("\"@authority\" {}", a.component), format!("{}: {}\n", a.component, a.value)),
            None => ("\"@authority\"".into(), String::new()),
        };
        let params = format!("({parts});created={created};keyid=\"{}\";alg=\"ed25519\";expires={expires};nonce=\"{nonce}\";tag=\"web-bot-auth\"", self.id);
        let base = format!("\"@authority\": {authority}\n{line}\"@signature-params\": {params}");
        (params, base)
    }
    /// Values of Signature-Input and Signature.
    fn sign_at(&self, label: &str, authority: &str, created: u64, expires: u64, nonce: &str) -> anyhow::Result<(String, String)> {
        let (params, base) = self.base(authority, created, expires, nonce);
        let signature = self.key.sign(base.as_bytes())?;
        Ok((format!("{label}={params}"), format!("{label}=:{}:", B64.encode(signature))))
    }
    /// Puts the three headers on a request, in place of any that are there.
    pub fn sign(&self, h: &mut HeaderMap, url: &Url) -> Result<(), NetError> {
        let failed = || NetError::Protocol("the request could not be signed".into());
        let mut nonce = [0; 64];
        self.random.fill(&mut nonce).map_err(|_| failed())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| failed())?.as_secs();
        let (input, signature) = self.sign_at(LABEL, &authority(h, url), now, now + LIFE, &B64URL.encode(nonce)).map_err(|_| failed())?;
        h.remove("signature-agent");
        if let Some(a) = &self.agent { h.insert("signature-agent", a.header.clone()); }
        h.insert("signature-input", HeaderValue::from_str(&input).map_err(|_| failed())?);
        h.insert("signature", HeaderValue::from_str(&signature).map_err(|_| failed())?);
        Ok(())
    }
}

/// `@authority` (RFC 9421, 2.2.3): lower case, without the default port. A Host header set by the caller counts, as the server sees that one.
fn authority(h: &HeaderMap, url: &Url) -> String {
    let own = h.get("host").and_then(|v| v.to_str().ok()).and_then(|v| Url::parse(&format!("{}://{v}/", url.scheme())).ok());
    let u = own.as_ref().unwrap_or(url);
    let host = u.host_str().unwrap_or("");
    match u.port() { Some(p) => format!("{host}:{p}"), None => host.to_string() }
}
/// "bot.example" or "https://bot.example" -> "https://bot.example"
fn origin(domain: &str) -> anyhow::Result<String> {
    let bad = || anyhow::anyhow!("Web Bot Auth domain \"{domain}\": give a host name such as bot.example; its key directory is read over https");
    let u = Url::parse(&if domain.contains("://") { domain.to_string() } else { format!("https://{domain}") }).map_err(|_| bad())?;
    let origin = u.origin().ascii_serialization();
    if u.scheme() != "https" || u.as_str() != format!("{origin}/") { return Err(bad()) }
    Ok(origin)
}

#[cfg(test)]
mod tests {
    use super::*;
    // Key from RFC 9421 B.1.4; the vectors are from A.2 of draft-meunier-web-bot-auth-architecture-05.
    const KEY: &str = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIJ+DYvh6SEqVTm50DFtMDoQikTmiCqirVv9mWG9qfSnF\n-----END PRIVATE KEY-----\n";
    const ID: &str = "poqkLGiymh_W0uP6PZFw-dvez3QJT5SolqXBCW38r0U";
    const AGENT: &str = "https://signature-agent.test";
    fn check(agent: Option<(String, Option<&str>)>, label: &str, parts: &str, expires: u64, nonce: &str, signature: &str) {
        let s = Signer::from_pem(KEY.as_bytes(), agent).unwrap();
        let (i, v) = s.sign_at(label, "example.com", 1735689600, expires, nonce).unwrap();
        assert_eq!(i, format!("{label}=({parts});created=1735689600;keyid=\"{ID}\";alg=\"ed25519\";expires={expires};nonce=\"{nonce}\";tag=\"web-bot-auth\""));
        assert_eq!(v, format!("{label}=:{signature}:"));
    }
    #[test]
    fn draft_vector_without_agent() {
        check(None, "sig1", "\"@authority\"", 4889289600, "g0iqFa9e1ffijlyOScDkXpfSmTbYpRNSGPJrQ1It20ahwgzB3jOUcdgLgFxUg7RMtW4V8IILaKKtA+YuSyIgJQ==",
            "FFASViSdcgsyaqqYiCnkHreeZzbNKcTzDvZC5uVlP/dn9IbWj8j0o4wKFTH3rBnUiSUBduwm1Gp5VlIPCp01Ag==");
    }
    // The signature printed in A.2.2 was made over the URL without its quotes. That contradicts the signature base printed next to it
    // and RFC 9421, 2.1.2 (members are serialized as structured fields), so the base is what this compares.
    #[test]
    fn draft_base_with_agent_dictionary() {
        let nonce = "XeP72svPKNiGEg3aDE7WJuTpN69H08oMFqC8NLFy1MptpENAT3WZTYwK+MYdsFMlaqHCJGo9ZAhqer1NWY9Epg==";
        let s = Signer::from_pem(KEY.as_bytes(), Some((AGENT.into(), Some("agent2")))).unwrap();
        assert_eq!(s.agent.as_ref().unwrap().header, "agent2=\"https://signature-agent.test\"");
        assert_eq!(s.base("example.com", 1735689600, 4889289600, nonce).1, format!("\"@authority\": example.com\n\"signature-agent\";key=\"agent2\": \"https://signature-agent.test\"\n\
            \"@signature-params\": (\"@authority\" \"signature-agent\";key=\"agent2\");created=1735689600;keyid=\"{ID}\";alg=\"ed25519\";expires=4889289600;nonce=\"{nonce}\";tag=\"web-bot-auth\""));
    }
    #[test]
    fn draft_vector_with_agent_string() {
        check(Some((AGENT.into(), None)), "sig2", "\"@authority\" \"signature-agent\"", 1735693200, "e8N7S2MFd/qrd6T2R3tdfAuuANngKI7LFtKYI/vowzk4lAZYadIX6wW25MwG7DCT9RUKAJ0qVkU0mEeLElW1qg==",
            "jdq0SqOwHdyHr9+r5jw3iYZH6aNGKijYp/EstF4RQTQdi5N5YYKrD+mCT1HA1nZDsi6nJKuHxUi/5Syp3rLWBA==");
    }
    #[test]
    fn key_id_is_the_thumbprint() { assert_eq!(Signer::from_pem(KEY.as_bytes(), None).unwrap().id, ID) }

    fn sent(url: &str, set: &[(&'static str, &'static str)]) -> HeaderMap {
        let s = Signer::from_pem(KEY.as_bytes(), Some((AGENT.into(), None))).unwrap();
        let mut h = HeaderMap::new();
        for (k, v) in set { h.insert(*k, HeaderValue::from_static(v)); }
        s.sign(&mut h, &Url::parse(url).unwrap()).unwrap();
        h
    }
    fn param(h: &HeaderMap, name: &str) -> String {
        let i = h["signature-input"].to_str().unwrap().split_once(&format!(";{name}=")).unwrap().1.to_string();
        i.split(';').next().unwrap().trim_matches('"').to_string()
    }
    #[test]
    fn every_request_gets_a_short_life_and_its_own_nonce() {
        let (a, b) = (sent("https://a.test/", &[]), sent("https://a.test/", &[]));
        assert_eq!(param(&a, "expires").parse::<u64>().unwrap() - param(&a, "created").parse::<u64>().unwrap(), 60);
        assert!(param(&a, "nonce") != param(&b, "nonce") && param(&a, "nonce").len() == 86 && a["signature"] != b["signature"]);
        assert_eq!(a["signature-agent"], "\"https://signature-agent.test\"");
    }
    #[test]
    fn headers_of_a_page_cannot_replace_the_signature() {
        let h = sent("https://a.test/", &[("signature", "x"), ("signature-input", "y"), ("signature-agent", "z")]);
        assert!(["signature", "signature-input", "signature-agent"].iter().all(|k| h.get_all(*k).iter().count() == 1 && h[*k].len() > 1));
    }
    #[test]
    fn authority_is_lower_case_without_the_default_port() {
        let a = |u: &str, h: Option<&'static str>| { let mut m = HeaderMap::new(); if let Some(h) = h { m.insert("host", HeaderValue::from_static(h)); } authority(&m, &Url::parse(u).unwrap()) };
        assert_eq!(a("https://EXAMPLE.com:443/x", None), "example.com");
        assert_eq!(a("http://example.com:8080/", None), "example.com:8080");
        assert_eq!(a("http://[::1]:81/", None), "[::1]:81");
        assert_eq!(a("http://127.0.0.1:81/", Some("Shop.example:80")), "shop.example");
    }
    #[test]
    fn domains() {
        for s in ["bot.example", "https://bot.example", "https://bot.example/"] { assert_eq!(origin(s).unwrap(), "https://bot.example") }
        for s in ["", "http://bot.example", "bot.example/x", "https://u@bot.example", "bot.example?q", "a b"] { assert!(origin(s).is_err(), "{s}") }
    }
    #[test]
    fn wrong_keys_are_errors_that_do_not_show_the_key() {
        for k in ["", "MC4CAQAwBQYDK2VwBCIEIJ", "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEIJ+D\n-----END PRIVATE KEY-----\n"] {
            let e = Signer::from_pem(k.as_bytes(), None).err().expect("must fail").to_string();
            assert!(e.contains("Ed25519") && !e.contains("MC4C"), "{e}");
        }
    }
}
