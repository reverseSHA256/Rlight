//! $LP_NAME and $RLIGHT_NAME placeholders. A value goes into the page only; every answer is searched for it.
use anyhow::{Result, anyhow};
use std::{collections::BTreeMap, sync::Mutex};

fn usable(name: &str) -> bool { (name.starts_with("LP_") || name.starts_with("RLIGHT_")) && !rl_agent::private_name(name) }
pub fn names() -> Vec<String> {
    let mut l: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|k| usable(k)).collect();
    l.sort();
    l
}
#[derive(Default)]
pub struct Secrets(Mutex<BTreeMap<String, String>>);
/// Names only: a value never gets into a log this way.
impl std::fmt::Debug for Secrets { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.debug_set().entries(self.0.lock().unwrap().keys()).finish() } }
impl Secrets {
    /// Put the values in the place of $LP_NAME and ${LP_NAME}.
    pub fn fill(&self, s: &str) -> Result<String> { self.fill_from(s, &|k| std::env::var(k).ok()) }
    fn fill_from(&self, s: &str, get: &dyn Fn(&str) -> Option<String>) -> Result<String> {
        rl_agent::fill_names(s, get, &mut |k, v| self.used(k, v)).map_err(|e| anyhow!("{e}; env_names lists the names"))
    }
    /// From now on this value is kept out of every answer.
    pub fn used(&self, name: &str, value: &str) { self.0.lock().unwrap().insert(name.into(), value.into()); }
    /// Values that were used never leave again, also not in the ways pages and JSON write them.
    pub fn hide(&self, mut s: String) -> String {
        let used = self.0.lock().unwrap();
        let mut forms: Vec<(String, &str)> = vec![];
        for (name, v) in used.iter().filter(|(_, v)| v.len() > 2) {
            let json = serde_json::Value::from(v.as_str()).to_string();
            let json = json[1..json.len() - 1].to_string();
            let twice = serde_json::Value::from(json.as_str()).to_string();
            let text = v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            for f in rl_agent::url_forms(v).into_iter().chain(rl_agent::escaped_forms(&s, v)) { forms.push((f, name)); }
            for f in [v.clone(), v.split_whitespace().collect::<Vec<_>>().join(" "), twice[1..twice.len() - 1].to_string(), text.replace('"', "&quot;"), text, json] { forms.push((f, name)); }
        }
        forms.sort_by_key(|f| std::cmp::Reverse(f.0.len()));
        // Pages change the case of what is typed. The long way is only for texts that hold a value
        let low = s.to_lowercase();
        for (f, name) in forms { if low.contains(&f.to_lowercase()) { s = replace_any_case(&s, &f, &format!("${name}")); } }
        s
    }
}
pub fn replace_any_case(s: &str, what: &str, with: &str) -> String {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let (text, find): (Vec<char>, Vec<char>) = (s.chars().collect(), what.chars().map(low).collect());
    if find.is_empty() { return s.into() }
    let (mut out, mut i) = (String::with_capacity(s.len()), 0);
    while i < text.len() {
        if text.len() - i >= find.len() && find.iter().enumerate().all(|(k, c)| low(text[i + k]) == *c) { out.push_str(with); i += find.len() } else { out.push(text[i]); i += 1 }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placeholders_go_in_and_values_stay_out() {
        let s = Secrets::default();
        let get = |k: &str| (k == "LP_PW").then(|| "a&b\"c d".to_string());
        assert_eq!(s.fill_from("x $LP_PW ${LP_PW}y $5 $HOME ${LP_PW", &get).unwrap(), "x a&b\"c d a&b\"c dy $5 $HOME ${LP_PW");
        assert!(s.fill_from("$LP_NO", &get).unwrap_err().to_string().contains("LP_NO"));
        assert!(s.fill_from("$RLIGHT_MCP_TOKEN", &|_| Some("t".into())).is_err());
        for t in ["a&b\"c d", "A&B\"C D", "A%26B%22C+D", "a&amp;b\"c d", "a&amp;b&quot;c d", "a%26b%22c+d", "a%26b%22c%20d", "a&b%22c%20d", r#"a&b\"c d"#] { assert_eq!(s.hide(format!("<{t}>")), "<$LP_PW>", "{t}"); }
    }
}
