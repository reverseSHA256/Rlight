//! HTML parsing into the arena. The stream parser pauses at every `</script>`.
use crate::{DOC, Document, NIL, NodeData, NodeId, Quirks};
use html5ever::buffer_queue::BufferQueue;
use html5ever::driver::{self, ParseOpts};
use html5ever::interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TokenizerResult, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{Attribute, LocalName, Namespace, Parser, QualName, local_name, ns};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

pub type DocRef = Rc<RefCell<Document>>;

struct Sink { doc: DocRef, root: NodeId, fragment: bool, /** `<template shadowrootmode>` makes a shadow tree */ shadows: bool }

/// A node id with its element name, so name checks (the hottest call of the tree builder)
/// touch neither the arena nor the `RefCell`.
#[derive(Clone, Debug)]
struct H { id: NodeId, ns: Namespace, local: LocalName }
impl H { fn plain(id: NodeId) -> H { H { id, ns: ns!(), local: local_name!("") } } }
impl ElemName for &H {
    #[inline(always)] fn ns(&self) -> &Namespace { &self.ns }
    #[inline(always)] fn local_name(&self) -> &LocalName { &self.local }
}

fn add_text(d: &mut Document, parent: NodeId, before: NodeId, text: &str) {
    let prev = if before == NIL { d.node(parent).last } else { d.node(before).prev };
    if prev != NIL && let NodeData::Text(t) = &mut d.node_mut(prev).data { t.push_str(text); d.version += 1; return; }
    let t = d.create_text(text);
    d.insert_before(parent, t, before);
}
fn add(d: &mut Document, parent: NodeId, before: NodeId, child: NodeOrText<H>) {
    match child {
        NodeOrText::AppendNode(c) => d.insert_before(parent, c.id, before),
        NodeOrText::AppendText(t) => add_text(d, parent, before, &t),
    }
}

impl TreeSink for Sink {
    type Handle = H;
    type Output = ();
    type ElemName<'a> = &'a H where Self: 'a;
    fn finish(self) {}
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn get_document(&self) -> H { H::plain(self.root) }
    #[inline(always)] fn elem_name<'a>(&'a self, t: &'a H) -> &'a H { t }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _: ElementFlags) -> H {
        let (ns, local) = (name.ns.clone(), name.local.clone());
        H { id: self.doc.borrow_mut().create_element_ns(name, attrs), ns, local }
    }
    fn create_comment(&self, t: StrTendril) -> H { H::plain(self.doc.borrow_mut().create(NodeData::Comment(t.to_string()))) }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> H {
        H::plain(self.doc.borrow_mut().create(NodeData::Pi { target: target.to_string(), data: data.to_string() }))
    }
    #[inline]
    fn append(&self, parent: &H, child: NodeOrText<H>) { add(&mut self.doc.borrow_mut(), parent.id, NIL, child) }
    fn append_based_on_parent_node(&self, element: &H, prev: &H, child: NodeOrText<H>) {
        let d = &mut *self.doc.borrow_mut();
        let parent = d.node(element.id).parent;
        if parent != NIL { add(d, parent, element.id, child) } else { add(d, prev.id, NIL, child) }
    }
    fn append_doctype_to_document(&self, name: StrTendril, public_id: StrTendril, system_id: StrTendril) {
        let d = &mut *self.doc.borrow_mut();
        let n = d.create(NodeData::Doctype { name: name.to_string(), public_id: public_id.to_string(), system_id: system_id.to_string() });
        d.append(self.root, n);
    }
    fn get_template_contents(&self, t: &H) -> H {
        H::plain(match self.doc.borrow().node(t.id).data { NodeData::Element { template, .. } if template != NIL => template, _ => t.id })
    }
    #[inline] fn same_node(&self, a: &H, b: &H) -> bool { a.id == b.id }
    fn set_quirks_mode(&self, m: QuirksMode) {
        if self.fragment { return; }
        self.doc.borrow_mut().quirks = match m { QuirksMode::Quirks => Quirks::Full, QuirksMode::LimitedQuirks => Quirks::Limited, QuirksMode::NoQuirks => Quirks::No };
    }
    fn append_before_sibling(&self, sibling: &H, child: NodeOrText<H>) {
        let d = &mut *self.doc.borrow_mut();
        let parent = d.node(sibling.id).parent;
        if parent != NIL { add(d, parent, sibling.id, child) }
    }
    fn add_attrs_if_missing(&self, t: &H, new: Vec<Attribute>) {
        let d = &mut *self.doc.borrow_mut();
        d.version += 1;
        if let NodeData::Element { attrs, .. } = &mut d.node_mut(t.id).data {
            for a in new { if !attrs.iter().any(|x| x.name == a.name) { attrs.push(a) } }
        }
    }
    fn remove_from_parent(&self, t: &H) { self.doc.borrow_mut().detach(t.id) }
    fn reparent_children(&self, node: &H, to: &H) {
        let d = &mut *self.doc.borrow_mut();
        while d.node(node.id).first != NIL { let c = d.node(node.id).first; d.append(to.id, c); }
    }
    fn is_mathml_annotation_xml_integration_point(&self, t: &H) -> bool {
        let d = self.doc.borrow();
        d.qual_name(t.id).is_some_and(|n| n.ns == ns!(mathml) && n.local == local_name!("annotation-xml"))
            && d.attr(t.id, "encoding").is_some_and(|e| e.eq_ignore_ascii_case("text/html") || e.eq_ignore_ascii_case("application/xhtml+xml"))
    }
    fn allow_declarative_shadow_roots(&self, _: &H) -> bool { self.shadows }
    fn attach_declarative_shadow(&self, host: &H, template: &H, attrs: &[Attribute]) -> bool {
        let d = &mut *self.doc.borrow_mut();
        if !matches!(d.node(host.id).data, NodeData::Element { shadow: NIL, .. }) { return false; }
        if !may_hold_shadow(d.tag_or_empty(host.id)) { return false; }
        let open = attrs.iter().any(|a| &*a.name.local == "shadowrootmode" && a.value.eq_ignore_ascii_case("open"));
        let root = d.create(NodeData::ShadowRoot { host: host.id, open });
        if let NodeData::Element { shadow, .. } = &mut d.node_mut(host.id).data { *shadow = root }
        if let NodeData::Element { template, .. } = &mut d.node_mut(template.id).data { *template = root }
        true
    }
}

