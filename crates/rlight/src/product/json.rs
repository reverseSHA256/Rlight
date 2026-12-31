//! Products in JSON: JSON-LD, data inside scripts and attributes, and answers that the page loaded.
use super::{Claim, Found, Source, Variant, money, page::{Facts, tidy}, stock_word};
use rl_dom::DOC;
use serde_json::{Map, Value};
type Obj = Map<String, Value>;

/// serde_json, then once more without raw line breaks in texts and commas before a closing bracket: both are common in JSON-LD.
fn lenient(s: &str) -> Option<Value> {
    let s = s.trim().trim_start_matches("<!--").trim_start_matches("//<![CDATA[").trim_start_matches("<![CDATA[").trim_end_matches("-->").trim_end_matches("]]>").trim_end_matches("//").trim().trim_end_matches(';');
    if let Ok(v) = serde_json::from_str(s) { return Some(v) }
    let mut o = String::with_capacity(s.len()); let (mut inside, mut esc) = (false, false);
    for c in s.chars() {
        if inside { if esc { esc = false } else if c == '\\' { esc = true } else if c == '"' { inside = false } o.push(if c.is_control() { ' ' } else { c }); continue }
        if c == '"' { inside = true } else if matches!(c, '}' | ']') { let n = o.trim_end().len(); if o[..n].ends_with(',') { o.truncate(n - 1) } }
        o.push(c);
    }
    serde_json::from_str(&o).ok()
}
fn string(v: &Value) -> Option<String> { match v { Value::String(s) => Some(tidy(s)).filter(|s| !s.is_empty()), Value::Number(n) => Some(n.to_string()), _ => None } }
fn list(v: Option<&Value>) -> Vec<&Value> { match v { Some(Value::Array(a)) => a.iter().collect(), None | Some(Value::Null) => vec![], Some(v) => vec![v] } }

