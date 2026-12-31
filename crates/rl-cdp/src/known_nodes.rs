//! What a DevTools client knows of the node tree. Chrome sends a node, and the way to it, before it hands out
//! the node's id; clients such as chromedp look ids up in the tree they were sent and wait for ever otherwise.
//! Here the tree is compared with what was sent only when a command returns nodes, so pages pay nothing for it.
use rl_dom::{DOC, Document, NIL, NodeData, NodeId};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Known(HashMap<u64, Seen>);
struct Seen { parent: u64, attrs: Vec<String>, text: String, kids: Option<Vec<u64>> }
pub type Event = (&'static str, Value);
/// The document as the client sees it: ids and JSON of single nodes (without children).
pub struct View<'a> { pub doc: &'a Document, pub id: &'a dyn Fn(NodeId) -> u64, pub json: &'a dyn Fn(NodeId) -> Value }

fn list(v: &Value) -> Vec<String> { v.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default() }
/// Child nodes a client is told about: whitespace-only text is left out, as in Chrome.
pub fn shown(d: &Document, n: NodeId) -> Vec<NodeId> { d.children(n).filter(|c| !matches!(&d.node(*c).data, NodeData::Text(t) if t.trim().is_empty())).collect() }

impl Known {
    /// A new document was sent as a whole.
    pub fn reset(&mut self, root: &Value) { self.0.clear(); self.learn(root, 0); }
    /// Children of a node were sent as a whole.
    pub fn replace(&mut self, parent: u64, nodes: &Value) {
        for k in self.0.get_mut(&parent).and_then(|s| s.kids.take()).unwrap_or_default() { self.forget(k); }
        let ids = nodes.as_array().into_iter().flatten().filter_map(|n| { self.learn(n, parent); n["nodeId"].as_u64() }).collect();
        if let Some(s) = self.0.get_mut(&parent) { s.kids = Some(ids); }
    }
    fn learn(&mut self, v: &Value, parent: u64) {
        let Some(id) = v["nodeId"].as_u64() else { return };
        let kids = v["children"].as_array().map(|a| a.iter().filter_map(|k| k["nodeId"].as_u64()).collect());
        self.0.insert(id, Seen { parent, attrs: list(&v["attributes"]), text: v["nodeValue"].as_str().unwrap_or("").into(), kids });
        for k in ["children", "shadowRoots"] { for c in v[k].as_array().into_iter().flatten() { self.learn(c, id); } }
        for k in ["templateContent", "contentDocument"] { self.learn(&v[k], id); }
    }
    fn forget(&mut self, id: u64) { if let Some(s) = self.0.remove(&id) { for k in s.kids.unwrap_or_default() { self.forget(k); } } }

