//! Structured extraction. Schema: a value is one of
//! - "css"            text of the first match (null when missing)
//! - "css@attr"       attribute of the first match ("@attr" = of the current element, href/src are resolved)
//! - ["css"]          the same for every match
//! - [{ "selector": "css", "fields": { .. } }]   one object per match; without the list only the first match
//! - { name: value }  nested object
//! A field may also be { "selector": "css", "attr": "href", "type": "text|html|number|exists" }.
use anyhow::{Result, bail};
use rl_engine::Page;
use serde_json::Value;

const JS: &str = r#"((schema) => {
  const read = (el, attr, type) => {
    if (type === "exists") return !!el;
    if (!el) return null;
    let v;
    if (attr) {
      v = el.getAttribute(attr);
      if (v !== null && (attr === "href" || attr === "src" || attr === "action")) { try { v = new URL(v, document.baseURI).href; } catch {} }
    } else if (type === "html") v = el.innerHTML;
    else v = (el.textContent || "").replace(/\s+/g, " ").trim();
    if (type === "number" && v !== null) { const m = v.replace(/[,\s]/g, "").match(/-?\d+(\.\d+)?/); return m ? Number(m[0]) : null; }
    return v;
  };
  const split = (s) => { const m = /^(.*?)@([\w:-]+)$/s.exec(s); return m ? [m[1].trim(), m[2]] : [s.trim(), ""]; };
  const one = (root, css) => (css ? root.querySelector(css) : root === document ? document.documentElement : root);
  const all = (root, css) => (css ? Array.from(root.querySelectorAll(css)) : [one(root, "")]);
  const walk = (root, s) => {
    if (typeof s === "string") { const [css, attr] = split(s); return read(one(root, css), attr, "text"); }
    if (Array.isArray(s)) {
      const item = s[0];
      if (typeof item === "string") { const [css, attr] = split(item); return all(root, css).map((e) => read(e, attr, "text")); }
      return all(root, item.selector).map((e) => leaf(e, item));
    }
    if (typeof s.selector === "string") { const el = one(root, s.selector); return el || s.type === "exists" ? leaf(el, s) : null; }
    const out = {};
    for (const k of Object.keys(s)) out[k] = walk(root, s[k]);
    return out;
  };
  const leaf = (el, s) => (s.fields ? walk(el, s.fields) : read(el, s.attr || "", s.type || "text"));
  return walk(document, schema);
})"#;

fn check(s: &Value) -> Result<()> {
    match s {
        Value::String(_) => Ok(()),
        Value::Array(a) => match a.as_slice() {
            [Value::String(_)] => Ok(()),
            [o @ Value::Object(m)] if m.get("selector").is_some_and(Value::is_string) => check(o),
            _ => bail!("a list in an extract schema needs exactly one item: a selector or an object with \"selector\""),
        },
        Value::Object(m) if m.get("selector").is_some_and(Value::is_string) => match m.get("fields") {
            Some(f @ Value::Object(_)) => check(f),
            Some(_) => bail!("\"fields\" in an extract schema must be an object"),
            None => Ok(()),
        },
        Value::Object(m) => m.values().try_for_each(check),
        _ => bail!("an extract schema holds selectors, lists and objects only, found {s}"),
    }
}

pub(crate) fn expression(schema: &Value) -> Result<String> {
    check(schema)?;
    Ok(format!("{JS}({schema})"))
}

/// Read structured data out of the page. See the schema forms at the top of this file.
pub async fn extract(page: &Page, schema: &Value) -> Result<Value> { page.eval(&expression(schema)?).await }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_bad_schemas() {
        for ok in [json!("h1"), json!({"t":"h1","l":["a@href"],"i":[{"selector":".x","fields":{"n":"b"}}]})] { assert!(check(&ok).is_ok(), "{ok}"); }
        for bad in [json!(3), json!([]), json!(["a", "b"]), json!([{"fields":{}}]), json!({"a": null}), json!({"selector":"a","fields":"b"})] { assert!(check(&bad).is_err(), "{bad}"); }
    }
}
