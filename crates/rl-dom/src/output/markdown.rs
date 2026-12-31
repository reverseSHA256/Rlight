use super::*;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
enum Mark { Strong, Em, Del, Link }
impl Mark { fn s(self) -> &'static str { match self { Mark::Strong => "**", Mark::Em => "*", Mark::Del => "~~", Mark::Link => "[" } } }
enum Act {
    Brk(u8), Mark, Link(String), Heading, List(u8), Quote(usize),
    Li { prefix: usize, marker: usize }, Row(usize), Cell(usize, usize), Table { cols: usize, rows: usize, data: bool },
}
struct M<'a> {
    base: Option<&'a Url>, frames: &'a Frames, out: String, nl: u8, br: u8, space: bool,
    start: bool,            // at a line start, prefix not written yet
    prefix: String, low: usize, marker: String, first_len: usize,
    head: u8, single: u32,  // >0: everything stays on one line
    cell: u32, marks: Vec<(Mark, bool)>, lists: Vec<Option<i64>>, acts: Vec<(NodeId, Act)>,
    cols: usize, rows: usize, data: bool, col: usize, below: Below,
    svg: NodeId,            // the picture around
}
impl M<'_> {
    fn brk(&mut self, n: u8) { if self.single > 0 { self.space = true } else { if self.marker.is_empty() { self.nl = self.nl.max(n) } self.space = false; } }
    fn flush(&mut self) -> bool {
        if self.nl > 0 || self.br > 0 {
            if !self.out.is_empty() && !self.start {
                for i in (0..self.marks.len()).rev() { let (m, on) = self.marks[i]; if on && m != Mark::Link { self.out.push_str(m.s()); self.marks[i].1 = false; } }
                if self.nl == 0 && self.br == 1 { self.out.push_str("  \n") }
                else {
                    self.out.push('\n');
                    if self.nl > 1 || self.br > 1 { let l = self.low.min(self.prefix.len()); self.out.push_str(self.prefix[..l].trim_end()); self.out.push('\n'); }
                }
            }
            self.start = true; self.nl = 0; self.br = 0; self.space = false;
        }
        self.low = self.prefix.len();
        let bol = self.start;
        if self.start {
            self.start = false;
            if self.marker.is_empty() { self.out.push_str(&self.prefix) }
            else { self.out.push_str(&self.prefix[..self.first_len]); self.out.push_str(&self.marker); self.marker.clear(); }
            if self.head > 0 { for _ in 0..self.head { self.out.push('#') } self.out.push(' '); self.head = 0; }
        } else if self.space && !self.out.ends_with(' ') { self.out.push(' ') }
        self.space = false;
        if !self.marks.is_empty() {
            for (m, on) in self.marks.iter_mut() { if !*on {
                if *m == Mark::Link && self.out.ends_with('!') { self.out.pop(); self.out.push_str("\\!"); }
                self.out.push_str(m.s()); *on = true;
            } }
        }
        bol
    }
    fn text(&mut self, s: &str) {
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if is_ws(b[i]) { self.space = true; i += 1; continue; }
            let st = i;
            while i < b.len() && (!is_ws(b[i]) || (b[i] == b' ' && i + 1 < b.len() && !is_ws(b[i + 1]))) { i += 1; }
            let bol = self.flush();
            self.escaped(&s[st..i], bol);
        }
    }
    fn escaped(&mut self, s: &str, bol: bool) {
        let b = s.as_bytes();
        let mut from = 0;
        if bol {
            let next_ws = |i: usize| b.get(i).is_none_or(|&c| c == b' ');
            let esc = match b[0] {
                b'>' => Some(0), b'+' if next_ws(1) => Some(0), b'-' if next_ws(1) || b.get(1) == Some(&b'-') => Some(0),
                b'#' if next_ws(b.iter().take_while(|&&c| c == b'#').count()) => Some(0),
                b'=' if b.iter().all(|&c| c == b'=') => Some(0),
                b'0'..=b'9' => { let n = b.iter().take_while(|c| c.is_ascii_digit()).count(); if n < 10 && matches!(b.get(n), Some(b'.' | b')')) && next_ws(n + 1) { Some(n) } else { None } }
                _ => None,
            };
            if let Some(p) = esc { self.out.push_str(&s[..p]); self.out.push('\\'); self.out.push(b[p] as char); from = p + 1; }
        }
        for i in from..b.len() {
            let c = b[i];
            if c.is_ascii_alphanumeric() || c == b' ' || c >= 0x80 { continue; }
            let word = |j: Option<&u8>| j.is_some_and(|c| c.is_ascii_alphanumeric() || *c >= 0x80);
            let e = match c {
                b'\\' | b'*' | b'`' | b'[' | b']' => true,
                b'_' => !(i > 0 && word(b.get(i - 1)) && word(b.get(i + 1))),
                b'<' => b.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, b'/' | b'!' | b'?')),
                b'~' => b.get(i + 1) == Some(&b'~') || (i > 0 && b[i - 1] == b'~'),
                b'|' => self.cell > 0,
                b'&' => b[i + 1..].iter().take(10).position(|&n| n == b';').is_some_and(|p| p > 0 && b[i + 1..i + 1 + p].iter().all(|n| n.is_ascii_alphanumeric() || *n == b'#')),
                _ => false,
            };
            if e { self.out.push_str(&s[from..i]); self.out.push('\\'); from = i; }
        }
        self.out.push_str(&s[from..]);
    }
    fn code(&mut self, s: &str) {
        let s = squash(s);
        if s.is_empty() { return; }
        self.flush();
        let n = longest_ticks(&s) + 1;
        let pad = s.starts_with('`') || s.ends_with('`');
        for _ in 0..n { self.out.push('`') }
        if pad { self.out.push(' ') }
        if self.cell > 0 && s.contains('|') { self.out.push_str(&s.replace('|', "\\|")) } else { self.out.push_str(&s) }
        if pad { self.out.push(' ') }
        for _ in 0..n { self.out.push('`') }
    }
    fn mark(&mut self, id: NodeId, m: Mark) {
        if self.marks.iter().any(|x| x.0 == m) { return; } // <b><strong> is bold once
        self.marks.push((m, false)); self.acts.push((id, Act::Mark));
    }
    fn dest(&mut self, url: &str) {
        self.out.push('(');
        if url.contains([' ', '(', ')', '\n', '<']) { for c in url.chars() { match c { ' ' => self.out.push_str("%20"), '(' => self.out.push_str("%28"), ')' => self.out.push_str("%29"), '\n' => {} '<' => self.out.push_str("%3C"), c => self.out.push(c) } } }
        else { self.out.push_str(url) }
        self.out.push(')');
    }
    fn pre(&mut self, doc: &Document, id: NodeId) {
        let mut raw = String::new();
        let mut lang = lang_of(doc, id);
        for d in shown_in(doc, id) {
            match &doc.node(d).data {
                NodeData::Text(t) => raw.push_str(t),
                NodeData::Element { name, .. } => { if &*name.local == "br" { raw.push('\n') } else if lang.is_none() && &*name.local == "code" { lang = lang_of(doc, d) } }
                _ => {}
            }
        }
        if self.single > 0 { return self.code(&raw); }
        let raw = raw.strip_prefix('\n').unwrap_or(&raw).trim_end();
        if raw.trim().is_empty() { return; }
        let marks = self.unmark();
        let n = (longest_ticks(raw) + 1).max(3);
        for _ in 0..n { self.out.push('`') }
        if let Some(l) = lang { self.out.push_str(l) }
        for l in raw.lines() { self.out.push('\n'); if l.is_empty() { self.out.push_str(self.prefix.trim_end()) } else { self.out.push_str(&self.prefix); self.out.push_str(l) } }
        self.out.push('\n'); self.out.push_str(&self.prefix);
        for _ in 0..n { self.out.push('`') }
        self.remark(marks);
    }
    /// Code holds plain text only, so the frames that stand in it come behind it.
    fn frames_after(&mut self, doc: &Document, id: NodeId) {
        if self.frames.is_empty() { return }
        let frames = self.frames; for t in doc.descendants(id).filter_map(|d| frames.get(&d)) { self.block(t) }
    }
    /// Starts a block without emphasis around it. `remark` ends it.
    fn unmark(&mut self) -> Vec<(Mark, bool)> {
        self.brk(2);
        let marks = std::mem::take(&mut self.marks);
        if marks.iter().any(|m| m.1) { for m in marks.iter().rev() { if m.1 { self.out.push_str(m.0.s()) } } }
        self.flush();
        marks
    }
    fn remark(&mut self, marks: Vec<(Mark, bool)>) { self.marks = marks; for m in &mut self.marks { m.1 = false } self.brk(2); }
    /// Text that is Markdown already, in its own block; in a cell or a heading on the same line.
    fn block(&mut self, t: &str) {
        if self.single > 0 {
            self.space = true; self.flush(); let mut last = ' ';
            for c in squash(t).chars() { if c == '|' && self.cell > 0 && last != '\\' { self.out.push('\\') } self.out.push(c); last = c; }
            self.space = true; return;
        }
        let marks = self.unmark();
        for (i, l) in t.lines().enumerate() { if i > 0 { self.out.push('\n'); self.out.push_str(if l.is_empty() { self.prefix.trim_end() } else { &self.prefix }); } self.out.push_str(l); }
        self.remark(marks);
    }
    fn sep(&mut self) { self.out.push('\n'); self.out.push_str(&self.prefix); self.out.push('|'); for _ in 0..self.cols { self.out.push_str(" --- |") } }
}
/// Deeper lists and quotes are no longer indented, so output stays linear in page size.
const MAX_PREFIX: usize = 200;
fn longest_ticks(s: &str) -> usize { let (mut m, mut c) = (0, 0); for b in s.bytes() { if b == b'`' { c += 1; m = m.max(c) } else { c = 0 } } m }
fn lang_of(doc: &Document, id: NodeId) -> Option<&str> {
    doc.attr(id, "class").and_then(|c| c.split_ascii_whitespace().find_map(|w| w.strip_prefix("language-").or_else(|| w.strip_prefix("lang-")).or_else(|| w.strip_prefix("highlight-source-"))))
        .or_else(|| doc.attr(id, "data-lang")).or_else(|| doc.attr(id, "data-language"))
        .filter(|l| !l.is_empty() && l.len() < 30 && !l.contains(['`', ' ', '\n']))
}
/// Column count of a data table; None for layout tables (nested table, one column, role=presentation).
fn table_cols(doc: &Document, id: NodeId) -> Option<usize> {
    if matches!(doc.attr(id, "role"), Some("presentation" | "none")) { return None; }
    let (mut max, mut cur, mut below) = (0, 0, Below::default());
    for d in doc.descendants(id) {
        match doc.tag(d) {
            "table" => return None, "tr" => { below.end(cur); max = max.max(cur); cur = 0; }
            "thead" | "tbody" | "tfoot" => { max = max.max(cur); cur = 0; below.0.clear() }
            "td" | "th" => { while below.taken(cur) { cur += 1 } let n = span(doc, d); below.put(cur, n, rows(doc, d)); cur += n }
            _ => {}
        }
    }
    let max = max.max(cur);
    (max > 1).then_some(max.min(1000))
}
fn span(doc: &Document, id: NodeId) -> usize { doc.attr(id, "colspan").and_then(|s| s.trim().parse().ok()).unwrap_or(1).clamp(1, 1000) }
/// 0 means: to the end of this part of the table.
fn rows(doc: &Document, id: NodeId) -> usize { doc.attr(id, "rowspan").and_then(|s| s.trim().parse().ok()).map_or(1, |n: usize| if n == 0 { usize::MAX } else { n }) }
/// How many of the next rows a cell above still covers, by column. Empty in tables without `rowspan`.
#[derive(Default)]
struct Below(Vec<usize>);
impl Below {
    /// Is this place covered? Then the row counts as passed there.
    fn taken(&mut self, col: usize) -> bool { match self.0.get_mut(col) { Some(n) if *n > 0 => { *n -= 1; true } _ => false } }
    fn put(&mut self, col: usize, cols: usize, rows: usize) {
        if rows > 1 && self.0.len() < col + cols { self.0.resize((col + cols).min(1000), 0) }
        for n in self.0.iter_mut().skip(col).take(cols) { *n = if rows > 1 { rows - 1 } else { n.saturating_sub(1) } }
    }
    /// The row ends at this column.
    fn end(&mut self, col: usize) { for n in self.0.iter_mut().skip(col) { *n = n.saturating_sub(1) } }
}