// ---- JSON-LD ----
fn is_type(o: &Obj, want: &[&str]) -> bool { list(o.get("@type")).iter().filter_map(|t| t.as_str()).any(|t| want.contains(&t.rsplit(['/', ':']).next().unwrap_or(t))) }
fn ld_items<'a>(v: &'a Value, out: &mut Vec<&'a Obj>, depth: u8) {
    if depth > 4 { return }
    match v {
        Value::Array(a) => a.iter().for_each(|v| ld_items(v, out, depth + 1)),
        Value::Object(o) if is_type(o, &["Product", "ProductGroup", "IndividualProduct", "ProductModel"]) => out.push(o),
        Value::Object(o) => for k in ["@graph", "mainEntity", "mainEntityOfPage"] { if let Some(v) = o.get(k) { ld_items(v, out, depth + 1) } },
        _ => {}
    }
}
fn ld_number(v: Option<&Value>) -> Option<f64> { match v? { Value::Number(n) => n.as_f64(), Value::String(s) => s.trim().parse().ok().filter(|v: &f64| v.is_finite()).or_else(|| money::number(s)).or_else(|| match &money::find(s)[..] { [m] => Some(m.value), _ => None }), _ => None } }
/// (price, currency) of one offer; a struck-through price is not the price.
fn ld_price(o: &Obj) -> (Option<f64>, Option<String>) {
    let cur = |o: &Obj| o.get("priceCurrency").and_then(|c| c.as_str()).and_then(money::code);
    if let Some(p) = ld_number(o.get("price")) { return (Some(p), cur(o).or_else(|| list(o.get("priceSpecification")).iter().find_map(|s| cur(s.as_object()?)))) }
    let specs: Vec<&Obj> = list(o.get("priceSpecification")).into_iter().filter_map(|s| s.as_object()).filter(|s| !s.get("priceType").and_then(|t| t.as_str()).is_some_and(|t| t.contains("Strikethrough") || t.contains("ListPrice") || t.contains("SRP")) && !s.contains_key("referenceQuantity")).collect();
    match specs[..] { [s] => (ld_number(s.get("price")), cur(s).or_else(|| cur(o))), _ => (None, cur(o)) }
}
/// Offers of one product as variants: (variant, ids, currency)
/// `label`: size, colour and the like, for variants that all have the name of the product.
#[derive(Default)]
struct Offer { v: Variant, ids: Vec<String>, label: String }
fn ld_offers(p: &Obj) -> (Vec<Offer>, Option<(f64, f64, Option<String>)>) {
    let (mut out, mut range) = (vec![], None);
    for o in list(p.get("offers")).into_iter().filter_map(|o| o.as_object()) {
        let cur = o.get("priceCurrency").and_then(|c| c.as_str()).and_then(money::code);
        if is_type(o, &["AggregateOffer"]) {
            let inner: Vec<&Obj> = list(o.get("offers")).into_iter().filter_map(|o| o.as_object()).collect();
            for i in &inner { out.push(offer(i, cur.clone())) }
            if inner.is_empty() { if let Some(lo) = ld_number(o.get("lowPrice")).or_else(|| ld_number(o.get("price"))) {
                let hi = ld_number(o.get("highPrice")); let single = hi.is_none() && o.get("offerCount").and_then(|n| ld_number(Some(n))) == Some(1.0) || o.contains_key("price");
                range = Some((lo, hi.unwrap_or(if single { lo } else { f64::NAN }), cur.clone()));
                out.push(Offer { v: Variant { stock: word(o), currency: cur, ..Default::default() }, ..Default::default() })
            } }
        } else { out.push(offer(o, None)) }
    }
    (out, range)
}
fn word(o: &Obj) -> Option<String> { o.get("availability").and_then(|a| a.as_str().or_else(|| a.get("@id")?.as_str()).or_else(|| a.get("name")?.as_str())).and_then(stock_word).map(String::from) }
fn offer(o: &Obj, cur: Option<String>) -> Offer {
    let (p, c) = ld_price(o); let mut ids: Vec<String> = ["sku", "mpn", "@id", "url", "gtin13", "gtin"].iter().filter_map(|k| string(o.get(*k)?)).collect(); ids.dedup();
    Offer { v: Variant { name: o.get("name").and_then(string), sku: o.get("sku").and_then(string), price: p.filter(|p| *p > 0.0), currency: c.or(cur), stock: word(o), url: o.get("url").and_then(string) }, ids, label: String::new() }
}
pub fn json_ld(f: &Facts) -> Found {
    let mut r = Found::new(Source::JsonLd); let d = &f.doc;
    let blocks: Vec<Value> = d.descendants(DOC).filter(|&n| d.tag(n) == "script" && d.attr(n, "type").is_some_and(|t| t.trim().to_ascii_lowercase().starts_with("application/ld+json"))).filter_map(|n| lenient(&d.text_content(n))).collect();
    let mut items = vec![]; for b in &blocks { ld_items(b, &mut items, 0) }
    if items.is_empty() { return r }
    let name = |o: &Obj| o.get("name").and_then(string).unwrap_or_default();
    let url = |o: &Obj| ["url", "@id"].iter().filter_map(|k| o.get(*k)?.as_str()).any(|u| f.is_slug(u));
    let mut mine: Vec<&Obj> = items.iter().copied().filter(|o| f.is_name(&name(o))).collect();
    if mine.is_empty() { mine = items.iter().copied().filter(|o| url(o)).collect() }
    if mine.is_empty() { if let [one] = items[..] { if f.alike(&name(one)) { mine.push(one) } } }
    if mine.is_empty() { mine = items.iter().copied().filter(|o| is_type(o, &["ProductGroup"]) && f.alike(&name(o))).collect(); if mine.len() > 1 { mine.clear() } }
    if mine.is_empty() { r.all(&format!("{} products in JSON-LD, none with the name of this page", items.len())); return r }
    // The same product twice: the one that says more.
    mine.sort_by_key(|o| std::cmp::Reverse((o.contains_key("hasVariant"), o.contains_key("offers"))));
    let mut p = mine[0]; let id = |v: Option<&Value>| v.and_then(|v| v.as_str().or_else(|| v.get("@id")?.as_str())).map(str::to_string);
    if let Some(g) = id(p.get("isVariantOf")).and_then(|i| items.iter().find(|o| id(o.get("@id")).as_ref() == Some(&i))) { p = g }
    r.name = Some(name(p)).filter(|n| !n.is_empty()).ok_or_else(|| "no name".into());
    let (mut offers, mut range) = ld_offers(p); let mut listed = false;
    // Written inside the group, named there by their id, or on their own with a link to the group.
    let by_id = |i: &str| items.iter().copied().find(|o| o.get("@id").and_then(|x| x.as_str()) == Some(i));
    let mut children: Vec<&Obj> = list(p.get("hasVariant")).into_iter().filter_map(|v| { let o = v.as_object()?; if o.len() < 3 { o.get("@id").and_then(|i| by_id(i.as_str()?)).or(Some(o)) } else { Some(o) } }).collect();
    if children.is_empty() { if let Some(me) = id(p.get("@id")) { children = items.iter().copied().filter(|o| id(o.get("isVariantOf")).as_ref() == Some(&me)).collect() } }
    if !children.is_empty() {
        listed = true; offers.clear(); range = None;
        for c in &children {
            let (mut o, rg) = ld_offers(c); let mut x = if o.is_empty() { Offer::default() } else { o.remove(0) };
            if let Some((lo, hi, cur)) = rg.filter(|r| money::same(r.0, r.1)) { let _ = hi; x.v.price = Some(lo); x.v.currency = cur }
            if let Some(n) = c.get("name").and_then(string) { x.v.name = Some(n) }
            x.label = ["color", "size", "material", "pattern"].iter().filter_map(|k| c.get(*k).and_then(|v| string(v).or_else(|| string(v.get("name")?)))).collect::<Vec<_>>().join(" / ");
            if let Some(s) = c.get("sku").and_then(string) { x.v.sku = Some(s) }
            for k in ["sku", "@id", "url", "productID", "mpn"] { if let Some(i) = c.get(k).and_then(string) { x.ids.push(i) } }
            offers.push(x);
        }
    } else if offers.len() > 1 && offers.iter().all(|o| o.v.name.is_some() || o.v.sku.is_some()) && list(p.get("offers")).iter().filter_map(|o| o.get("seller")?.get("name")?.as_str()).collect::<std::collections::HashSet<_>>().len() < 2 { listed = true }
    if let Some((lo, hi, cur)) = range { r.currency = cur.ok_or_else(|| "no currency".into()); if money::same(lo, hi) { if lo > 0.0 { let c = r.currency.clone().ok(); r.claim(lo, c, "") } } else { r.why_price = if hi.is_nan() { format!("JSON-LD gives only the lowest price: {lo}") } else { format!("JSON-LD gives a range: {lo} to {hi}") }; r.span = Some((lo, hi)) } }
    let zero = list(p.get("offers")).iter().any(|o| o.as_object().is_some_and(|o| ld_price(o).0 == Some(0.0)));
    if zero { r.why_price = "the price in JSON-LD is 0".into() }
    settle(&mut r, f, offers, listed);
    r
}

