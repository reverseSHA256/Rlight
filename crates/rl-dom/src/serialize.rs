//! HTML output and node cloning. Walks are iterative, so deep trees cannot overflow the stack.
use crate::{Document, NIL, NodeData, NodeId};
use html5ever::{local_name, ns};

fn is_void(tag: &str) -> bool {
    matches!(tag, "area" | "base" | "basefont" | "bgsound" | "br" | "col" | "embed" | "frame" | "hr" | "img" | "input" | "keygen" | "link" | "meta" | "param" | "source" | "track" | "wbr")
}
fn is_raw(tag: &str) -> bool { matches!(tag, "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript") }

fn escape(out: &mut String, s: &str, attr: bool) {
    let b = s.as_bytes();
    let mut from = 0;
    for i in 0..b.len() {
        let (r, n) = match b[i] {
            b'&' => ("&amp;", 1), b'<' => ("&lt;", 1), b'>' => ("&gt;", 1),
            b'"' if attr => ("&quot;", 1),
            0xC2 if b[i + 1] == 0xA0 => ("&nbsp;", 2),
            _ => continue,
        };
        out.push_str(&s[from..i]); out.push_str(r); from = i + n;
    }
    out.push_str(&s[from..]);
}

impl Document {
    pub fn outer_html(&self, id: NodeId) -> String { let mut s = String::with_capacity(256); self.write_html(id, true, &mut s); s }
    pub fn inner_html(&self, id: NodeId) -> String { let mut s = String::with_capacity(256); self.write_html(id, false, &mut s); s }

    fn html_name(&self, id: NodeId) -> Option<&str> { self.qual_name(id).filter(|n| n.ns == ns!(html)).map(|n| &*n.local) }

    fn write_html(&self, root: NodeId, outer: bool, out: &mut String) {
        let mut n = if outer { self.open(root, out); root } else {
            if let NodeData::Element { template, .. } = self.node(root).data && template != NIL { return self.write_html(template, false, out); }
            if self.html_name(root).is_some_and(is_void) { return; }
            root
        };
        loop {
            let first = self.node(n).first;
            if first != NIL && !self.html_name(n).is_some_and(is_void) { n = first; self.open(n, out); continue; }
            loop {
                if n == root { if outer { self.close(n, out); } return; }
                self.close(n, out);
                let Some(node) = self.nodes.get(n as usize) else { return };
                if node.next != NIL { n = node.next; self.open(n, out); break; }
                n = node.parent;
            }
        }
    }
    fn open(&self, id: NodeId, out: &mut String) {
        let node = self.node(id);
        match &node.data {
            NodeData::Element { name, attrs, template, .. } => {
                out.push('<');
                if let Some(p) = &name.prefix && !p.is_empty() { out.push_str(p); out.push(':'); }
                out.push_str(&name.local);
                for a in attrs {
                    out.push(' ');
                    if let Some(p) = &a.name.prefix && !p.is_empty() { out.push_str(p); out.push(':'); }
                    out.push_str(&a.name.local);
                    out.push_str("=\""); escape(out, &a.value, true); out.push('"');
                }
                out.push('>');
                if *template != NIL { self.write_html(*template, false, out); }
            }
            NodeData::Text(t) => if node.parent != NIL && self.html_name(node.parent).is_some_and(is_raw) { out.push_str(t) } else { escape(out, t, false) },
            NodeData::Comment(t) => { out.push_str("<!--"); out.push_str(t); out.push_str("-->"); }
            NodeData::Pi { target, data } => { out.push_str("<?"); out.push_str(target); out.push(' '); out.push_str(data); out.push('>'); }
            NodeData::Doctype { name, .. } => { out.push_str("<!DOCTYPE "); out.push_str(name); out.push('>'); }
            NodeData::Document | NodeData::Fragment | NodeData::ShadowRoot { .. } => {}
        }
    }
    fn close(&self, id: NodeId, out: &mut String) {
        if let NodeData::Element { name, .. } = &self.node(id).data {
            if name.ns == ns!(html) && is_void(&name.local) { return; }
            out.push_str("</");
            if let Some(p) = &name.prefix && !p.is_empty() { out.push_str(p); out.push(':'); }
            out.push_str(&name.local); out.push('>');
        }
    }

    fn clone_one(&mut self, id: NodeId, deep: bool) -> NodeId {
        let data = match &self.node(id).data {
            NodeData::Element { name, attrs, template, .. } => {
                let (name, attrs, template) = (name.clone(), attrs.clone(), *template);
                let is_template = name.ns == ns!(html) && name.local == local_name!("template");
                let new = self.create_element_ns(name, attrs);
                if deep && is_template && template != NIL {
                    let f = self.clone_node(template, true);
                    if let NodeData::Element { template, .. } = self.node(new).data { self.insert(template, f, NIL) }
                }
                return new;
            }
            NodeData::Document | NodeData::ShadowRoot { .. } => NodeData::Fragment,
            d => d.clone(),
        };
        self.create(data)
    }
    /// Detached copy. Shadow roots are not copied; a document is copied as a fragment.
    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> NodeId {
        let new = self.clone_one(id, deep);
        if !deep { return new; }
        let (mut src, mut dst_parent) = (id, new);
        loop {
            let first = self.node(src).first;
            if first != NIL { src = first; }
            else {
                loop {
                    if src == id { return new; }
                    let n = self.node(src);
                    if n.next != NIL { src = n.next; break; }
                    src = n.parent;
                    dst_parent = self.node(dst_parent).parent;
                }
            }
            let c = self.clone_one(src, true);
            // After a copy, `dst_parent` is the copy of src's parent; step into the copy when src has children.
            self.append(dst_parent, c);
            if self.node(src).first != NIL { dst_parent = c; }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::*;
    #[test] fn html_round_trip() {
        let h = "<!DOCTYPE html><html><head><style>a>b{}</style></head><body><p title=\"&quot;&amp;\">a&nbsp;&lt;<br>b</p><!--c--><svg viewBox=\"0 0 1 1\"><path d=\"M0\"></path></svg><template><i>1</i></template></body></html>";
        let d = parse_document(h, true);
        assert_eq!(d.outer_html(DOC), h);
        let p = d.find_tag("p");
        assert_eq!(d.inner_html(p), "a&nbsp;&lt;<br>b");
        assert_eq!(d.outer_html(d.find_tag("br")), "<br>");
    }
    #[test] fn cloning() {
        let h = "<div a=\"1\"><p>x<b>y<i></i></b>z</p><template><u>t</u></template><p></p><ul><li>1</li><li><b>2</b></li></ul>tail</div>";
        let mut d = parse_document(h, true);
        let div = d.find_tag("div");
        let c = d.clone_node(div, true);
        assert_eq!(d.outer_html(c), h);
        assert_eq!(d.node(c).parent, NIL);
        let s = d.clone_node(div, false);
        assert_eq!(d.outer_html(s), "<div a=\"1\"></div>");
    }
}