impl Visitor for M<'_> {
    fn enter(&mut self, doc: &Document, id: NodeId) -> bool {
        if self.svg != NIL { match drawing(doc, id) { Drawing::Skip => return false, Drawing::Line if !is_hidden(doc, id) => { self.brk(1); self.acts.push((id, Act::Brk(1))); return true; } _ => {} } }
        let tag = match &doc.node(id).data {
            NodeData::Text(t) => { self.text(t); return false; }
            NodeData::Element { name, .. } => &*name.local,
            NodeData::Document | NodeData::Fragment | NodeData::ShadowRoot { .. } => return true,
            _ => return false,
        };
        if is_unrendered(tag) || is_hidden(doc, id) { return false; }
        match tag {
            "span" => {}
            "div" | "section" | "article" | "main" | "header" | "footer" | "nav" | "aside" | "form" | "body" | "html" | "fieldset" | "figure" | "address" | "details" | "dialog" | "hgroup" | "center" | "search" => { self.brk(2); self.acts.push((id, Act::Brk(2))); }
            "p" | "dl" | "figcaption" | "caption" | "summary" | "legend" => { self.brk(2); self.acts.push((id, Act::Brk(2))); }
            "dt" | "option" | "optgroup" => { self.brk(1); self.acts.push((id, Act::Brk(1))); }
            "dd" => { self.brk(1); if self.single == 0 { self.flush(); self.out.push_str(": "); self.space = false; } self.acts.push((id, Act::Brk(1))); }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if self.single > 0 { self.space = true; self.acts.push((id, Act::Brk(1))); }
                else { self.brk(2); self.head = tag.as_bytes()[1] - b'0'; self.single += 1; self.acts.push((id, Act::Heading)); }
            }
            "a" => match doc.attr(id, "href") {
                Some(h) if !h.trim_start().get(..11).is_some_and(|p| p.eq_ignore_ascii_case("javascript:")) && !self.marks.iter().any(|m| m.0 == Mark::Link) => {
                    self.marks.push((Mark::Link, false)); self.single += 1; self.acts.push((id, Act::Link(absolute(self.base, h))));
                }
                _ => {}
            },
            "strong" | "b" => self.mark(id, Mark::Strong),
            "em" | "i" | "cite" | "dfn" | "var" => self.mark(id, Mark::Em),
            "del" | "s" | "strike" => self.mark(id, Mark::Del),
            "code" | "kbd" | "samp" | "tt" => { let mut t = String::new(); for d in shown_in(doc, id) { if let NodeData::Text(x) = &doc.node(d).data { t.push_str(x) } } self.code(&t); self.frames_after(doc, id); return false; }
            "pre" | "listing" | "xmp" => { self.pre(doc, id); self.frames_after(doc, id); return false; }
            "br" => { if self.single > 0 { self.space = true } else { self.br = self.br.saturating_add(1); self.space = false; } return false; }
            "hr" => { if self.single == 0 { self.brk(2); self.flush(); self.out.push_str("---"); self.brk(2); } return false; }
            "img" => {
                let src = match doc.attr(id, "src") { Some(s) if !s.trim().is_empty() && !s.starts_with("data:") => Some(s), _ => doc.attr(id, "data-src") };
                let alt = squash(doc.attr(id, "alt").unwrap_or(""));
                match src {
                    Some(s) => { self.flush(); self.out.push_str("!["); self.escaped(&alt, false); self.out.push(']'); let u = absolute(self.base, s); self.dest(&u); }
                    None => self.text(&alt),
                }
                return false;
            }
            "input" => {
                if doc.attr(id, "type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")) && matches!(self.lists.last(), Some(_)) && !self.marker.is_empty() {
                    self.flush(); self.out.push_str(if doc.attr(id, "checked").is_some() { "[x]" } else { "[ ]" }); self.space = true;
                }
                return false;
            }
            "ul" | "ol" | "menu" | "dir" => {
                let n = if self.lists.is_empty() { 2 } else { 1 };
                self.brk(n);
                self.lists.push(if tag == "ol" { Some(doc.attr(id, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1)) } else { None });
                self.acts.push((id, Act::List(n)));
            }
            "li" => {
                self.brk(1);
                if self.single > 0 || self.prefix.len() > MAX_PREFIX { self.acts.push((id, Act::Brk(1))); return true; }
                let (p, m) = (self.prefix.len(), self.marker.len());
                if m == 0 { self.first_len = p }
                match self.lists.last_mut() {
                    Some(Some(n)) => { if let Some(v) = doc.attr(id, "value").and_then(|s| s.trim().parse().ok()) { *n = v } let _ = write!(self.marker, "{n}. "); *n = n.saturating_add(1); }
                    _ => self.marker.push_str("- "),
                }
                for _ in 0..self.marker.len() - m { self.prefix.push(' ') }
                self.acts.push((id, Act::Li { prefix: p, marker: m }));
            }
            "blockquote" => {
                self.brk(2);
                if self.single > 0 || self.prefix.len() > MAX_PREFIX { self.acts.push((id, Act::Brk(1))); return true; }
                self.acts.push((id, Act::Quote(self.prefix.len())));
                if !self.marker.is_empty() { self.marker.push_str("> ") }
                self.prefix.push_str("> ");
            }
            "table" => {
                self.brk(2);
                self.acts.push((id, Act::Table { cols: self.cols, rows: self.rows, data: self.data }));
                let c = if self.single > 0 { None } else { table_cols(doc, id) };
                self.data = c.is_some(); self.cols = c.unwrap_or(0); self.rows = 0;
                if self.data { self.below.0.clear() }
            }
            "thead" | "tbody" | "tfoot" if self.data => self.below.0.clear(),
            "tr" => {
                if self.data { self.brk(if self.rows == 0 { 2 } else { 1 }); let at = self.out.len(); self.flush(); self.out.push('|'); self.col = 0; self.acts.push((id, Act::Row(at))); }
                else { self.brk(1); self.acts.push((id, Act::Brk(1))); }
            }
            "td" | "th" => {
                if self.data {
                    self.space = false; while self.below.taken(self.col) { self.out.push_str("  |"); self.col += 1 }
                    self.out.push(' '); self.single += 1; self.cell += 1; self.acts.push((id, Act::Cell(span(doc, id), rows(doc, id))));
                }
                else { self.space = true }
            }
            "iframe" | "frame" => { if let Some(t) = self.frames.get(&id) { let t = t.as_str(); self.block(t) } return false; }
            "svg" => if self.svg == NIL { self.svg = id },
            "object" | "video" | "audio" | "canvas" | "textarea" | "select" | "math" => return false,
            _ => {}
        }
        true
    }
    fn leave(&mut self, _: &Document, id: NodeId) {
        if self.svg == id { self.svg = NIL }
        while self.acts.last().is_some_and(|a| a.0 == id) {
            match self.acts.pop().unwrap().1 {
                Act::Brk(n) => self.brk(n),
                Act::Mark => { if let Some((m, true)) = self.marks.pop() { self.out.push_str(m.s()) } }
                Act::Link(u) => {
                    self.single -= 1;
                    // marks opened inside the link are closed already, so the link is on top
                    if let Some((_, true)) = self.marks.pop() { self.out.push(']'); self.dest(&u); }
                }
                Act::Heading => { self.single -= 1; self.head = 0; self.brk(2); }
                Act::List(n) => { self.lists.pop(); self.brk(n); }
                Act::Quote(p) => { self.prefix.truncate(p); self.low = self.low.min(p); self.nl = 0; self.brk(2); }
                Act::Li { prefix, marker } => {
                    self.prefix.truncate(prefix); self.low = self.low.min(prefix);
                    if !self.marker.is_empty() { self.marker.truncate(marker) }
                    self.nl = 0; self.br = 0; self.brk(1);
                }
                Act::Cell(n, r) => { self.single -= 1; self.cell -= 1; self.space = false; self.out.push_str(" |"); self.below.put(self.col, n, r); self.col += n; for _ in 1..n.min(self.cols) { self.out.push_str("  |") } }
                Act::Row(at) => {
                    self.below.end(self.col);
                    // spacer rows carry nothing
                    if at > 0 && self.out[at..].bytes().all(|b| matches!(b, b'|' | b' ' | b'\n' | b'>')) { self.out.truncate(at); self.space = false; self.brk(if self.rows == 0 { 2 } else { 1 }); return; }
                    while self.col < self.cols { self.out.push_str("  |"); self.col += 1; }
                    self.space = false;
                    if self.rows == 0 { self.sep() }
                    self.rows += 1; self.brk(1);
                }
                Act::Table { cols, rows, data } => { self.cols = cols; self.rows = rows; self.data = data; self.brk(2); }
            }
        }
    }
}
/// GitHub-flavoured Markdown of the subtree. Links and images are made absolute with `base` (or `<base href>`).
pub fn to_markdown(doc: &Document, root: NodeId, base: Option<&Url>) -> String { to_markdown_with(doc, root, base, &Frames::default()) }
/// The same with the Markdown of child frames where they stand.
pub fn to_markdown_with(doc: &Document, root: NodeId, base: Option<&Url>, frames: &Frames) -> String {
    let seen = visible(doc, root, None, true); let doc = seen.as_ref().unwrap_or(doc);
    let base = base_of(doc, base);
    let mut m = M { base: base.as_ref(), frames, out: String::with_capacity(doc.nodes.len() * 12), nl: 0, br: 0, space: false, start: true, prefix: String::new(), low: 0, marker: String::new(), first_len: 0,
        head: 0, single: 0, cell: 0, marks: vec![], lists: vec![], acts: Vec::with_capacity(32), cols: 0, rows: 0, data: false, col: 0, below: Below::default(), svg: NIL };
    walk(doc, root, &mut m);
    let l = m.out.trim_end().len(); m.out.truncate(l);
    if !m.out.is_empty() { m.out.push('\n') }
    m.out
}