pub fn distinct<'a>(l: impl Iterator<Item = &'a Option<String>>) -> bool { let mut seen = std::collections::HashSet::new(); l.into_iter().all(|x| x.as_ref().is_some_and(|x| seen.insert(x))) }
/// Price, currency, stock and variants of a product from the list of what can be bought.
fn settle(r: &mut Found, f: &Facts, mut offers: Vec<Offer>, listed: bool) {
    if !distinct(offers.iter().map(|o| &o.v.name)) { for o in &mut offers { o.v.name = Some(std::mem::take(&mut o.label)).filter(|l| !l.is_empty()) } }
    let picked = f.picked(); let here = f.url.as_str();
    let hits: Vec<usize> = offers.iter().enumerate().filter(|(_, o)| o.ids.iter().any(|i| picked.contains(i) || i.contains('?') && (f.url.join(i).is_ok_and(|u| u.as_str() == here)))).map(|x| x.0).collect();
    let one = if let [i] = hits[..] { Some(i) } else { None };
    let mut prices: Vec<f64> = vec![]; for p in offers.iter().filter_map(|o| o.v.price) { if !prices.iter().any(|q| money::same(*q, p)) { prices.push(p) } }
    prices.sort_by(f64::total_cmp); r.variant_prices = prices.clone();
    let cur: std::collections::BTreeSet<&String> = offers.iter().filter_map(|o| o.v.currency.as_ref()).collect();
    if r.currency.is_err() { if let [c] = cur.iter().collect::<Vec<_>>()[..] { r.currency = Ok((*c).clone()) } else if cur.len() > 1 { r.currency = Err("offers in several currencies".into()) } }
    let c = r.currency.clone().ok();
    if let Some(o) = one.map(|i| &offers[i]) {
        if let Some(p) = o.v.price { r.price.clear(); r.claim(p, o.v.currency.clone().or(c), "variant in the address") }
        if let Some(s) = &o.v.stock { r.stock = Ok(s.clone()) }
    } else {
        match prices[..] { [] => {}, [p] => if r.price.is_empty() { r.claim(p, c, "") }, [lo, .., hi] => { r.price.clear(); r.span = Some((lo, hi)); r.why_price = format!("the price depends on the variant: {lo} to {hi}") } }
        let s: Vec<&String> = offers.iter().filter_map(|o| o.v.stock.as_ref()).collect();
        if r.stock.is_err() && !s.is_empty() { r.stock = if s.iter().any(|s| *s == "in_stock") { Ok("in_stock".into()) } else if s.iter().all(|x| *x == s[0]) && s.len() == offers.len() { Ok(s[0].clone()) } else { Err("variants differ in stock".into()) } }
    }
    let apart = distinct(offers.iter().map(|o| &o.v.name)) || distinct(offers.iter().map(|o| &o.v.sku));
    if listed { r.variants = if offers.len() < 2 { Ok(vec![]) } else if apart { Ok(offers.into_iter().map(|o| o.v).collect()) } else { Err(format!("{} variants, and nothing that tells them apart", offers.len())) } }
}

