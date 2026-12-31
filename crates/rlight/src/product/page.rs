//! What a product page shows: its names, the prices in its text, and the fields that can be read from the HTML alone.
use super::{Claim, Found, Source, Variant, money, stock_word};
use rl_dom::{DOC, Document, NIL, NodeId};
use std::collections::BTreeMap;
use url::Url;

pub struct Facts {
    pub doc: Document, pub url: Url,
    /// Names the page gives its product, in their short form, see `plain`.
    names: Vec<String>,
    h1: NodeId,
    slug: String,
    /// Every amount in the text. It tells 12.50 from 1250 cents.
    pub shown: Vec<f64>,
    /// Scripts have run.
    rendered: bool,
}
pub fn plain(s: &str) -> String { s.chars().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()).collect() }
pub fn tidy(s: &str) -> String {
    let s = if s.contains('&') && s.contains(';') { let d = rl_dom::parse_document(s, false); d.text_content(DOC) } else { s.to_string() };
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn last_part(path: &str) -> String { let p = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/'); let p = p.rsplit('/').next().unwrap_or(""); p.trim_end_matches(".html").trim_end_matches(".htm").to_ascii_lowercase() }

const ELSEWHERE: &[&str] = &["related", "recommend", "upsell", "cross-sell", "crosssell", "carousel", "similar", "recently", "minicart", "mini-cart", "cart-drawer", "cartdrawer", "you-may", "also-like", "also-bought", "bundle", "review", "footer", "breadcrumb", "newsletter", "slider"];
const BUY: &[&str] = &["add to cart", "add to bag", "add to basket", "buy now", "in den warenkorb", "ajouter au panier"];
const NOT_NOW: &[&str] = &["was", "old", "compare", "strike", "crossed", "unit-price", "unit_price", "unitprice", "shipping", "delivery", "installment", "klarna", "afterpay", "affirm", "saving", "save", "discount", "coupon", "points"];
const LISTED: &[&str] = &["regular", "msrp", "rrp", "list", "retail", "original"];
fn words(d: &Document, n: NodeId) -> String { let mut s = String::new(); for k in ["class", "id", "data-testid", "data-test", "data-qa"] { if let Some(v) = d.attr(n, k) { s += v; s.push(' ') } } s.to_ascii_lowercase() }
/// Parts of a word list as "price--was" or "oldPrice", so that "was" does not find "washing".
fn has(names: &str, any: &[&str]) -> bool {
    any.iter().any(|k| if k.len() > 4 || k.contains('-') { names.contains(k) } else { names.match_indices(k).any(|(i, _)| !names[..i].ends_with(|c: char| c.is_ascii_alphabetic()) && !names[i + k.len()..].starts_with(|c: char| c.is_ascii_lowercase()) || names[i + k.len()..].starts_with("price") || names[..i].ends_with("price")) })
}
fn hidden(d: &Document, n: NodeId) -> bool { d.attr(n, "hidden").is_some() || d.attr(n, "style").is_some_and(|s| s.replace(' ', "").contains("display:none")) }
fn unread(tag: &str) -> bool { matches!(tag, "script" | "style" | "template" | "noscript" | "svg" | "head" | "iframe") }
/// A part of the page that is not about its product.
fn elsewhere(d: &Document, n: NodeId) -> bool { let t = d.tag(n); unread(t) || matches!(t, "header" | "footer" | "nav" | "aside" | "dialog") && d.descendants(n).all(|c| d.tag(c) != "h1") || hidden(d, n) || (!matches!(t, "html" | "body" | "main") && has(&words(d, n), ELSEWHERE) && d.descendants(n).all(|c| d.tag(c) != "h1")) }
fn old(d: &Document, n: NodeId, listed: bool) -> bool { matches!(d.tag(n), "del" | "s" | "strike") || { let w = words(d, n); has(&w, NOT_NOW) || listed && has(&w, LISTED) } }

/// The text below a node; `skip` leaves parts out. Two parts of a number, as in `$12<sup>99</sup>`, stay apart.
fn text(d: &Document, root: NodeId, skip: &dyn Fn(NodeId) -> bool) -> String {
    let mut s = String::new(); let mut n = root;
    while n != NIL {
        if n != root && d.is_element(n) && (unread(d.tag(n)) || skip(n)) { if s.ends_with(|c: char| !c.is_whitespace()) { s.push('\n') } n = d.next_skip(n, root); continue }
        if let rl_dom::NodeData::Text(t) = &d.node(n).data {
            if s.ends_with(|c: char| c.is_alphanumeric()) && t.starts_with(|c: char| c.is_alphanumeric()) { s.push(' ') }
            s += t;
        }
        n = d.next_in(n, root);
    }
    s
}
fn meta<'a>(d: &'a Document, keys: &[&str]) -> Option<(&'a str, String)> {
    for k in keys { for n in d.descendants(DOC) { if d.tag(n) == "meta" && [d.attr(n, "property"), d.attr(n, "name")].contains(&Some(k)) { if let Some(c) = d.attr(n, "content").map(str::trim).filter(|c| !c.is_empty()) { return Some((c, format!("meta {k}"))) } } } }
    None
}

impl Facts {
    pub fn new(html: &str, url: Url, rendered: bool) -> Self {
        let doc = rl_dom::parse_document(html, rendered);
        let h1s: Vec<(NodeId, String)> = doc.descendants(DOC).filter(|&n| doc.tag(n) == "h1" && !hidden(&doc, n)).map(|n| (n, tidy(&text(&doc, n, &|_| false)))).filter(|h| !h.1.is_empty()).collect();
        // Several different headings: none of them is surely the name.
        let h1 = match &h1s[..] { [] => NIL, [a, rest @ ..] if rest.iter().all(|b| b.1 == a.1) => a.0, _ => { let t = meta(&doc, &["og:title"]).map(|m| plain(m.0)).unwrap_or_default(); h1s.iter().find(|h| !t.is_empty() && t.contains(&plain(&h.1))).map_or(NIL, |h| h.0) } };
        let mut names: Vec<String> = vec![];
        if h1 != NIL { names.push(plain(&text(&doc, h1, &|_| false))) }
        for t in [meta(&doc, &["og:title"]).map(|m| m.0.to_string()), Some(doc.title())].into_iter().flatten() {
            names.push(plain(&t)); for sep in [" | ", " – ", " — ", " - "] { if let Some((a, _)) = t.split_once(sep) { names.push(plain(a)) } if let Some((a, _)) = t.rsplit_once(sep) { names.push(plain(a)) } }
        }
        names.retain(|n| n.len() > 2); names.dedup();
        let mut shown: Vec<f64> = money::find(&text(&doc, DOC, &|_| false)).into_iter().map(|m| m.value).collect();
        if let Some(v) = meta(&doc, &["product:price:amount", "og:price:amount"]).and_then(|m| money::number(m.0)) { shown.push(v) }
        let slug = last_part(url.path());
        // A page without scripts is finished as it comes.
        let rendered = rendered || !doc.descendants(DOC).any(|n| doc.tag(n) == "script" && !doc.attr(n, "type").is_some_and(|t| t.contains("json")));
        Facts { doc, url, names, h1, slug, shown, rendered }
    }
    pub fn is_name(&self, s: &str) -> bool { let p = plain(&tidy(s)); p.len() > 2 && self.names.contains(&p) }
    pub fn starts_with_name(&self, s: &str) -> bool { let p = plain(&tidy(s)); self.names.iter().any(|n| p.starts_with(n.as_str())) }
    /// Half of the words are the same.
    pub fn alike(&self, s: &str) -> bool {
        if self.names.is_empty() || self.is_name(s) { return true }
        let w: Vec<String> = tidy(s).split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(plain).collect();
        !w.is_empty() && self.names.iter().any(|n| w.iter().filter(|w| n.contains(w.as_str())).count() * 2 >= w.len())
    }
    pub fn is_slug(&self, s: &str) -> bool { self.slug.len() > 3 && last_part(s) == self.slug }
    /// At least three words of the address are in the heading, and they are most of one part of it: /p/blue-cup-with-handle/-/A-94.
    pub fn address_names_it(&self) -> bool {
        let h: Vec<String> = self.heading().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(plain).collect();
        self.url.path().split('/').any(|part| { let w: Vec<String> = part.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).map(plain).collect(); let n = w.iter().filter(|w| h.contains(w)).count(); n >= 3 && n * 3 >= w.len() * 2 })
    }
    pub fn is_shown(&self, v: f64) -> bool { self.shown.iter().any(|&s| money::same(s, v)) }
    /// Ids in the address that pick one variant.
    pub fn picked(&self) -> Vec<String> {
        self.url.query_pairs().filter(|(k, _)| { let k = k.to_ascii_lowercase(); ["variant", "variation", "sku", "pid", "vid", "item"].iter().any(|w| k.contains(w)) }).map(|(_, v)| v.to_string()).filter(|v| !v.is_empty()).collect()
    }
    pub fn heading(&self) -> String { if self.h1 == NIL { String::new() } else { tidy(&text(&self.doc, self.h1, &|_| false)) } }

    fn within<T>(&self, top: NodeId, f: &dyn Fn(NodeId) -> Vec<T>) -> Vec<T> {
        let d = &self.doc; let mut out = vec![]; let mut n = top;
        while n != NIL {
            if n != top && d.is_element(n) && elsewhere(d, n) { n = d.next_skip(n, top); continue }
            let v = f(n); if v.is_empty() { n = d.next_in(n, top) } else { out.extend(v); n = if n == top { NIL } else { d.next_skip(n, top) } }
        }
        out
    }
    /// Elements for which `f` gives something, in the smallest part of the page around the name that has any.
    fn near<T>(&self, f: &dyn Fn(NodeId) -> Vec<T>) -> Vec<T> {
        let d = &self.doc; let mut top = if self.h1 == NIL { d.document_element() } else { self.h1 };
        while top != NIL {
            let out = self.within(top, f);
            if !out.is_empty() || !d.is_element(d.node(top).parent) { return out }
            top = d.node(top).parent;
        }
        vec![]
    }
    fn visible_price(&self) -> Result<money::Money, String> {
        let d = &self.doc;
        for named in [true, false] { for listed in [false, true] {
            let found = self.near(&|n| {
                if named { if !d.is_element(n) || !words(d, n).contains("price") || old(d, n, listed) { return vec![] } money::find(&text(d, n, &|c| old(d, c, listed) || hidden(d, c))) }
                else if d.is_text(n) && d.node(n).parent != NIL && !old(d, d.node(n).parent, listed) { money::find(&d.text_content(n)) } else { vec![] }
            });
            let mut all: Vec<money::Money> = vec![]; for m in found { if m.value > 0.0 && !all.iter().any(|a| money::same(a.value, m.value)) { all.push(m) } }
            match all.len() { 0 => break, 1 => return Ok(all.remove(0)), _ if listed => return Err(format!("{} prices are shown near the name: {}", all.len(), all.iter().take(5).map(|m| m.value.to_string()).collect::<Vec<_>>().join(", "))), _ => {} }
        } }
        Err("no price is shown near the name".into())
    }
    fn stock(&self) -> Result<(String, String), String> {
        let d = &self.doc;
        let phrase = |s: &str| { let s = s.to_lowercase(); let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if s.len() > 90 { None } else if ["out of stock", "sold out", "not in stock", "currently unavailable", "nicht verfügbar", "ausverkauft", "épuisé", "agotado"].iter().any(|k| s.contains(k)) { Some("out_of_stock") }
            else if s.contains("pre-order") || s.contains("preorder") { Some("preorder") } else if s.contains("backorder") || s.contains("back-order") { Some("backorder") }
            else if ["in stock", "auf lager", "en stock"].iter().any(|k| s.contains(k)) { Some("in_stock") } else { None } };
        let one = |v: Vec<&'static str>, at: &str| -> Option<Result<(String, String), String>> { let first = *v.first()?; Some(if v.iter().all(|x| *x == first) { Ok((first.into(), at.into())) } else { Err("the page shows different stock texts near the name".into()) }) };
        let is_label = |n: NodeId| if d.is_element(n) && { let w = words(d, n); w.contains("stock") || w.contains("availab") } { phrase(&text(d, n, &|c| hidden(d, c))).into_iter().collect() } else { vec![] };
        // All labels between the name and the button, not only the first: the server may write a default beside the real one.
        let buys = |n: NodeId| d.tag(n) == "button" && { let t = text(d, n, &|c| hidden(d, c)).to_lowercase(); phrase(&t).is_some() || BUY.iter().any(|k| t.trim().starts_with(k)) };
        let mut block = if self.h1 == NIL { NIL } else { d.node(self.h1).parent }; while block != NIL && !d.descendants(block).any(buys) { block = d.node(block).parent }
        let labels = if block != NIL && d.is_element(block) { self.within(block, &is_label) } else { vec![] };
        let labels = if labels.is_empty() { self.near(&is_label) } else { labels };
        let label = if self.rendered { one(labels, "stock text") } else { None };
            let buttons = self.near(&|n| {
                if !matches!(d.tag(n), "button" | "input" | "a") || d.tag(n) == "input" && d.attr(n, "type") != Some("submit") { return vec![] }
                let t = if d.tag(n) == "input" { d.attr(n, "value").unwrap_or("").to_string() } else { text(d, n, &|c| hidden(d, c)) }.to_lowercase(); let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some(s) = phrase(&t) { return vec![s] }
                let off = d.attr(n, "disabled").is_some() || d.attr(n, "aria-disabled") == Some("true");
                if !off && BUY.iter().any(|k| t.starts_with(k)) { vec!["in_stock"] } else { vec![] }
            });
            let button = one(buttons, "buy button");
        match (label, button) {
            (Some(Ok(l)), Some(Ok(b))) if (l.0 == "out_of_stock") != (b.0 == "out_of_stock") => Err(format!("the stock text says {}, the buy button {}", l.0, b.0)),
            // Before the scripts have run, a button may only be a template: it can object, not answer.
            (Some(l), _) => l, (None, Some(b)) if self.rendered => b, (None, _) => Err("the page says nothing about stock".into()),
        }
    }
    fn variants(&self) -> Result<Vec<Variant>, String> {
        let d = &self.doc; let mut groups: BTreeMap<String, Vec<Variant>> = BTreeMap::new();
        let about = |n: NodeId| { let w = format!("{} {} {}", words(d, n), d.attr(n, "name").unwrap_or(""), d.attr(n, "aria-label").unwrap_or("")).to_ascii_lowercase();
            ["size", "color", "colour", "variant", "variation", "option", "attribute", "style", "flavo", "material"].iter().any(|k| w.contains(k)) && !["qty", "quantity", "country", "sort", "currency", "language", "rating"].iter().any(|k| w.contains(k)) };
        let mut n = d.document_element(); let top = n;
        while n != NIL {
            if n != top && d.is_element(n) && elsewhere(d, n) { n = d.next_skip(n, top); continue }
            let v = |name: String, off: bool| Variant { name: Some(name), stock: off.then(|| "out_of_stock".to_string()), ..Default::default() };
            if d.tag(n) == "select" && about(n) {
                let key = d.attr(n, "name").or(d.attr(n, "id")).unwrap_or("option").to_string();
                for o in d.descendants(n).filter(|&o| d.tag(o) == "option") {
                    let t = tidy(&d.text_content(o)); let l = t.to_lowercase();
                    if t.is_empty() || d.attr(o, "value") == Some("") || ["choose", "select", "pick", "-", "please"].iter().any(|k| l.starts_with(k)) { continue }
                    groups.entry(key.clone()).or_default().push(v(t, d.attr(o, "disabled").is_some() || l.contains("sold out") || l.contains("out of stock")));
                }
            } else if d.tag(n) == "input" && d.attr(n, "type") == Some("radio") && about(n) {
                if let (Some(k), Some(x)) = (d.attr(n, "name"), d.attr(n, "value").filter(|x| !x.is_empty() && *x != "on")) { groups.entry(k.to_string()).or_default().push(v(tidy(x), d.attr(n, "disabled").is_some())) }
            }
            n = d.next_in(n, top);
        }
        match groups.len() {
            0 => Err("no source lists variants".into()),
            1 => Ok(groups.into_values().next().unwrap()),
            _ => Err(format!("the page lists options, not which of them exist together: {}", groups.iter().map(|(k, v)| format!("{k}: {}", v.iter().filter_map(|x| x.name.as_deref()).collect::<Vec<_>>().join("/"))).collect::<Vec<_>>().join("; ").chars().take(400).collect::<String>())),
        }
    }

    pub fn html(&self) -> Found {
        let d = &self.doc; let mut f = Found::new(Source::Html);
        // Microdata, when it describes one product.
        let is_product = |n: NodeId| d.attr(n, "itemtype").is_some_and(|t| t.trim_end_matches('/').ends_with("/Product"));
        let items: Vec<NodeId> = d.descendants(DOC).filter(|&n| is_product(n) && !{ let mut p = d.node(n).parent; let mut inside = false; while p != NIL { inside |= is_product(p); p = d.node(p).parent } inside }).collect();
        let prop = |k: &str| -> Option<String> {
            // Without a marked product, properties count when the whole page agrees on them.
            let item = match items[..] { [i] => i, [] => d.document_element(), _ => return None }; if item == NIL { return None }
            let mut seen: Vec<String> = vec![]; let mut n = item;
            while n != NIL {
                if n != item && (is_product(n) || items.is_empty() && d.is_element(n) && elsewhere(d, n) || d.attr(n, "itemprop").is_some_and(|p| p == "review" || p == "brand" || p == "isRelatedTo" || p == "isSimilarTo")) { n = d.next_skip(n, item); continue }
                if d.attr(n, "itemprop").is_some_and(|p| p.split_ascii_whitespace().any(|p| p == k)) { let v = d.attr(n, "content").or(d.attr(n, "href")).map(str::to_string).unwrap_or_else(|| tidy(&d.text_content(n))); if !v.trim().is_empty() && !seen.contains(&v) { seen.push(v) } }
                n = d.next_in(n, item);
            }
            (seen.len() == 1).then(|| seen.remove(0))
        };
        f.name = match (prop("name").map(|n| tidy(&n)), self.heading(), meta(d, &["og:title"])) { (Some(n), ..) => Ok(n), (_, h, _) if !h.is_empty() => Ok(h), (_, _, Some(m)) => Ok(tidy(m.0)), _ => Err("the page has no single heading".into()) };
        let mut code = prop("priceCurrency").and_then(|c| money::code(&c)).or_else(|| meta(d, &["product:price:currency", "og:price:currency"]).and_then(|m| money::code(m.0)));
        let amount = |s: &str| money::number(s).or_else(|| match &money::find(s)[..] { [m] => Some(m.value), _ => None }).filter(|v| *v > 0.0);
        if let Some(v) = prop("price").and_then(|p| amount(&p)) { f.price.push(Claim { value: v, currency: code.clone(), source: Source::Html, at: "itemprop price".into() }) }
        if let Some((v, at)) = meta(d, &["product:sale_price:amount", "product:price:amount", "og:price:amount"]).and_then(|(s, at)| Some((amount(s)?, at))) { f.price.push(Claim { value: v, currency: code.clone(), source: Source::Html, at }) }
        match self.visible_price() {
            Ok(m) => { code = code.or(m.currency.clone()); f.price.push(Claim { value: m.value, currency: m.currency, source: Source::Html, at: "price text".into() }) }
            Err(e) => f.why_price = e,
        }
        f.currency = code.ok_or_else(|| "no currency code; a sign as $ is used by several countries".into());
        f.stock = prop("availability").or_else(|| meta(d, &["product:availability", "og:availability"]).map(|m| m.0.to_string())).and_then(|s| stock_word(&s)).map(|s| Ok(s.to_string())).unwrap_or_else(|| self.stock().map(|s| s.0));
        f.variants = self.variants();
        f
    }
}