/// The elements that can have a shadow tree
fn may_hold_shadow(tag: &str) -> bool {
    tag.contains('-') || matches!(tag, "article" | "aside" | "blockquote" | "body" | "div" | "footer" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "main" | "nav" | "p" | "section" | "span")
}
fn opts(scripting: bool, quirks: Quirks) -> ParseOpts {
    let quirks_mode = match quirks { Quirks::Full => QuirksMode::Quirks, Quirks::Limited => QuirksMode::LimitedQuirks, Quirks::No => QuirksMode::NoQuirks };
    ParseOpts { tree_builder: TreeBuilderOpts { scripting_enabled: scripting, quirks_mode, ..Default::default() }, ..Default::default() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// This script element was just closed: run it, then call `resume`.
    Script(NodeId),
    /// All input so far is parsed: call `feed` or `finish`.
    NeedMore,
    /// `finish` was called and everything is parsed.
    Done,
}

pub struct StreamParser {
    p: Parser<Sink>,
    /// document.write text, parsed before the rest of the network input
    written: BufferQueue,
    /// what was left of it while scripts in it write text of their own
    held: Vec<BufferQueue>,
    /// script found while parsing document.write text, not handed out yet
    nested: Option<NodeId>,
    blocked: bool, eof: bool, ended: bool, scripting: bool,
}

impl StreamParser {
    pub fn new(doc: DocRef, scripting: bool) -> Self {
        let p = driver::parse_document(Sink { doc, root: DOC, fragment: false, shadows: true }, opts(scripting, Quirks::No));
        StreamParser { p, written: BufferQueue::default(), held: vec![], nested: None, blocked: false, eof: false, ended: false, scripting }
    }
    /// Add network input. While a script is pending the text is only queued.
    pub fn feed(&mut self, s: &str) -> Step {
        if self.ended { return Step::Done; }
        if !s.is_empty() {
            // Untouched reserved memory costs nothing; moving a big arena does.
            self.p.tokenizer.sink.sink.doc.borrow_mut().nodes.reserve(s.len() / 16);
            self.p.input_buffer.push_back(StrTendril::from_slice(s));
        }
        self.run()
    }
    /// Continue after the script from the last `Step::Script` ran.
    pub fn resume(&mut self) -> Step { self.blocked = false; self.run() }
    /// document.write: text is parsed at once, up to the next `</script>` in it.
    /// Such a script comes out of `take_script` or of the next `resume`.
    pub fn insert(&mut self, s: &str) {
        if self.ended { return; }
        // Text written by a script inside written text belongs right behind that script
        self.held.push(std::mem::take(&mut self.written)); if s.is_empty() { return; }
        self.written.push_back(StrTendril::from_slice(s));
        if self.nested.is_none() { self.nested = self.pump(true); }
    }
    /// The scripts in the text of the last `insert` have run: what was held back comes next.
    pub fn end_insert(&mut self) { if let Some(rest) = self.held.pop() { while let Some(t) = rest.pop_front() { self.written.push_back(t) } } }
    /// A script completed by document.write text, so it can run right away.
    /// Afterwards call `resume_insert` and `take_script` again, not `resume`.
    pub fn take_script(&mut self) -> Option<NodeId> { self.nested.take() }
    /// Parse what is left of the document.write text after a nested script ran.
    pub fn resume_insert(&mut self) { if !self.ended && self.nested.is_none() { self.nested = self.pump(true); } }
    /// No more network input will come.
    pub fn finish(&mut self) -> Step { self.eof = true; self.run() }

    fn pump(&self, written: bool) -> Option<NodeId> {
        let q = if written { &self.written } else { &self.p.input_buffer };
        loop {
            match self.p.tokenizer.feed(q) {
                TokenizerResult::Done => return None,
                TokenizerResult::Script(h) if self.scripting => return Some(h.id),
                _ => {}
            }
        }
    }
    fn run(&mut self) -> Step {
        if self.ended { return Step::Done; }
        if self.blocked { return Step::NeedMore; }
        while !self.held.is_empty() { self.end_insert() }
        let s = self.nested.take().or_else(|| self.pump(true)).or_else(|| self.pump(false));
        if let Some(id) = s { self.blocked = true; return Step::Script(id); }
        if !self.eof { return Step::NeedMore; }
        self.ended = true;
        self.p.tokenizer.end();
        Step::Done
    }
}

pub fn parse_document(html: &str, scripting: bool) -> Document {
    let doc = Rc::new(RefCell::new(Document::new()));
    doc.borrow_mut().nodes.reserve(html.len() / 16);
    {
        let p = driver::parse_document(Sink { doc: doc.clone(), root: DOC, fragment: false, shadows: true }, opts(scripting, Quirks::No));
        run_all(&p, html);
    }
    Rc::try_unwrap(doc).ok().expect("parser dropped its document handle").into_inner()
}

fn run_all(p: &Parser<Sink>, html: &str) {
    p.input_buffer.push_back(StrTendril::from_slice(html));
    while !matches!(p.tokenizer.feed(&p.input_buffer), TokenizerResult::Done) {}
    p.tokenizer.end();
}

/// Parse `html` as the content of `context`; returns a detached Fragment node.
pub fn parse_fragment(doc: &DocRef, context: NodeId, html: &str) -> NodeId { parse_fragment_as(doc, context, html, false) }
/// The same; with `shadows`, templates in it can make shadow trees (`setHTMLUnsafe`).
pub fn parse_fragment_as(doc: &DocRef, context: NodeId, html: &str, shadows: bool) -> NodeId {
    let (root, ctx, quirks) = {
        let d = &mut *doc.borrow_mut();
        let mut ctx = context;
        if ctx != NIL && let NodeData::ShadowRoot { host, .. } = d.node(ctx).data { ctx = host }
        let root = d.create(NodeData::Fragment);
        // Text without markup needs no parser.
        if !html.bytes().any(|b| matches!(b, b'<' | b'&' | b'\r' | 0)) && !matches!(d.tag_or_empty(ctx), "" | "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup" | "html" | "head" | "frameset" | "template" | "pre" | "textarea" | "listing") {
            if !html.is_empty() { let t = d.create_text(html); d.append(root, t); }
            return root;
        }
        if ctx == NIL || !d.is_element(ctx) { ctx = d.create_element("template"); }
        (root, ctx, d.quirks)
    };
    {
        let sink = Sink { doc: doc.clone(), root, fragment: true, shadows };
        let p = driver::parse_fragment_for_element(sink, opts(true, quirks), handle(doc, ctx), true, form_owner(doc, ctx).map(|f| handle(doc, f)));
        run_all(&p, html);
    }
    let d = &mut *doc.borrow_mut();
    // The parser builds <html> under the fragment: lift its children.
    let html_el = d.node(root).first;
    if html_el != NIL {
        d.detach(html_el);
        while d.node(html_el).first != NIL { let c = d.node(html_el).first; d.append(root, c); }
    }
    root
}

fn handle(doc: &DocRef, id: NodeId) -> H {
    match doc.borrow().qual_name(id) { Some(n) => H { id, ns: n.ns.clone(), local: n.local.clone() }, None => H::plain(id) }
}

fn form_owner(doc: &DocRef, mut id: NodeId) -> Option<NodeId> {
    let d = doc.borrow();
    while id != NIL { if d.tag(id) == "form" { return Some(id); } id = d.node(id).parent; }
    None
}

impl Document {
    fn tag_or_empty(&self, id: NodeId) -> &str { if id == NIL { "" } else { self.tag(id) } }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stream(scripting: bool) -> (DocRef, StreamParser) { let d = Rc::new(RefCell::new(Document::new())); (d.clone(), StreamParser::new(d, scripting)) }
    fn body(d: &DocRef) -> String { let d = d.borrow(); d.inner_html(d.find_tag("body")) }

    #[test] fn written_scripts_write_at_their_own_place() {
        let (d, mut p) = stream(true); let Step::Script(_) = p.feed("<body>a<script>1</script>z") else { panic!() };
        p.insert("<script>2</script><u>x</u>"); assert!(p.take_script().is_some());
        p.insert("<script>3</script>c"); assert!(p.take_script().is_some()); p.insert("b"); p.end_insert(); p.resume_insert(); p.end_insert();
        p.insert("d"); p.end_insert(); p.resume_insert(); p.end_insert(); assert_eq!(p.resume(), Step::NeedMore); p.finish();
        assert_eq!(body(&d), "a<script>1</script><script>2</script><script>3</script>bcd<u>x</u>z");
    }
    #[test] fn pauses_at_scripts_and_writes() {
        let (d, mut p) = stream(true);
        let Step::Script(s) = p.feed("<body><p>a</p><script>one</script><p>b") else { panic!() };
        assert_eq!(d.borrow().text_content(s), "one");
        assert_eq!(d.borrow().find_tag("body"), d.borrow().node(s).parent);
        assert_eq!(p.feed("</p><i>c</i>"), Step::NeedMore);
        p.insert("<b id=x>"); p.insert("w</b>");
        assert!(d.borrow().by_id(DOC, "x").is_some());
        p.insert("<script>two</script><u>t</u>");
        let Step::Script(s2) = p.resume() else { panic!() };
        assert_eq!(d.borrow().text_content(s2), "two");
        assert_eq!(p.finish(), Step::NeedMore);
        assert_eq!(p.resume(), Step::Done);
        assert_eq!(body(&d), "<p>a</p><script>one</script><b id=\"x\">w</b><script>two</script><u>t</u><p>b</p><i>c</i>");
    }
    #[test] fn split_chunks() {
        let (d, mut p) = stream(false);
        for c in "<!doctype html><title>x &amp; y</title><script>1</script><p class=a>h\u{e9}llo</p>".chars() { assert_eq!(p.feed(c.encode_utf8(&mut [0; 4])), Step::NeedMore); }
        assert_eq!(p.finish(), Step::Done);
        assert_eq!(d.borrow().title(), "x & y");
        assert_eq!(d.borrow().quirks, Quirks::No);
        assert_eq!(body(&d), "<p class=\"a\">h\u{e9}llo</p>");
    }
    #[test] fn fragments() {
        let d = Rc::new(RefCell::new(parse_document("<!doctype html><table></table><div></div><textarea></textarea>", true)));
        let find = |t: &str| d.borrow().find_tag(t);
        let f = parse_fragment(&d, find("table"), "<tr><td>1</td></tr>");
        assert_eq!(d.borrow().inner_html(f), "<tbody><tr><td>1</td></tr></tbody>");
        let f = parse_fragment(&d, find("div"), "a<b>c</b><template><i>z</i></template>");
        assert_eq!(d.borrow().inner_html(f), "a<b>c</b><template><i>z</i></template>");
        let f = parse_fragment(&d, find("div"), "plain");
        assert_eq!(d.borrow().inner_html(f), "plain");
        let f = parse_fragment(&d, find("textarea"), "<b>&lt;");
        assert_eq!(d.borrow().text_content(f), "<b><");
        let f = parse_fragment(&d, DOC, "<td>q</td>");
        assert_eq!(d.borrow().inner_html(f), "<td>q</td>");
    }
    #[test] fn foster_parenting_and_shadow() {
        let d = parse_document("<!doctype html><body><table>x<tr><td>y</table><div><template shadowrootmode=open><b>s</b></template>light</div>", true);
        assert_eq!(d.inner_html(d.find_tag("body")), "x<table><tbody><tr><td>y</td></tr></tbody></table><div>light</div>");
        let NodeData::Element { shadow, .. } = d.node(d.find_tag("div")).data else { panic!() };
        assert_eq!(d.inner_html(shadow), "<b>s</b>");
    }
    /// Random tag soup: any chunking gives the same tree as one piece, output is stable, links stay consistent.
    #[test] fn soup() {
        let parts = ["<div>", "</div>", "<p>", "</p>", "<table>", "<tr>", "<td>", "</table>", "text", " ", "&amp;", "&notit;", "<b>", "</b>", "<a href=1>", "</a>", "<i id=x class='a b'>", "</i>", "<select>",
            "<option>", "</select>", "<template>", "</template>", "<svg>", "<title>", "</title>", "</svg>", "<math>", "<mi>", "</math>", "<script>if(a<b)</script>", "<style>", "</style>", "<!--c-->", "<br>", "</br>",
            "<body a=1>", "<html b=2>", "<frameset>", "<form>", "</form>", "<button>", "<li>", "</ul>", "\r\n", "\0", "\u{e9}", "<template shadowrootmode=open>", "<!doctype html>", "<textarea>\n", "</textarea>", "<", "</", "<!", "&#x41", "<noscript>", "</noscript>"];
        let mut seed = 1u32;
        let mut rnd = |n: usize| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as usize % n };
        for _ in 0..3000 {
            let html: String = (0..rnd(40)).map(|_| parts[rnd(parts.len())]).collect();
            let whole = parse_document(&html, true);
            let (d, mut p) = stream(true);
            let mut rest = &html[..];
            while !rest.is_empty() {
                let mut n = 1 + rnd(9).min(rest.len() - 1);
                while !rest.is_char_boundary(n) { n += 1; }
                let mut s = p.feed(&rest[..n]);
                while let Step::Script(_) = s { s = p.resume(); }
                rest = &rest[n..];
            }
            assert_eq!(p.finish(), Step::Done);
            assert_eq!(d.borrow().outer_html(DOC), whole.outer_html(DOC), "{html:?}");
            for id in 0..whole.nodes.len() as NodeId {
                let mut prev = NIL;
                for c in whole.children(id) { assert_eq!((whole.node(c).parent, whole.node(c).prev), (id, prev)); prev = c; }
                assert_eq!(whole.node(id).last, prev);
            }
            let body = d.borrow().find_tag("body");
            if body != NIL { parse_fragment(&d, body, &html); }
            let c = d.borrow_mut().clone_node(DOC, true);
            assert_eq!(d.borrow().inner_html(c), whole.outer_html(DOC));
        }
    }
    #[test] fn deep_nesting() {
        let t = std::time::Instant::now();
        let mut d = parse_document(&"<div>".repeat(20_000), true);
        assert_eq!(d.outer_html(DOC).matches("<div>").count(), 20_000);
        println!("deep: {:?}", t.elapsed());
        let c = d.clone_node(DOC, true);
        assert_eq!(d.query_all(c, "div div").unwrap().len(), 19_999);
    }
    /// Every one of these once took time in proportion to the square of the depth: 10 s and more.
    #[test] fn very_deep_nesting_is_fast() {
        let n = 100_000;
        for (part, count) in [("<div>", n), ("<b><div>x", 1), ("<p><object><div>", 1), ("<div>x", n), ("<span>", n)] {
            let html = if count == 1 { let (head, tail) = part.split_at(part.rfind("<div>").unwrap()); format!("{head}{}", tail.repeat(n)) } else { part.repeat(n) };
            let t = std::time::Instant::now();
            let d = parse_document(&html, true);
            let ms = t.elapsed().as_millis();
            assert!(d.nodes.len() > n && ms < 2000, "{part}: {ms} ms");
        }
    }
}