// ---- other JSON ----
const NAMES: &[&str] = &["name", "title", "productName", "product_name", "displayName", "productTitle", "product_title", "fullTitle"];
const SLUGS: &[&str] = &["handle", "slug", "url", "urlKey", "url_key", "seoUrl", "productUrl", "link", "canonicalUrl", "path"];
/// What is paid now, before what is only called the price.
const NOW: &[&str] = &["salePrice", "sale_price", "currentPrice", "current_price", "finalPrice", "final_price", "sellingPrice", "selling_price", "specialPrice", "special_price", "discountedPrice", "offerPrice", "display_price", "sale", "current", "final", "now", "selling"];
const PRICE: &[&str] = &["price", "priceAmount", "price_amount", "amount", "value", "unitAmount", "prices", "pricing", "priceInfo", "priceRange", "minVariantPrice"];
const VARIANTS: &[&str] = &["variants", "skus", "variations", "productVariants", "product_variants", "childSkus", "childProducts"];
const YES: &[&str] = &["available", "availableForSale", "available_for_sale", "inStock", "in_stock", "isInStock", "is_in_stock", "isAvailable", "is_available", "purchasable"];
const NO: &[&str] = &["soldOut", "sold_out", "isSoldOut", "outOfStock", "out_of_stock", "isOutOfStock"];
const WORDS: &[&str] = &["availability", "stockStatus", "stock_status", "availabilityStatus", "inventoryStatus", "inventory_status", "stock", "status"];

