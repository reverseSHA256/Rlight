//! Recognises pages of bot protection services, so that a run reports them instead of passing them off as content.
//! Nothing here tries to get past them.

const BODY: &[(&str, &str)] = &[
    ("/cdn-cgi/challenge-platform/", "Cloudflare"), ("cf-chl-", "Cloudflare"), ("captcha-delivery.com", "DataDome"), ("px-captcha", "HUMAN (PerimeterX)"),
    ("_Incapsula_Resource", "Imperva"), ("sec-if-cpt-container", "Akamai"), ("errors.edgesuite.net", "Akamai"), ("awsWafCookieDomainList", "AWS WAF"),
    ("/_sec/cp_challenge/", "Akamai"), ("kpsdk", "Kasada"),
];
/// Name of the service, from the response headers alone.
pub fn from_headers(status: u16, headers: &[(String, String)]) -> Option<&'static str> {
    let get = |k: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(k)).map(|h| h.1.as_str());
    if get("cf-mitigated") == Some("challenge") { return Some("Cloudflare") }
    if get("x-vercel-mitigated") == Some("challenge") { return Some("Vercel") }
    if matches!(get("x-amzn-waf-action"), Some("challenge" | "captcha")) { return Some("AWS WAF") }
    if status == 403 && get("x-datadome").is_some() { return Some("DataDome") }
    if status == 429 && get("x-kpsdk-ct").is_some() { return Some("Kasada") }
    None
}
/// Pages with these answers are worth a look at their body; normal pages cost nothing.
pub fn suspicious(status: u16, headers: &[(String, String)]) -> bool {
    matches!(status, 202 | 401 | 403 | 405 | 429 | 503) || headers.iter().any(|h| h.0.eq_ignore_ascii_case("x-iinfo"))
}
/// `status` keeps ordinary pages that only load a protection script out of the report.
pub fn from_body(html: &str) -> Option<&'static str> {
    if html.len() > 200_000 { return None }
    BODY.iter().find(|(s, _)| html.contains(s)).map(|x| x.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn h(k: &str, v: &str) -> Vec<(String, String)> { vec![(k.into(), v.into())] }
    #[test] fn headers() {
        assert_eq!(from_headers(403, &h("CF-Mitigated", "challenge")), Some("Cloudflare"));
        assert_eq!(from_headers(403, &h("x-datadome", "protected")), Some("DataDome"));
        assert_eq!(from_headers(200, &h("x-datadome", "protected")), None);
        assert_eq!(from_headers(403, &h("server", "cloudflare")), None);
    }
    #[test] fn body() {
        assert_eq!(from_body("<script src='https://ct.captcha-delivery.com/c.js'>"), Some("DataDome"));
        assert_eq!(from_body("<p>403 forbidden</p>"), None);
        assert!(!suspicious(200, &[]) && suspicious(403, &[]));
    }
}
