use super::*;

struct T<'a> { frames: &'a Frames, out: String, nl: u8, br: u8, space: bool, pre: u32, cell: bool /* right after a cell's tab */, row: bool /* row began, nothing written yet */, svg: NodeId /* the picture around */, acts: Vec<(NodeId, u8, bool)> }
impl T<'_> {
    #[inline] fn brk(&mut self, n: u8) { self.nl = self.nl.max(n); self.space = false; }
    fn flush(&mut self) {
        if self.cell { self.nl = 0; self.br = 0; self.space = false; self.cell = false; }
        let n = self.nl.max(self.br);
        if n > 0 { if !self.out.is_empty() { for _ in 0..n { self.out.push('\n') } } self.nl = 0; self.br = 0; }
        else if self.space && !self.out.is_empty() && !self.out.ends_with(['\n', '\t']) { self.out.push(' ') }
        self.space = false; self.row = false;
    }
    fn text(&mut self, s: &str) {
        if self.pre > 0 { if !s.is_empty() { self.flush(); self.out.push_str(s); } return; }
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if is_ws(b[i]) { self.space = true; i += 1; continue; }
            let st = i;
            // words split by single spaces are copied as one run
            while i < b.len() && (!is_ws(b[i]) || (b[i] == b' ' && i + 1 < b.len() && !is_ws(b[i + 1]))) { i += 1; }
            self.flush();
            self.out.push_str(&s[st..i]);
        }
    }
}
impl Visitor for T<'_> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        if self.svg != NIL { match drawing(doc, id) { Drawing::Skip => return false, Drawing::Line if !is_hidden(doc, id) => { self.brk(1); self.acts.push((id, 1, false)); return true; } _ => {} } }
        let tag = match &doc.node(id).data {
            NodeData::Text(t) => { self.text(t); return false; }
            NodeData::Element { name, .. } => &*name.local,
            NodeData::Document | NodeData::Fragment | NodeData::ShadowRoot { .. } => return true,
            _ => return false,
        };
        if matches!(tag, "span" | "a" | "b" | "i" | "em" | "strong") { return !is_hidden(doc, id); }
        if is_unrendered(tag) || is_hidden(doc, id) { return false; }
        match tag {
            "br" => { if self.br < self.nl { self.br = self.nl } self.br = self.br.saturating_add(1); self.space = false; return false; }
            "td" | "th" => {
                let mut p = doc.node(id).prev;
                while p != NIL && !doc.is_element(p) { p = doc.node(p).prev; }
                if p != NIL { if self.row { self.flush() } self.nl = 0; self.br = 0; self.space = false; self.out.push('\t'); self.cell = true; }
            }
            "iframe" | "frame" => { if let Some(t) = self.frames.get(&id) { self.brk(2); self.flush(); self.out.push_str(t); self.brk(2); } return false; }
            "svg" => if self.svg == NIL { self.svg = id },
            "object" | "video" | "audio" | "canvas" | "textarea" | "input" => return false,
            _ if is_block(tag) => {
                if tag == "tr" { self.cell = false; self.row = true }
                let n = if tag == "p" { 2 } else { 1 };
                self.brk(n);
                let pre = tag == "pre";
                if pre { self.pre += 1 }
                self.acts.push((id, n, pre));
            }
            _ => {}
        }
        true
    }
    fn leave(&mut self, doc: &Document, id: NodeId) {
        if self.svg == id { self.svg = NIL }
        if self.cell && doc.tag(id) == "tr" { self.cell = false }
        if let Some(&(i, n, pre)) = self.acts.last() { if i == id { self.acts.pop(); if pre { self.pre -= 1; let l = self.out.trim_end_matches('\n').len(); self.out.truncate(l); } self.brk(n); } }
    }
}
/// Like `innerText`. A root that is itself not rendered (script, title ...) gives its raw text.
/// This is all the text there is: children of a shadow host that no slot shows come behind its shadow tree.
pub fn to_text(doc: &Document, root: NodeId) -> String { read(doc, root, &Frames::default(), true) }
/// The text as it is drawn, with the text of child frames where they stand.
pub fn to_text_with(doc: &Document, root: NodeId, frames: &Frames) -> String { read(doc, root, frames, false) }
fn read(doc: &Document, root: NodeId, frames: &Frames, rest: bool) -> String {
    if is_unrendered(doc.tag(root)) { return doc.text_content(root); }
    let seen = visible(doc, root, None, false); let doc = seen.as_ref().unwrap_or(doc);
    let mut t = T { frames, out: String::with_capacity(doc.nodes.len() * 8), nl: 0, br: 0, space: false, pre: 0, cell: false, row: false, svg: NIL, acts: Vec::with_capacity(32) };
    let mut flat = Flat::at(doc, root); flat.rest = rest;
    walk_in(doc, &mut flat, root, &mut t);
    t.out
}
