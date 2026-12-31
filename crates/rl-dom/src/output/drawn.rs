//! Does a page show its content yet, or only the shell around it? Asked when nothing but timers is left to wait for.
use super::*;

/// Text below this does not make a page. A word counts its bytes, the text of links and buttons a quarter.
const ENOUGH: usize = 80;
/// An input for text, and a picture, in the same measure.
const FIELD: usize = 40;
const PICTURE: usize = 20;
/// An element with more in it than this is no loading sign, whatever its name.
const SMALL: usize = 30;
/// The longest text that can say that the page is not ready.
const SENTENCE: usize = 160;

/// What a document shows.
#[derive(Debug, Default, PartialEq)]
pub struct Drawn {
    /// Content outside navigation, header, footer, cookie notices and dialogs, 80 or more for a page that has some.
    /// With a `main` element only what is in it.
    pub amount: usize,
    /// Spinners, skeletons and the like, and empty places in the content that a list or a section goes into. CSS can still hide them.
    pub signs: Vec<NodeId>,
}
impl Drawn { pub fn enough(amount: usize) -> bool { amount >= ENOUGH } }

pub fn drawn(doc: &Document) -> Drawn {
    let mut l = Look::default(); walk(doc, DOC, &mut l);
    let main = l.has_main; l.signs.extend(l.places.into_iter().filter(|p| p.1 || !main).map(|p| p.0)); l.signs.sort_unstable(); l.signs.dedup();
    Drawn { amount: if main { l.main } else { l.all } / 4, signs: l.signs }
}
#[derive(Default)]
struct Look { /** in quarters */ all: usize, main: usize, has_main: bool, mains: u32, links: u32, /** everything seen so far, for `SMALL` */ seen: usize, /** possible signs that are open, with `seen` at their start */ open: Vec<(NodeId, usize)>, signs: Vec<NodeId>, /** empty places, and whether each is in `main` */ places: Vec<(NodeId, bool)> }
impl Look {
    fn add(&mut self, n: usize) { self.seen += n; let n = if self.links > 0 { n } else { n * 4 }; self.all += n; if self.mains > 0 { self.main += n } }
}
fn is_main(doc: &Document, n: NodeId) -> bool { doc.tag(n) == "main" || doc.attr(n, "role") == Some("main") }
fn is_link(tag: &str) -> bool { matches!(tag, "a" | "button") }
impl Visitor for Look {
    fn enter(&mut self, doc: &Document, n: NodeId) -> bool {
        if let NodeData::Text(t) = &doc.node(n).data {
            if says_loading(t) { self.signs.push(doc.node(n).parent) } else { self.add(t.split_ascii_whitespace().map(|w| w.len() + 1).sum::<usize>().saturating_sub(1)) }
            return false;
        }
        if !doc.is_element(n) { return true }
        let tag = doc.tag(n);
        if is_unrendered(tag) || tag == "select" || is_hidden(doc, n) || strip::is_shell(doc, n, tag) || is_notice(doc, n, tag) { return false }
        match tag {
            "input" | "textarea" => { if tag == "textarea" || is_field(doc, n) { self.add(FIELD) } return false }
            "img" if doc.attr(n, "src").is_some_and(|s| !s.is_empty()) && !["width", "height"].iter().any(|a| matches!(doc.attr(n, a), Some("0" | "1"))) => { let l = std::mem::take(&mut self.links); self.add(PICTURE); self.links = l; }
            "video" | "canvas" => self.add(ENOUGH),
            _ => {}
        }
        if is_main(doc, n) { self.mains += 1; self.has_main = true }
        if is_link(tag) { self.links += 1 }
        if self.links == 0 && is_place(doc, n, tag) { self.places.push((n, self.mains > 0)) }
        if self.links == 0 && !matches!(tag, "html" | "body" | "img" | "video" | "iframe") && looks_loading(doc, n) { self.open.push((n, self.seen)) }
        true
    }
    fn leave(&mut self, doc: &Document, n: NodeId) {
        if !doc.is_element(n) { return }
        if is_main(doc, n) { self.mains -= 1 }
        if is_link(doc.tag(n)) { self.links -= 1 }
        if let Some((_, start)) = self.open.pop_if(|o| o.0 == n) { if self.seen - start < SMALL { self.signs.push(n) } }
    }
}
/// A place to type something in, other than a search.
fn is_field(doc: &Document, n: NodeId) -> bool {
    let kind = doc.attr(n, "type").unwrap_or("text").to_ascii_lowercase();
    !matches!(&*kind, "hidden" | "search" | "submit" | "button" | "image" | "reset" | "checkbox" | "radio" | "range" | "color")
        && !doc.attrs(n).iter().any(|a| match &*a.name.local { "name" => &*a.value == "q" || has(&a.value, "search"), "id" | "placeholder" | "aria-label" | "role" => has(&a.value, "search"), _ => false })
}
fn has(s: &str, word: &str) -> bool { s.as_bytes().windows(word.len()).any(|w| w.eq_ignore_ascii_case(word.as_bytes())) }
/// The words in the names of an element: `card-skeleton is-loading` has four.
fn named(doc: &Document, n: NodeId, f: impl Fn(&str) -> bool) -> bool {
    doc.attrs(n).iter().any(|a| matches!(&*a.name.local, "class" | "id") && a.value.split(|c: char| !c.is_ascii_alphanumeric()).any(&f))
}
fn starts(w: &str, p: &str) -> bool { w.len() >= p.len() && w.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes()) }
/// Cookie notices, and dialogs that most pages keep closed by CSS.
fn is_notice(doc: &Document, n: NodeId, tag: &str) -> bool { !matches!(tag, "html" | "body") && named(doc, n, |w| ["cookie", "consent", "modal", "popup"].iter().any(|x| starts(w, x))) }
/// Nothing in it yet, and made to hold content: a list, the body of a table, a section, or a box that a script finds by its id.
/// Not the boxes that stay empty on finished pages: advertisements, messages, windows, decoration.
fn is_place(doc: &Document, n: NodeId, tag: &str) -> bool {
    let holds = match tag { "ul" | "ol" | "dl" | "tbody" | "section" | "article" => true, "div" | "table" => doc.attr(n, "id").is_some_and(|i| !i.is_empty()) || named(doc, n, |w| FILLED.iter().any(|x| starts(w, x))), _ => false };
    if !holds || doc.attr(n, "aria-hidden") == Some("true") || doc.attr(n, "aria-live").is_some() || matches!(doc.attr(n, "role"), Some("alert" | "status" | "tooltip" | "presentation" | "none" | "separator" | "log")) { return false }
    let mut c = doc.node(n).first;
    while c != NIL { match &doc.node(c).data { NodeData::Text(t) if t.trim().is_empty() => {} NodeData::Text(_) => return false, _ if doc.is_element(c) && !is_unrendered(doc.tag(c)) => return false, _ => {} } c = doc.node(c).next }
    !named(doc, n, |w| ["ad", "ads", "fb", "bg", "top", "line"].iter().any(|x| w.eq_ignore_ascii_case(x)) || STAYS_EMPTY.iter().any(|x| starts(w, x)))
}
const FILLED: [&str; 10] = ["list", "result", "item", "product", "content", "grid", "feed", "cards", "comment", "review"];
const STAYS_EMPTY: [&str; 27] = ["advert", "sponsor", "banner", "toast", "snackbar", "notif", "message", "error", "alert", "status", "announce", "flash", "portal", "overlay", "backdrop", "tooltip", "popover", "dialog", "lightbox", "clear", "spacer", "divider", "separator", "captcha", "recaptcha", "google", "sentinel"];
fn looks_loading(doc: &Document, n: NodeId) -> bool {
    doc.attr(n, "aria-busy") == Some("true") || (doc.attr(n, "role") == Some("progressbar") && doc.attr(n, "aria-valuenow").is_none()) || (doc.tag(n) == "progress" && doc.attr(n, "value").is_none())
        || named(doc, n, |w| ["spinner", "skeleton", "shimmer"].iter().any(|x| has(w, x)) || starts(w, "loading") || w.eq_ignore_ascii_case("loader") || w.eq_ignore_ascii_case("preloader"))
}
/// "Loading", "Loading results...", "Please wait", "You will be redirected in 5 seconds", but not the heading "Loading docks".
fn says_loading(t: &str) -> bool {
    let t = t.trim(); if t.len() > SENTENCE { return false }
    starts(t, "please wait") || starts(t, "loading") && (t.ends_with("...") || t.ends_with('…') || !t["loading".len()..].contains(|c: char| c.is_alphanumeric()))
        || t.len() > SMALL && ["please wait", "will be redirected", "checking your browser"].iter().any(|w| has(t, w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_document;
    fn look(h: &str) -> Drawn { drawn(&parse_document(h, true)) }
    fn enough(h: &str) -> bool { Drawn::enough(look(h).amount) }
    const TEXT: &str = "The town lies on the river and has had a market since the twelfth century. Most visitors come for the old bridge.";
    #[test]
    fn content() {
        assert!(enough(&format!("<p>{TEXT}")));
        assert!(enough("<form><input name=user><input type=password></form>"));
        assert!(enough(&"<a href=/x><img src=x></a>".repeat(4)));
        assert!(enough(&"<li><a href=/x>A section of the whole site</a>".repeat(20)));
        assert!(enough(&format!("<x-a><template shadowrootmode=open><p>{TEXT}</p></template></x-a>")));
    }
    #[test]
    fn no_content() {
        for h in [String::new(), "<div id=root></div>".into(), format!("<header>{TEXT}</header><div id=a></div><footer>{TEXT}</footer>"), format!("<div>{TEXT}</div><main></main>"), format!("<div class=cookie-bar>{TEXT}</div>"), format!("<div class='modal fade'>{TEXT}</div>"),
            format!("<div hidden>{TEXT}</div><noscript>{TEXT}</noscript><script>{TEXT}</script>"), "<a href=/x>Reports</a> ".repeat(8), "<h1>Shop</h1><input name=q><input type=checkbox><img src=a width=1>".into()] { assert!(!enough(&h), "{h}") }
    }
    #[test]
    fn signs() {
        for h in ["<div class=spinner></div>", "<div class='card MuiSkeleton-root'></div>", "<ul aria-busy=true></ul>", "<p>Loading results...</p>", "<p>Loading…</p>", "<b>Please wait</b>", "<p>Please wait while we search for the best offers for you.</p>", "<p>Thank you. You will be redirected to the shop in 5 seconds.</p>", "<div role=progressbar></div>", "<div class=is-loading><i></i></div>"] { assert_eq!(look(h).signs.len(), 1, "{h}") }
        for h in [format!("<div class=loading>{TEXT}</div>"), "<h2>Loading docks</h2>".into(), "<p>Loading docks were built along the river in the last century.</p>".into(), format!("<p>{TEXT} Please wait at the bridge until the boat has gone.</p>"), "<img class=loading src=x>".into(), "<button class=spinner-button>+</button>".into(), "<div role=progressbar aria-valuenow=7></div>".into(), "<div class=spinner style='display: none'></div>".into(), "<div class=ui-spinner><input name=n></div>".into(), "<body class=loading>".into()] { assert!(look(&h).signs.is_empty(), "{h}") }
    }
    #[test]
    fn places() {
        for h in ["<div id=list></div>", "<ul></ul>", "<ul> <!-- rows --> </ul>", "<table><thead><tr><th>Name</thead><tbody></tbody></table>", "<section></section>", "<div class='product-grid'></div>", "<div id=app><script>1</script></div>"] {
            assert_eq!(look(&format!("<p>{TEXT}</p>{h}")).signs.len(), 1, "{h}"); assert_eq!(look(&format!("<main><p>{TEXT}</p>{h}</main>")).signs.len(), 1, "{h}"); assert!(look(&format!("<main><p>{TEXT}</p></main>{h}")).signs.is_empty(), "{h}") }
        for h in ["<ul><li>a</ul>", "<div id=a>b</div>", "<div class=line></div>", "<div id=ad-1></div>", "<div id=toast-root></div>", "<div id=modal></div>", "<div id=x aria-hidden=true></div>", "<div id=x aria-live=polite></div>", "<div id=x hidden></div>", "<footer><div id=x></div></footer>", "<a href=/><div id=x></div></a>", "<span id=x></span>"] { assert!(look(&format!("<p>{TEXT}</p>{h}")).signs.is_empty(), "{h}") }
    }
    #[test]
    fn deep_page() { let h = "<div class=loading>".repeat(50_000); assert_eq!(look(&h).signs.len(), 50_000); }
}