/// One amount as it is written: a whole number may be in cents.
struct Raw { value: f64, sure: bool, currency: Option<String> }
fn cur(o: &Obj) -> Option<String> { ["currency", "currencyCode", "currency_code", "priceCurrency", "currencyIsoCode", "isoCurrencyCode"].iter().find_map(|k| o.get(*k).and_then(|v| v.as_str().or_else(|| v.get("code")?.as_str()).or_else(|| v.get("isoCode")?.as_str())).and_then(money::code)) }
fn raws(v: &Value, depth: u8, out: &mut Vec<Raw>) {
    match v {
        Value::Number(n) => if let Some(x) = n.as_f64().filter(|x| *x > 0.0) { out.push(Raw { value: x, sure: x.fract() != 0.0, currency: None }) },
        Value::String(s) => if let Some(x) = money::number(s).or_else(|| s.trim().parse().ok().filter(|x: &f64| x.is_finite())).filter(|x| *x > 0.0) { out.push(Raw { value: x, sure: s.contains(['.', ',']), currency: None }) } else if let [m] = &money::find(s)[..] { if m.value > 0.0 { out.push(Raw { value: m.value, sure: true, currency: m.currency.clone() }) } },
        Value::Object(o) if depth < 4 => {
            let n = out.len();
            if let Some(c) = o.get("centAmount").and_then(|c| c.as_f64()).filter(|c| *c > 0.0) { let digits = o.get("fractionDigits").and_then(|d| d.as_i64()).unwrap_or(2); out.push(Raw { value: c / 10f64.powi(digits as i32), sure: true, currency: cur(o) }) }
            else { for keys in [NOW, PRICE] { for k in keys { if let Some(v) = o.get(*k) { raws(v, depth + 1, out) } } if out.len() > n { break } } }
            let c = cur(o); for r in &mut out[n..] { if r.currency.is_none() { r.currency = c.clone() } }
        }
        _ => {}
    }
}
/// The price of an object; Err says why it cannot be told.
fn price(o: &Obj, f: &Facts) -> Result<Option<(f64, Option<String>)>, String> {
    let mut first = None;
    for keys in [NOW, PRICE] {
        let mut all = vec![]; for k in keys.iter().filter(|k| !matches!(**k, "amount" | "value" | "sale" | "current" | "final" | "now" | "selling" | "unitAmount")) { if let Some(v) = o.get(*k) { raws(v, 0, &mut all) } }
        let mut fit: Vec<(f64, Option<String>)> = vec![];
        for r in &all {
            let v = if r.sure { r.value } else { match (f.is_shown(r.value), f.is_shown(r.value / 100.0)) {
                (true, false) => r.value, (false, true) => r.value / 100.0,
                (true, true) => { first.get_or_insert(format!("{} and {} are both shown, so cents cannot be told", r.value, r.value / 100.0)); continue }
                _ => { first.get_or_insert(format!("JSON says {}, which the page does not show; it may be in cents", r.value)); continue }
            } };
            if !fit.iter().any(|x| money::same(x.0, v)) { fit.push((v, r.currency.clone())) }
        }
        if fit.len() > 1 { let shown: Vec<_> = fit.iter().filter(|x| f.is_shown(x.0)).cloned().collect(); if shown.len() == 1 { fit = shown } }
        match fit.len() { 0 => {} 1 => { let (v, c) = fit.remove(0); return Ok(Some((v, c.or_else(|| cur(o))))) } _ => return Err(format!("JSON gives several prices: {}", fit.iter().take(4).map(|x| x.0.to_string()).collect::<Vec<_>>().join(", "))) }
    }
    first.map_or(Ok(None), Err)
}
fn stock(o: &Obj) -> Option<String> {
    for k in WORDS { let v = match o.get(*k) { Some(Value::String(s)) => stock_word(s), Some(Value::Object(i)) => return stock(i).or_else(|| i.get("type").and_then(|t| t.as_str()).and_then(stock_word).map(String::from)), _ => None }; if let Some(v) = v { return Some(v.into()) } }
    let yes = YES.iter().find_map(|k| o.get(*k)?.as_bool()); let no = NO.iter().find_map(|k| o.get(*k)?.as_bool());
    match (yes, no) { (Some(true), None | Some(false)) | (None, Some(false)) => Some("in_stock".into()), (Some(false), None | Some(true)) | (None, Some(true)) => Some("out_of_stock".into()), _ => None }
}
fn variants(o: &Obj) -> Option<Vec<&Obj>> {
    let v = VARIANTS.iter().find_map(|k| o.get(*k).filter(|v| v.is_array() || v.is_object()))?;
    let a = v.as_array().or_else(|| v.get("nodes")?.as_array()).or_else(|| v.get("edges")?.as_array())?;
    let l: Vec<&Obj> = a.iter().filter_map(|x| x.get("node").unwrap_or(x).as_object()).collect(); (l.len() == a.len()).then_some(l)
}
fn variant_name(o: &Obj) -> Option<String> {
    let plain = ["public_title", "title", "name", "displayName", "size", "label"].iter().find_map(|k| o.get(*k).and_then(|v| v.as_str()).map(tidy).filter(|s| !s.is_empty()));
    plain.or_else(|| {
        let parts: Vec<String> = if let Some(Value::Array(a)) = o.get("selectedOptions").or(o.get("options")) { a.iter().filter_map(|x| x.as_str().map(tidy).or_else(|| x.get("value")?.as_str().map(tidy))).collect() }
            else if let Some(Value::Object(a)) = o.get("attributes") { a.values().filter_map(string).collect() }
            else { ["option1", "option2", "option3"].iter().filter_map(|k| o.get(*k)?.as_str().map(tidy)).collect() };
        (!parts.is_empty()).then(|| parts.join(" / "))
    })
}
/// Objects that are the product of this page.
fn mine<'a>(v: &'a Value, f: &Facts, out: &mut Vec<&'a Obj>) {
    match v {
        Value::Array(a) => a.iter().for_each(|v| mine(v, f, out)),
        Value::Object(o) => {
            let priced = NOW.iter().chain(PRICE).chain(VARIANTS).any(|k| o.get(*k).is_some_and(|v| !v.is_null()));
            if priced && (NAMES.iter().any(|k| o.get(*k).and_then(|n| n.as_str()).is_some_and(|n| f.is_name(n))) || SLUGS.iter().any(|k| o.get(*k).and_then(|n| n.as_str()).is_some_and(|n| f.is_slug(n)))
                || variants(o).is_some_and(|v| !v.is_empty() && v.iter().all(|v| v.get("name").and_then(|n| n.as_str()).is_some_and(|n| f.starts_with_name(n))))) { out.push(o) }
            o.values().for_each(|v| mine(v, f, out));
        }
        _ => {}
    }
}
fn read(o: &Obj, f: &Facts, source: Source) -> Found {
    let mut r = Found::new(source);
    r.name = NAMES.iter().filter_map(|k| o.get(*k)?.as_str().map(tidy)).find(|s| !s.is_empty()).ok_or_else(|| "no name".into());
    r.currency = cur(o).ok_or_else(|| "no currency in the JSON".into());
    r.stock = stock(o).ok_or_else(|| "no stock in the JSON".into());
    match price(o, f) { Ok(Some((v, c))) => { if let (Err(_), Some(c)) = (&r.currency, &c) { r.currency = Ok(c.clone()) } let c = c.or(r.currency.clone().ok()); r.claim(v, c, "") } Ok(None) => {} Err(e) => r.why_price = e }
    if let Some(list) = variants(o) {
        let offers: Vec<Offer> = list.iter().map(|v| { let p = price(v, f).ok().flatten(); Offer { ids: ["id", "sku", "variant_id", "variation_id", "legacyResourceId", "url"].iter().filter_map(|k| string(v.get(*k)?)).collect(),
            v: Variant { name: variant_name(v), sku: v.get("sku").and_then(string), currency: p.as_ref().and_then(|p| p.1.clone()), price: p.map(|p| p.0), stock: stock(v), url: None }, label: String::new() } }).collect();
        let named = offers.iter().all(|o| o.v.name.is_some() || o.v.sku.is_some());
        settle(&mut r, f, offers, named || list.len() < 2);
        if !named && list.len() > 1 { r.variants = Err("the variants in the JSON have no names".into()) }
    }
    r
}
pub fn data(values: &[Value], f: &Facts, source: Source) -> Found {
    let mut objects = vec![]; for v in values { mine(v, f, &mut objects) }
    let mut all: Vec<Found> = objects.iter().take(200).map(|o| read(o, f, source)).collect();
    if all.is_empty() { return Found::new(source) }
    all.sort_by_key(|r| std::cmp::Reverse(r.score()));
    let mut best = all.remove(0);
    for r in all {
        for c in r.price { if !best.price.iter().any(|b| money::same(b.value, c.value)) && !best.covers(c.value) { best.price.push(c) } }
        if best.currency.is_err() { best.currency = r.currency } if best.stock.is_err() { best.stock = r.stock } if best.variants.is_err() { best.variants = r.variants } if best.name.is_err() { best.name = r.name }
        if best.span.is_none() { best.span = r.span }
    }
    // Several objects with different prices: the one that is shown, or none.
    if best.price.len() > 1 { let shown: Vec<Claim> = best.price.iter().filter(|c| f.is_shown(c.value)).cloned().collect(); if shown.len() == 1 { best.price = shown } else { best.why_price = format!("the JSON has several prices for this product: {}", best.price.iter().take(4).map(|c| c.value.to_string()).collect::<Vec<_>>().join(", ")); best.price.clear() } }
    best
}

