//! robots.txt rules (RFC 9309).
pub struct Robots {
    rules: Vec<(bool, String)>, // allow?, pattern
    /// `Content-Signal` preferences, as declared: ("ai-train", "no")
    pub signals: Vec<(String, String)>,
    /// The site gave an answer; false when it could not be reached.
    pub answered: bool,
}
type Group = (Vec<(bool, String)>, Vec<(String, String)>);

impl Robots {
    pub fn allow_all() -> Self { Self { rules: vec![], signals: vec![], answered: false } }
    pub fn deny_all() -> Self { Self { rules: vec![(false, "/".into())], ..Self::allow_all() } }
    /// The site has no robots.txt.
    pub fn missing() -> Self { Self { answered: true, ..Self::allow_all() } }
    /// Keeps the groups that name `agent`, or the `*` groups when none does.
    pub fn parse(text: &str, agent: &str) -> Self {
        let agent = agent.to_ascii_lowercase();
        let (mut named, mut star, mut found) = (Group::default(), Group::default(), false);
        let (mut in_named, mut in_star, mut in_rules) = (false, false, true);
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some((k, v)) = line.split('#').next().unwrap_or("").split_once(':') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            match k.as_str() {
                "user-agent" => {
                    if in_rules { (in_named, in_star, in_rules) = (false, false, false) }
                    let v = v.to_ascii_lowercase();
                    if v == "*" { in_star = true } else if !v.is_empty() && v.split('/').next() == Some(agent.as_str()) { in_named = true; found = true }
                }
                "allow" | "disallow" => {
                    in_rules = true;
                    if v.is_empty() { continue }
                    let r = (k == "allow", v.to_string());
                    if in_named { named.0.push(r.clone()) }
                    if in_star { star.0.push(r) }
                }
                "content-signal" => {
                    in_rules = true;
                    for (n, v) in v.split(',').filter_map(|s| s.split_once('=')) {
                        let s = (n.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
                        if s.0.is_empty() || s.1.is_empty() || !(s.0.bytes().chain(s.1.bytes())).all(|b| b.is_ascii_alphanumeric() || b == b'-') { continue }
                        if in_named { named.1.push(s.clone()) }
                        if in_star { star.1.push(s) }
                    }
                }
                _ => {}
            }
        }
        let (rules, signals) = if found { named } else { star };
        Self { rules, signals, answered: true }
    }
    /// Longest matching pattern wins; allow wins a tie.
    pub fn allowed(&self, path_and_query: &str) -> bool {
        self.rules.iter().filter(|(_, p)| matches(p, path_and_query)).max_by_key(|(a, p)| (p.len(), *a)).is_none_or(|r| r.0)
    }
}
fn matches(pat: &str, s: &str) -> bool {
    let (pat, end) = match pat.strip_suffix('$') { Some(p) => (p, true), None => (pat, false) };
    let mut parts = pat.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = s.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    if parts.is_empty() { return !end || rest.is_empty() }
    for (i, p) in parts.iter().enumerate() {
        if end && i + 1 == parts.len() { return rest.ends_with(p) }
        match rest.find(p) { Some(at) => rest = &rest[at + p.len()..], None => return false }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn groups_and_patterns() {
        let t = "User-agent: other\nDisallow: /\n\nUser-agent: *\nDisallow: /private\nAllow: /private/ok\nDisallow: /*.pdf$\n\nUser-agent: Rlight\nUser-agent: x\nDisallow: /only";
        let r = Robots::parse(t, "somebot");
        assert!(r.allowed("/") && !r.allowed("/private/a") && r.allowed("/private/ok/1") && !r.allowed("/a/b.pdf") && r.allowed("/a/b.pdf?x"));
        let r = Robots::parse(t, "rlight");
        assert!(r.allowed("/private") && !r.allowed("/only/1"));
        let s = |t: &str| Robots::parse(t, "rlight").signals.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join(" ");
        assert_eq!(s("User-agent: *\nContent-Signal: Search=Yes, ai-input = no,,x,=1,a b=c\nDisallow: /"), "search=yes ai-input=no");
        assert_eq!(s("Content-Signal: search=yes\nUser-agent: *\nContent-Signal: search=no\nUser-agent: Rlight\nContent-Signal: ai-train=no # why"), "ai-train=no");
        // the line belongs to its group and ends the list of agents
        assert!(Robots::parse("User-agent: *\nContent-Signal: search=yes\nUser-agent: other\nDisallow: /", "rlight").allowed("/a"));
        assert!(!Robots::deny_all().allowed("/x") && Robots::parse("User-agent: *\nDisallow:", "a").allowed("/x"));
    }
}