    /// Events that bring the client up to date with these nodes and the way to them. Nothing before the client asked for the document.
    pub fn sync(&mut self, v: &View, nodes: &[NodeId]) -> Vec<Event> {
        let mut out = vec![];
        if !self.0.contains_key(&(v.id)(DOC)) { return out; }
        let mut done = HashSet::new();
        for &n in nodes {
            if n as usize >= v.doc.nodes.len() { continue; }
            let mut way = vec![n];
            while let Some(p) = above(v.doc, way[way.len() - 1]) { way.push(p); }
            let top = way[way.len() - 1];
            if top != DOC && !self.0.contains_key(&(v.id)(top)) {
                let j = (v.json)(top);
                self.learn(&j, 0);
                out.push(("DOM.setChildNodes", json!({ "parentId": 0, "nodes": [j] })));
            }
            while let Some(p) = way.pop() {
                if !done.insert((p, way.is_empty())) { continue; }
                if let Some(&next) = way.last() { if v.doc.node(next).parent == p { self.kids(v, p, true, &mut out); } else { self.inner(v, p, next, &mut out); } }
                else { self.kids(v, p, false, &mut out); }
                self.own(v, p, &mut out);
            }
        }
        out
    }
    /// Attributes and text of one node
    fn own(&mut self, v: &View, n: NodeId, out: &mut Vec<Event>) {
        let id = (v.id)(n);
        let Some(s) = self.0.get_mut(&id) else { return };
        match &v.doc.node(n).data {
            NodeData::Element { .. } => {
                let new = list(&(v.json)(n)["attributes"]);
                if new == s.attrs { return; }
                for a in s.attrs.chunks(2) { if !new.chunks(2).any(|b| b[0] == a[0]) { out.push(("DOM.attributeRemoved", json!({ "nodeId": id, "name": a[0] }))); } }
                for b in new.chunks(2) { if !s.attrs.chunks(2).any(|a| a == b) { out.push(("DOM.attributeModified", json!({ "nodeId": id, "name": b[0], "value": b[1] }))); } }
                s.attrs = new;
            }
            NodeData::Text(t) | NodeData::Comment(t) if *t != s.text => { s.text = t.to_string(); out.push(("DOM.characterDataModified", json!({ "nodeId": id, "characterData": s.text }))); }
            _ => {}
        }
    }
    fn kids(&mut self, v: &View, n: NodeId, open: bool, out: &mut Vec<Event>) {
        let id = (v.id)(n);
        let now = shown(v.doc, n);
        let ids: Vec<u64> = now.iter().map(|k| (v.id)(*k)).collect();
        let Some(old) = self.0.get(&id).map(|s| s.kids.clone()) else { return };
        let Some(old) = old else {
            if open { self.send_all(v, id, &now, out); }
            return;
        };
        if old != ids {
            let have: HashSet<_> = ids.iter().copied().collect();
            let had: HashSet<_> = old.iter().copied().collect();
            if !old.iter().filter(|k| have.contains(k)).eq(ids.iter().filter(|k| had.contains(k))) { self.send_all(v, id, &now, out); return; }
            for k in old.iter().filter(|k| !have.contains(k)) { self.forget(*k); out.push(("DOM.childNodeRemoved", json!({ "parentNodeId": id, "nodeId": k }))); }
            let mut prev = 0;
            for (k, kid) in now.iter().zip(&ids) {
                if !had.contains(kid) {
                    self.leave(*kid, id, out);
                    let j = (v.json)(*k);
                    self.learn(&j, id);
                    out.push(("DOM.childNodeInserted", json!({ "parentNodeId": id, "previousNodeId": prev, "node": j })));
                }
                prev = *kid;
            }
            if let Some(s) = self.0.get_mut(&id) { s.kids = Some(ids); }
        }
        for k in now { if !v.doc.is_element(k) { self.own(v, k, out); } }
    }
    fn send_all(&mut self, v: &View, id: u64, now: &[NodeId], out: &mut Vec<Event>) {
        for k in now { self.leave((v.id)(*k), id, out); }
        let j = json!(now.iter().map(|k| (v.json)(*k)).collect::<Vec<_>>());
        self.replace(id, &j);
        out.push(("DOM.setChildNodes", json!({ "parentId": id, "nodes": j })));
    }
    /// A node that the client knows below another parent moves.
    fn leave(&mut self, kid: u64, parent: u64, out: &mut Vec<Event>) {
        let Some(old) = self.0.get(&kid).map(|s| s.parent).filter(|p| *p != parent) else { return };
        let Some(l) = self.0.get_mut(&old).and_then(|s| s.kids.as_mut()) else { return };
        l.retain(|x| *x != kid);
        self.forget(kid);
        out.push(("DOM.childNodeRemoved", json!({ "parentNodeId": old, "nodeId": kid })));
    }
    /// Shadow root or template content that came after the element was sent
    fn inner(&mut self, v: &View, host: NodeId, root: NodeId, out: &mut Vec<Event>) {
        let id = (v.id)(host);
        if self.0.contains_key(&(v.id)(root)) { return; }
        let j = (v.json)(root);
        self.learn(&j, id);
        out.push(("DOM.shadowRootPushed", json!({ "hostId": id, "root": j })));
    }
}
fn above(d: &Document, n: NodeId) -> Option<NodeId> {
    let p = d.node(n).parent;
    if p != NIL { return Some(p); }
    match &d.node(n).data { NodeData::ShadowRoot { host, .. } if *host != NIL => Some(*host), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(d: &Document, n: NodeId) -> Value {
        let mut v = json!({ "nodeId": n as u64 + 1, "nodeValue": "", "childNodeCount": d.children(n).count() });
        if d.is_element(n) { v["attributes"] = json!(d.attrs(n).iter().flat_map(|a| [a.name.local.to_string(), a.value.to_string()]).collect::<Vec<_>>()); }
        if let NodeData::Text(t) = &d.node(n).data { v["nodeValue"] = json!(&**t); }
        v
    }
    fn sync(k: &mut Known, d: &Document, n: &[NodeId]) -> Vec<String> {
        k.sync(&View { doc: d, id: &|n| n as u64 + 1, json: &|n| node(d, n) }, n).into_iter().map(|(m, p)| {
            let ids = |v: &Value| v.as_array().into_iter().flatten().map(|n| n["nodeId"].to_string()).collect::<Vec<_>>().join(",");
            match m {
                "DOM.setChildNodes" => format!("set {} [{}]", p["parentId"], ids(&p["nodes"])),
                "DOM.childNodeInserted" => format!("add {} after {} in {}", p["node"]["nodeId"], p["previousNodeId"], p["parentNodeId"]),
                "DOM.childNodeRemoved" => format!("del {} in {}", p["nodeId"], p["parentNodeId"]),
                "DOM.attributeModified" => format!("attr {} {}={}", p["nodeId"], p["name"], p["value"]),
                "DOM.attributeRemoved" => format!("attr {} -{}", p["nodeId"], p["name"]),
                "DOM.characterDataModified" => format!("text {} {}", p["nodeId"], p["characterData"]),
                _ => m.to_string(),
            }
        }).collect()
    }
    /// Document 1 > html 2 > body 3 > (p 4 > text 5), div 6
    fn tree() -> (Document, [NodeId; 5]) {
        let mut d = Document::new();
        let html = d.create_element("html"); d.append(DOC, html);
        let body = d.create_element("body"); d.append(html, body);
        let p = d.create_element("p"); d.append(body, p);
        let t = d.create_text("one"); d.append(p, t);
        let div = d.create_element("div"); d.append(body, div);
        (d, [html, body, p, t, div])
    }
    fn known(d: &Document) -> Known { let mut k = Known::default(); let mut r = node(d, DOC); r["children"] = json!([node(d, 1)]); k.reset(&r); k }

    #[test]
    fn silent_until_the_document_was_asked_for() { let (d, n) = tree(); assert!(sync(&mut Known::default(), &d, &[n[2]]).is_empty()); }
    #[test]
    fn sends_the_way_to_a_node_once() {
        let (d, [html, body, p, t, div]) = tree();
        let mut k = known(&d);
        assert_eq!(sync(&mut k, &d, &[p]), [format!("set {} [{}]", html + 1, body + 1), format!("set {} [{},{}]", body + 1, p + 1, div + 1)]);
        assert!(sync(&mut k, &d, &[p, div]).is_empty());
        assert_eq!(sync(&mut k, &d, &[p, t]), [format!("set {} [{}]", p + 1, t + 1)]);
    }
    #[test]
    fn sends_changes_of_the_page() {
        let (mut d, [_, body, p, t, div]) = tree();
        let mut k = known(&d);
        sync(&mut k, &d, &[t]);
        d.set_attr(p, "class", "x");
        let i = d.create_element("i"); d.insert_before(body, i, div);
        assert_eq!(sync(&mut k, &d, &[p]), [format!("add {} after {} in {}", i + 1, p + 1, body + 1), format!("attr {} \"class\"=\"x\"", p + 1)]);
        d.remove_attr(p, "class"); d.detach(i);
        assert_eq!(sync(&mut k, &d, &[p]), [format!("del {} in {}", i + 1, body + 1), format!("attr {} -\"class\"", p + 1)]);
        d.nodes[t as usize].data = NodeData::Text("two".into());
        assert_eq!(sync(&mut k, &d, &[p]), [format!("text {} \"two\"", t + 1)]);
    }
    #[test]
    fn a_moved_node_leaves_its_old_parent_first() {
        let (mut d, [_, body, p, t, div]) = tree();
        let mut k = known(&d);
        sync(&mut k, &d, &[t, div]);
        d.detach(p); d.append(div, p);
        let e = sync(&mut k, &d, &[t]);
        assert_eq!(e, [format!("del {} in {}", p + 1, body + 1), format!("set {} [{}]", div + 1, p + 1), format!("set {} [{}]", p + 1, t + 1)]);
        assert!(sync(&mut k, &d, &[t, div]).is_empty());
    }
    #[test]
    fn a_detached_tree_hangs_on_nothing() {
        let (mut d, _) = tree();
        let mut k = known(&d);
        let (a, b) = (d.create_element("a"), d.create_element("b")); d.append(a, b);
        assert_eq!(sync(&mut k, &d, &[b]), [format!("set 0 [{}]", a + 1), format!("set {} [{}]", a + 1, b + 1)]);
        assert!(sync(&mut k, &d, &[b]).is_empty());
    }
}