/// JSON in script elements and in attributes.
pub fn embedded(f: &Facts) -> Vec<Value> {
    let d = &f.doc; let mut out = vec![]; let mut flight = String::new();
    for n in d.descendants(DOC) {
        if d.tag(n) == "script" {
            let kind = d.attr(n, "type").unwrap_or("").to_ascii_lowercase(); if kind.contains("ld+json") || d.attr(n, "src").is_some() { continue }
            let s = d.text_content(n);
            if kind.contains("json") { out.extend(lenient(&s)); continue }
            if s.contains("__next_f.push([1,") { if let Some(i) = s.find("[1,") { if let Some(Ok(Value::String(t))) = serde_json::Deserializer::from_str(&s[i + 3..]).into_iter::<Value>().next() { flight += &t } } continue }
            if s.to_ascii_lowercase().contains("price") { assigned(&s, &mut out) }
        } else { for a in d.attrs(n) { let v = a.value.trim(); if v.starts_with(['{', '[']) && v.contains("price") { if let Ok(j) = serde_json::from_str::<Value>(v) {
            // The variations of a WooCommerce form carry no name: the form belongs to the product of the page.
            out.push(if &*a.name.local == "data-product_variations" { serde_json::json!({ "name": f.heading(), "variations": j }) } else { j })
        } } } }
    }
    for l in flight.lines() { if let Some((_, j)) = l.split_once(':') { if j.starts_with(['{', '[']) && j.contains("rice") { out.extend(serde_json::from_str::<Value>(j).ok()) } } }
    out
}
/// `x = {...}` and `JSON.parse("...")` in a script.
fn assigned(s: &str, out: &mut Vec<Value>) {
    let mut i = 0;
    while let Some(k) = s[i..].find(['=', '(']) {
        i += k + 1; let rest = s[i..].trim_start(); let at = s.len() - rest.len();
        if rest.starts_with(['{', '[']) { let mut it = serde_json::Deserializer::from_str(rest).into_iter::<Value>(); if let Some(Ok(v)) = it.next() { i = at + it.byte_offset(); out.push(v) } }
        else if s[..i].ends_with("JSON.parse(") && rest.starts_with(['"', '\'']) {
            let q = rest.as_bytes()[0]; let mut e = 1; let b = rest.as_bytes(); while e < b.len() && b[e] != q { e += if b[e] == b'\\' { 2 } else { 1 } }
            if e < b.len() && rest.is_char_boundary(e) { let t = if q == b'"' { serde_json::from_str::<String>(&rest[..=e]).ok() } else { serde_json::from_str::<String>(&format!("\"{}\"", rest[1..e].replace("\\'", "'").replace("\\\"", "\"").replace('"', "\\\""))).ok() }; if let Some(v) = t.and_then(|t| serde_json::from_str(&t).ok()) { out.push(v) } i = at + e }
        }
    }
}
/// The currency a Shopify page works in: `Shopify.currency = {"active":"USD"...}`.
pub fn shop_currency(f: &Facts) -> Option<String> {
    let d = &f.doc; d.descendants(DOC).filter(|&n| d.tag(n) == "script").find_map(|n| { let s = d.text_content(n); let i = s.find("Shopify.currency = ")?; let v = serde_json::Deserializer::from_str(&s[i + 19..]).into_iter::<Value>().next()?.ok()?; money::code(v.get("active")?.as_str()?) })
}
