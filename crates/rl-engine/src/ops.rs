//! Native functions behind `rl.op`. The table order is the snapshot's reference table.
use crate::{page::{self, Frame, PageInner}, worker};
use rl_dom::{NIL, NodeData, NodeId};
use std::{cell::Cell, rc::Rc};
use v8::MapFnTo;

/// Who is running JS right now on this thread.
pub struct Cur { pub page: Rc<PageInner>, pub frame: Rc<Frame>, pub world: u32 }
thread_local!(static CUR: Cell<*const Cur> = const { Cell::new(std::ptr::null()) });
pub struct CurGuard(*const Cur);
impl Drop for CurGuard { fn drop(&mut self) { CUR.set(self.0) } }
pub fn enter(c: &Cur) -> CurGuard { CurGuard(CUR.replace(c)) }
/// Valid only inside a native callback: `Cur` lives on the stack of `Frame::js` for the whole call.
pub fn cur<'a>() -> Option<&'a Cur> { let p = CUR.get(); if p.is_null() { None } else { Some(unsafe { &*p }) } }

pub type Args<'s> = v8::FunctionCallbackArguments<'s>;

pub fn js_str<'s>(s: &v8::PinScope<'s, '_>, t: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(s, t).map(Into::into).unwrap_or_else(|| v8::String::empty(s).into())
}
pub fn key<'s>(s: &v8::PinScope<'s, '_>, t: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new_from_utf8(s, t.as_bytes(), v8::NewStringType::Internalized).unwrap().into()
}
pub fn throw(s: &v8::PinScope, name: &str, msg: &str) {
    let m = v8::String::new(s, msg).unwrap_or_else(|| v8::String::empty(s));
    let e = if name == "TypeError" { v8::Exception::type_error(s, m) } else if name == "RangeError" { v8::Exception::range_error(s, m) } else { v8::Exception::error(s, m) };
    if !matches!(name, "TypeError" | "RangeError" | "Error") { if let Ok(o) = v8::Local::<v8::Object>::try_from(e) { let (k, v) = (key(s, "name"), js_str(s, name)); o.set(s, k, v); } }
    s.throw_exception(e);
}
pub fn int(s: &v8::PinScope, a: &Args, n: i32) -> i32 { let v = a.get(n); if let Ok(i) = v8::Local::<v8::Int32>::try_from(v) { i.value() } else { v.int32_value(s).unwrap_or(-1) } }
fn num(s: &v8::PinScope, a: &Args, n: i32) -> f64 { a.get(n).number_value(s).unwrap_or(0.0) }
/// The text of an argument. The op ends with a RangeError in the page when it is too long: nothing else is done then.
pub fn text(s: &v8::PinScope, v: v8::Local<v8::Value>) -> String {
    crate::js_text::read(s, v).unwrap_or_else(|e| { throw(s, "RangeError", &format!("Invalid string length: {e}")); std::panic::resume_unwind(Box::new(e)) })
}
fn st(s: &v8::PinScope, a: &Args, n: i32) -> String { text(s, a.get(n)) }
fn opt(s: &v8::PinScope, a: &Args, n: i32) -> Option<String> { let v = a.get(n); if v.is_null_or_undefined() { None } else { Some(text(s, v)) } }
fn yes(s: &v8::PinScope, a: &Args, n: i32) -> bool { a.get(n).boolean_value(s) }
pub fn bytes(v: v8::Local<v8::Value>) -> Option<Vec<u8>> {
    if let Ok(b) = v8::Local::<v8::ArrayBufferView>::try_from(v) { let mut o = vec![0u8; b.byte_length()]; b.copy_contents(&mut o); return Some(o); }
    if let Ok(b) = v8::Local::<v8::ArrayBuffer>::try_from(v) { return b.data().map(|p| unsafe { std::slice::from_raw_parts(p.as_ptr() as *const u8, b.byte_length()) }.to_vec()).or(Some(vec![])); }
    None
}
pub fn u8a<'s>(s: &v8::PinScope<'s, '_>, b: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let n = b.len();
    let ab = if n == 0 { v8::ArrayBuffer::new(s, 0) } else { let st = v8::ArrayBuffer::new_backing_store_from_vec(b).make_shared(); v8::ArrayBuffer::with_backing_store(s, &st) };
    v8::Uint8Array::new(s, ab, 0, n).unwrap().into()
}
pub fn str_list<'s, S: AsRef<str>>(s: &v8::PinScope<'s, '_>, l: &[S]) -> v8::Local<'s, v8::Value> {
    let v: Vec<v8::Local<v8::Value>> = l.iter().map(|x| js_str(s, x.as_ref())).collect();
    v8::Array::new_with_elements(s, &v).into()
}
pub fn list_arg(s: &v8::PinScope, v: v8::Local<v8::Value>) -> Vec<String> {
    let Ok(a) = v8::Local::<v8::Array>::try_from(v) else { return vec![] };
    (0..a.length()).filter_map(|i| a.get_index(s, i)).map(|x| text(s, x)).collect()
}
fn pairs(l: Vec<String>) -> Vec<(String, String)> { let mut o = vec![]; let mut i = l.into_iter(); while let (Some(a), Some(b)) = (i.next(), i.next()) { o.push((a, b)) } o }
pub fn ids<'s>(s: &v8::PinScope<'s, '_>, l: &[NodeId]) -> v8::Local<'s, v8::Value> {
    let v: Vec<v8::Local<v8::Value>> = l.iter().map(|&x| v8::Integer::new(s, id(x)).into()).collect();
    v8::Array::new_with_elements(s, &v).into()
}
fn numbers<'s>(s: &v8::PinScope<'s, '_>, l: &[f32]) -> v8::Local<'s, v8::Value> { let v: Vec<v8::Local<v8::Value>> = l.iter().map(|&x| v8::Number::new(s, x as f64).into()).collect(); v8::Array::new_with_elements(s, &v).into() }
fn node_list(v: v8::Local<v8::Value>) -> Vec<NodeId> { bytes(v).unwrap_or_default().as_chunks::<4>().0.iter().map(|b| i32::from_ne_bytes(*b) as NodeId).collect() }
fn doubles<'s>(s: &v8::PinScope<'s, '_>, v: Vec<f64>) -> v8::Local<'s, v8::Value> {
    let b: Vec<u8> = v.iter().flat_map(|x| x.to_ne_bytes()).collect(); let st = v8::ArrayBuffer::new_backing_store_from_vec(b).make_shared();
    let b = v8::ArrayBuffer::with_backing_store(s, &st); v8::Float64Array::new(s, b, 0, v.len()).unwrap().into()
}
#[inline] fn id(n: NodeId) -> i32 { if n == NIL { -1 } else { n as i32 } }

macro_rules! ops {
    ($( $name:ident ( $s:ident, $a:ident, $rv:ident, $c:ident ) $body:block )*) => {
        #[allow(non_snake_case, unused_variables, unused_mut)]
        mod f { use super::*; $( pub fn $name<'s>($s: &mut v8::PinScope<'s, '_>, $a: v8::FunctionCallbackArguments<'s>, mut $rv: v8::ReturnValue<'s>) {
            let Some($c) = cur() else { throw($s, "Error", concat!("rl.op.", stringify!($name), " needs a page")); return };
            let own = if $c.page.multi.get() { crate::frames::own($s, $c) } else { None }; let $c: &Cur = own.as_ref().unwrap_or($c);
            // a panic must not cross into V8: that would end the whole process
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| $body));
            if ok.is_err_and(|e| !e.is::<crate::js_text::TooLong>()) { let t = concat!("internal error in ", stringify!($name)); $c.page.emit(|| crate::PageEvent::Exception { text: t.into(), stack: None, world: $c.world }); throw($s, "Error", t) } } )* }
        pub fn table() -> Vec<(&'static str, v8::FunctionCallback)> { vec![ $( (stringify!($name), f::$name.map_fn_to()) ),* ] }
    }
}
/// node id argument, checked against the arena
macro_rules! node { ($s:ident, $a:ident, $n:expr, $d:ident) => {{ let i = int($s, &$a, $n); if i < 0 || i as usize >= $d.nodes.len() { return; } i as NodeId }} }
fn opt_node(i: i32, d: &rl_dom::Document) -> NodeId { if i < 0 || i as usize >= d.nodes.len() { NIL } else { i as NodeId } }

ops! {
    nodeType(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(match d.node(n).data { NodeData::Element { .. } => 1, NodeData::Text(_) => 3, NodeData::Pi { .. } => 7, NodeData::Comment(_) => 8, NodeData::Document => 9, NodeData::Doctype { .. } => 10, _ => 11 }) }
    name(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); let v = match &d.node(n).data {
        NodeData::Element { name, .. } => match &name.prefix { Some(p) if !p.is_empty() => js_str(s, &format!("{}:{}", p, name.local)), _ => key(s, &name.local) },
        NodeData::Doctype { name, .. } => js_str(s, name), NodeData::Pi { target, .. } => js_str(s, target),
        NodeData::Text(_) => key(s, "#text"), NodeData::Comment(_) => key(s, "#comment"), NodeData::Document => key(s, "#document"), _ => key(s, "#document-fragment") }; rv.set(v) }
    local(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(key(s, d.tag(n))) }
    ns(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.qual_name(n) { Some(q) if !q.ns.is_empty() => rv.set(key(s, &q.ns)), _ => rv.set_null() } }
    prefix(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.qual_name(n).and_then(|q| q.prefix.as_ref()) { Some(p) => rv.set(js_str(s, p)), None => rv.set_null() } }
    doctypeIds(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); if let NodeData::Doctype { public_id, system_id, .. } = &d.node(n).data { rv.set(str_list(s, &[public_id, system_id])) } }
    parent(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(id(d.node(n).parent)) }
    first(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(id(d.node(n).first)) }
    last(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(id(d.node(n).last)) }
    prev(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(id(d.node(n).prev)) }
    next(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(id(d.node(n).next)) }
    childIds(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); let v: Vec<_> = d.children(n).collect(); rv.set(ids(s, &v)) }
    contains(s, a, rv, c) { let d = c.frame.dom.borrow(); let x = node!(s, a, 0, d); let y = node!(s, a, 1, d); rv.set_bool(d.contains(x, y)) }
    isConnected(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_bool(page::connected(&d, n)) }
    data(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match &d.node(n).data { NodeData::Text(t) | NodeData::Comment(t) | NodeData::Pi { data: t, .. } => rv.set(js_str(s, t)), _ => rv.set_null() } }
    setData(s, a, rv, c) { let t = st(s, &a, 1); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); d.version += 1; match &mut d.node_mut(n).data { NodeData::Text(x) | NodeData::Comment(x) | NodeData::Pi { data: x, .. } => *x = t, _ => {} } }
    textContent(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(js_str(s, &d.text_content(n))) }
    setTextContent(s, a, rv, c) { let t = st(s, &a, 1); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); let (v0, k) = (d.version, d.node(n).first); let same = c.page.proof.on() && if k == NIL { t.is_empty() } else { d.node(k).next == NIL && !t.is_empty() && matches!(&d.node(k).data, NodeData::Text(x) if *x == t) }; while d.node(n).first != NIL { let k = d.node(n).first; d.detach(k) } if !t.is_empty() { let x = d.create_text(t); d.append(n, x) } if same { c.frame.quiet.set(c.frame.quiet.get() + d.version - v0) } drop(d); crate::frames::sweep(&c.frame) }
    getAttr(s, a, rv, c) { let k = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match page::attr_q(&d, n, &k) { Some(v) => rv.set(js_str(s, v)), None => rv.set_null() } }
    setAttr(s, a, rv, c) { let (k, v) = (st(s, &a, 1), st(s, &a, 2)); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); c.frame.set_attr(&mut d, n, &k, &v) }
    setAttrNS(s, a, rv, c) { let (ns, q, v) = (opt(s, &a, 1).unwrap_or_default(), st(s, &a, 2), st(s, &a, 3)); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); page::set_attr_ns(&mut d, n, &ns, &q, &v) }
    removeAttr(s, a, rv, c) { let k = st(s, &a, 1); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); if page::attr_q(&d, n, &k).is_none() { c.frame.same() } d.version += 1; if let NodeData::Element { attrs, .. } = &mut d.node_mut(n).data { attrs.retain(|x| !page::qname_is(&x.name, &k)) } }
    attrs(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); let mut v = vec![]; for x in d.attrs(n) { v.push(page::qname(&x.name)); v.push(x.name.ns.to_string()); v.push(x.value.to_string()) } rv.set(str_list(s, &v)) }
    createElement(s, a, rv, c) { let t = st(s, &a, 0); rv.set_int32(id(c.frame.dom.borrow_mut().create_element(&t))) }
    createElementNS(s, a, rv, c) { let (ns, q) = (opt(s, &a, 0).unwrap_or_default(), st(s, &a, 1)); rv.set_int32(id(page::create_ns(&mut c.frame.dom.borrow_mut(), &ns, &q))) }
    createText(s, a, rv, c) { let t = st(s, &a, 0); rv.set_int32(id(c.frame.dom.borrow_mut().create_text(t))) }
    createComment(s, a, rv, c) { let t = st(s, &a, 0); rv.set_int32(id(c.frame.dom.borrow_mut().create(NodeData::Comment(t)))) }
    createFragment(s, a, rv, c) { rv.set_int32(id(c.frame.dom.borrow_mut().create(NodeData::Fragment))) }
    createPI(s, a, rv, c) { let (t, x) = (st(s, &a, 0), st(s, &a, 1)); rv.set_int32(id(c.frame.dom.borrow_mut().create(NodeData::Pi { target: t, data: x }))) }
    createDoctype(s, a, rv, c) { let (n, p, y) = (st(s, &a, 0), st(s, &a, 1), st(s, &a, 2)); rv.set_int32(id(c.frame.dom.borrow_mut().create(NodeData::Doctype { name: n, public_id: p, system_id: y }))) }
    insert(s, a, rv, c) { let b = int(s, &a, 2); let mut d = c.frame.dom.borrow_mut(); let p = node!(s, a, 0, d); let k = node!(s, a, 1, d); let b = opt_node(b, &d);
        if page::holds(&d, k, p) { drop(d); throw(s, "HierarchyRequestError", "The new child element contains the parent."); return }
        if b != NIL && d.node(b).parent != p { drop(d); throw(s, "NotFoundError", "The node before which the new node is to be inserted is not a child of this node."); return }
        d.insert(p, k, b); let meta = d.tag(k) == "meta"; drop(d); if meta { c.frame.csp_look(Some(s)) } if !c.frame.idle_scripts.borrow().is_empty() { page::idle_scripts(s, c) } }
    detach(s, a, rv, c) { let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); d.detach(n); drop(d); crate::frames::sweep(&c.frame) }
    clone(s, a, rv, c) { let deep = yes(s, &a, 1); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); rv.set_int32(id(d.clone_node(n, deep))) }
    innerHTML(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(js_str(s, &d.inner_html(n))) }
    outerHTML(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(js_str(s, &d.outer_html(n))) }
    setInnerHTML(s, a, rv, c) { let h = st(s, &a, 1); let n = { let d = c.frame.dom.borrow(); node!(s, a, 0, d) };
        let target = { let mut d = c.frame.dom.borrow_mut(); let t = match d.node(n).data { NodeData::Element { template, .. } if template != NIL => template, _ => n }; while d.node(t).first != NIL { let k = d.node(t).first; d.detach(k) } t }; crate::frames::sweep(&c.frame);
        if h.is_empty() { return } if !h.contains(['<', '&', '\0', '\r']) { let mut d = c.frame.dom.borrow_mut(); let x = d.create_text(h); d.append(target, x); return }
        let ctx = match c.frame.dom.borrow().node(n).data { NodeData::ShadowRoot { host, .. } => host, _ => n };
        let f = rl_dom::parse_fragment(&c.frame.dom, ctx, &h); c.frame.dom.borrow_mut().insert(target, f, NIL) }
    parseFragment(s, a, rv, c) { let h = st(s, &a, 1); let n = { let d = c.frame.dom.borrow(); node!(s, a, 0, d) }; rv.set_int32(id(rl_dom::parse_fragment(&c.frame.dom, n, &h))) }
    parseDocument(s, a, rv, c) { let h = st(s, &a, 0); let src = rl_dom::parse_document(&h, false); let shown = c.frame.csp.is_some(); if shown { c.frame.csp_scan() } let n = page::adopt(&mut c.frame.dom.borrow_mut(), &src); if shown { c.frame.csp.skip(c.frame.dom.borrow().nodes.len()) } rv.set_int32(id(n)) }
    query(s, a, rv, c) { rv.set_int32(-1); let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.query(n, &q) { Ok(r) => rv.set_int32(r.map(id).unwrap_or(-1)), Err(e) => { drop(d); throw(s, "SyntaxError", &e) } } }
    queryAll(s, a, rv, c) { let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.query_all(n, &q) { Ok(r) => rv.set(ids(s, &r)), Err(e) => { drop(d); throw(s, "SyntaxError", &e) } } }
    matches(s, a, rv, c) { let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.matches(n, &q) { Ok(r) => rv.set_bool(r), Err(e) => { drop(d); throw(s, "SyntaxError", &e) } } }
    closest(s, a, rv, c) { rv.set_int32(-1); let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); match d.closest(n, &q) { Ok(r) => rv.set_int32(r.map(id).unwrap_or(-1)), Err(e) => { drop(d); throw(s, "SyntaxError", &e) } } }
    byId(s, a, rv, c) { rv.set_int32(-1); let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_int32(d.by_id(n, &q).map(id).unwrap_or(-1)) }
    byTag(s, a, rv, c) { let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(ids(s, &d.by_tag(n, &q))) }
    byClass(s, a, rv, c) { let q = st(s, &a, 1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set(ids(s, &d.by_class(n, &q))) }
    template(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); if let NodeData::Element { template, .. } = d.node(n).data { rv.set_int32(id(template)) } }
    attachShadow(s, a, rv, c) { let open = yes(s, &a, 1); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); let r = d.create(NodeData::ShadowRoot { host: n, open }); d.version += 1; if let NodeData::Element { shadow, .. } = &mut d.node_mut(n).data { *shadow = r } rv.set_int32(id(r)) }
    shadow(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); if let NodeData::Element { shadow, .. } = d.node(n).data { rv.set_int32(id(shadow)) } }
    shadowHost(s, a, rv, c) { rv.set_int32(-1); let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); if let NodeData::ShadowRoot { host, .. } = d.node(n).data { rv.set_int32(id(host)) } }
    rect(s, a, rv, c) { page::want_layout(c); let n = int(s, &a, 0); let r = if n < 0 { [0.0; 4] } else { c.frame.rect(n as NodeId) }; let v: Vec<v8::Local<v8::Value>> = r.iter().map(|&x| v8::Number::new(s, x as f64).into()).collect(); rv.set(v8::Array::new_with_elements(s, &v).into()) }
    computed(s, a, rv, c) { page::want_layout(c); let p = st(s, &a, 1); let n = int(s, &a, 0); if n < 0 { return } /* 1: of ::before, 2: of ::after */ let k = if a.length() > 2 { int(s, &a, 2) } else { 0 }; let v = crate::layout_provider().and_then(|l| c.frame.style_view(|w| if k > 0 { l.computed_pseudo(w, n as NodeId, k == 2, &p) } else { l.computed(w, n as NodeId, &p) })).unwrap_or_default(); rv.set(js_str(s, &v)) }
    hitTest(s, a, rv, c) { page::want_layout(c); let (x, y, all) = (num(s, &a, 0) as f32, num(s, &a, 1) as f32, yes(s, &a, 2)); let l = crate::layout_provider().map(|l| c.frame.view(|w| l.hits(w, &c.frame.scrolls.borrow(), x, y, all))).unwrap_or_default(); if all { rv.set(ids(s, &l)) } else { rv.set_int32(l.first().map_or(-1, |n| id(*n))) } }
    docWrite(s, a, rv, c) { let h = st(s, &a, 0); c.frame.doc_write(s, c.world, &h) }
    scriptInserted(s, a, rv, c) { let n = int(s, &a, 0); if n >= 0 { c.frame.csp.asked_by(s); page::script_inserted(s, c, n as NodeId) } }
    frameInserted(s, a, rv, c) { let n = int(s, &a, 0); if n >= 0 { page::frame_inserted(c, n as NodeId) } }
    frameWindow(s, a, rv, c) { let v = crate::frames::window(s, c, int(s, &a, 0), int(s, &a, 1)); rv.set(v) }
    frameElement(s, a, rv, c) { let v = crate::frames::element(s, c); rv.set(v) }
    frameCaller(s, a, rv, c) { let v = crate::frames::caller(s, c); rv.set(v) }
    framePost(s, a, rv, c) { if let Some(b) = bytes(a.get(1)) { crate::frames::post(s, c, int(s, &a, 0), b, &st(s, &a, 2), a.get(3)) } }
    frameGo(s, a, rv, c) { crate::frames::go(c, int(s, &a, 0), &st(s, &a, 1), opt(s, &a, 2).unwrap_or_else(|| "GET".into()), bytes(a.get(3)), opt(s, &a, 4).unwrap_or_default()) }
    styleChanged(s, a, rv, c) { let n = int(s, &a, 0); if n >= 0 { page::style_changed(c, n as NodeId) } }

    timer(s, a, rv, c) { let (ms, r, own, idle) = (num(s, &a, 0), yes(s, &a, 1), yes(s, &a, 2), yes(s, &a, 3)); rv.set_int32(c.frame.start_timer(c.world, ms, r, own, idle) as i32) }
    clearTimer(s, a, rv, c) { let i = int(s, &a, 0); c.frame.timers.borrow_mut().remove(&(i as u32)); c.page.notify.notify_waiters() }
    fetch(s, a, rv, c) { let hs = pairs(list_arg(s, a.get(3))); let r = page::FetchArgs { req: int(s, &a, 0), url: st(s, &a, 1), method: st(s, &a, 2), headers: hs, body: bytes(a.get(4)), kind: st(s, &a, 5), credentials: st(s, &a, 6), redirect: st(s, &a, 7), mode: st(s, &a, 8) }; page::js_fetch(c, r) }
    abort(s, a, rv, c) { let i = int(s, &a, 0); if let Some(t) = c.frame.fetches.borrow_mut().remove(&(c.world, i)) { t.abort() } }
    wsOpen(s, a, rv, c) { let l = list_arg(s, a.get(2)); page::ws_open(c, int(s, &a, 0), st(s, &a, 1), l) }
    wsSend(s, a, rv, c) { c.page.proof.note(|s| s.other("it sent a message to the server")); let i = int(s, &a, 0); let v = a.get(1); let m = match bytes(v) { Some(b) => page::WsOut::Binary(b), None => page::WsOut::Text(text(s, v)) }; if let Some(t) = c.frame.sockets.borrow().get(&(c.world, i)) { let _ = t.send(m); } }
    wsClose(s, a, rv, c) { let (i, code, r) = (int(s, &a, 0), int(s, &a, 1), opt(s, &a, 2).unwrap_or_default()); if let Some(t) = c.frame.sockets.borrow().get(&(c.world, i)) { let _ = t.send(page::WsOut::Close(if code <= 0 { 1000 } else { code as u16 }, r)); } }
    workerStart(s, a, rv, c) { let (i, u, m) = (int(s, &a, 0), st(s, &a, 1), yes(s, &a, 2)); let (n, l) = (opt(s, &a, 3).unwrap_or_else(|| u.clone()), opt(s, &a, 4).unwrap_or_default()); let shared = yes(s, &a, 5); worker::start(c, worker::Ask { id: i, url: u, module: m, seen: n, name: l, shared }) }
    workerPost(s, a, rv, c) { c.page.proof.note(|s| s.other("it sent a message to a worker")); let i = int(s, &a, 0); if let Some(b) = bytes(a.get(1)) { worker::post(c, i, b) } }
    workerStop(s, a, rv, c) { worker::stop(c, int(s, &a, 0), yes(s, &a, 1)) }
    cookieGet(s, a, rv, c) { if c.frame.is_opaque() { return throw(s, "SecurityError", "Failed to read the 'cookie' property from 'Document': The document has no origin of its own (sandbox without 'allow-same-origin', or a data: address).") } let v = c.page.ctx.jar.cookies_for(&c.frame.owner_url(), false); rv.set(js_str(s, &v)) }
    cookieSet(s, a, rv, c) { if c.frame.is_opaque() { return throw(s, "SecurityError", "Failed to set the 'cookie' property on 'Document': The document has no origin of its own (sandbox without 'allow-same-origin', or a data: address).") } c.page.proof.note(|s| s.other("it stored a cookie")); let v = st(s, &a, 0); c.page.ctx.jar.set_from_script(&c.frame.owner_url(), &v) }
    urlParse(s, a, rv, c) { let h = st(s, &a, 0); let b = opt(s, &a, 1); match page::parse_url(&h, b.as_deref()) { Some(u) => rv.set(str_list(s, &page::url_parts(&u))), None => rv.set_null() } }
    urlSet(s, a, rv, c) { let (h, p, v) = (st(s, &a, 0), st(s, &a, 1), st(s, &a, 2)); match page::url_set(&h, &p, &v) { Some(u) => rv.set(str_list(s, &page::url_parts(&u))), None => rv.set_null() } }
    navigate(s, a, rv, c) { let (u, m, b, t, r) = (st(s, &a, 0), opt(s, &a, 1), bytes(a.get(2)), opt(s, &a, 3).unwrap_or_default(), yes(s, &a, 4)); page::js_navigate(c, None, u, m.unwrap_or_else(|| "GET".into()), b, t, r) }
    historyPush(s, a, rv, c) { if v8::Local::<v8::ArrayBufferView>::try_from(a.get(0)).is_ok_and(|b| b.byte_length() > crate::js_text::MAX) { return throw(s, "RangeError", "The state object is too large.") } let (b, u, r) = (bytes(a.get(0)), opt(s, &a, 1), yes(s, &a, 2)); if let Err(e) = page::history_push(c, b, u, r) { throw(s, "SecurityError", &e) } }
    historyGo(s, a, rv, c) { c.page.proof.note(|s| s.other("it moved in the history")); page::history_go(c, int(s, &a, 0)) }
    storage(s, a, rv, c) { let (k, o, n, v) = (st(s, &a, 0), st(s, &a, 1), opt(s, &a, 2), opt(s, &a, 3)); let m = if k == "session" { &c.page.session } else { &c.page.ctx.local }; let mut m = m.lock().unwrap(); let e = m.entry(c.frame.origin()).or_default(); let n = n.unwrap_or_default();
        if matches!(o.as_str(), "set" | "remove" | "clear") { c.page.proof.note(|s| s.other("it stored data")) }
        // windows of the same origin in this page hear of a change: key, old and new value
        let news = if c.page.multi.get() { let old = e.iter().find(|x| x.0 == n).map(|x| x.1.clone()); match o.as_str() { "set" if old != v => Some([Some(n.clone()), old, v.clone()]), "remove" if old.is_some() => Some([Some(n.clone()), old, None]), "clear" if !e.is_empty() => Some([None, None, None]), _ => None } } else { None };
        match o.as_str() { "get" => match e.iter().find(|x| x.0 == n) { Some(x) => rv.set(js_str(s, &x.1)), None => rv.set_null() },
            "set" => { let v = v.unwrap_or_default(); let used: usize = e.iter().filter(|x| x.0 != n).map(|x| x.0.len() + x.1.len()).sum(); if used + n.len() + v.len() > 10 << 20 { drop(m); throw(s, "QuotaExceededError", "The quota has been exceeded."); return } match e.iter_mut().find(|x| x.0 == n) { Some(x) => x.1 = v, None => e.push((n, v)) } }
            "remove" => e.retain(|x| x.0 != n), "clear" => e.clear(), "keys" => { let k: Vec<&String> = e.iter().map(|x| &x.0).collect(); rv.set(str_list(s, &k)) } _ => {} }
        drop(m); if let Some(l) = news { crate::frames::storage_changed(c, k, l) } }
    console(s, a, rv, c) { let (l, t, j) = (st(s, &a, 0), crate::js_text::shown(s, a.get(1)), opt(s, &a, 2)); let args = j.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(); c.page.emit(|| crate::PageEvent::Console { level: l, text: t, args, world: c.world }) }
    reportError(s, a, rv, c) { let (t, k) = (crate::js_text::shown(s, a.get(0)), Some(a.get(1)).filter(|v| !v.is_null_or_undefined()).map(|v| crate::js_text::shown(s, v))); if let Some(w) = c.page.worker.get() { if !t.starts_with("Uncaught (in promise)") && w.report(&t) { return } } c.page.emit(|| crate::PageEvent::Exception { text: t, stack: k, world: c.world }) }
    utf8Encode(s, a, rv, c) { let t = st(s, &a, 0); rv.set(u8a(s, t.into_bytes())) }
    decode(s, a, rv, c) { let l = st(s, &a, 0); let b = bytes(a.get(1)).unwrap_or_default(); let (fatal, bom) = (yes(s, &a, 2), yes(s, &a, 3)); let e = encoding_rs::Encoding::for_label(l.as_bytes()).unwrap_or(encoding_rs::UTF_8);
        let r = if bom { e.decode_without_bom_handling(&b) } else { e.decode_with_bom_removal(&b) }; if fatal && r.1 { throw(s, "TypeError", "The encoded data was not valid."); return } rv.set(js_str(s, &r.0)) }
    encodingName(s, a, rv, c) { let l = st(s, &a, 0); match encoding_rs::Encoding::for_label(l.as_bytes()) { Some(e) => rv.set(js_str(s, &e.name().to_ascii_lowercase())), None => rv.set_null() } }
    btoa(s, a, rv, c) { use base64::Engine; let t = st(s, &a, 0); let mut b = Vec::with_capacity(t.len()); for ch in t.chars() { if ch as u32 > 255 { throw(s, "InvalidCharacterError", "The string to be encoded contains characters outside of the Latin1 range."); return } b.push(ch as u32 as u8) } rv.set(js_str(s, &base64::engine::general_purpose::STANDARD.encode(b))) }
    atob(s, a, rv, c) { use base64::Engine; let t: String = st(s, &a, 0).chars().filter(|c| !c.is_ascii_whitespace()).collect(); let t = if t.len() % 4 == 0 { t.strip_suffix("==").or_else(|| t.strip_suffix('=')).unwrap_or(&t) } else { &t };
        let e = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone).with_decode_allow_trailing_bits(true));
        match e.decode(t) { Ok(b) => rv.set(v8::String::new_from_one_byte(s, &b, v8::NewStringType::Normal).unwrap().into()), Err(_) => throw(s, "InvalidCharacterError", "The string to be decoded is not correctly encoded.") } }
    random(s, a, rv, c) { if let Ok(v) = v8::Local::<v8::ArrayBufferView>::try_from(a.get(0)) { let n = v.byte_length(); if let Some(p) = v.buffer(s).and_then(|b| b.data()) { let sl = unsafe { std::slice::from_raw_parts_mut((p.as_ptr() as *mut u8).add(v.byte_offset()), n) }; if getrandom::fill(sl).is_err() { throw(s, "Error", "no random source") } } } }
    digest(s, a, rv, c) { let (n, b) = (st(s, &a, 0), bytes(a.get(1)).unwrap_or_default()); match page::digest(&n, &b) { Some(o) => rv.set(u8a(s, o)), None => throw(s, "NotSupportedError", "Unknown digest algorithm") } }
    hmac(s, a, rv, c) { let (n, k, b) = (st(s, &a, 0), bytes(a.get(1)).unwrap_or_default(), bytes(a.get(2)).unwrap_or_default()); match page::hmac(&n, &k, &b) { Some(o) => rv.set(u8a(s, o)), None => throw(s, "NotSupportedError", "Unknown digest algorithm") } }
    now(s, a, rv, c) { rv.set_double((c.frame.started.elapsed().as_micros() as f64) / 1000.0) }
    wall(s, a, rv, c) { rv.set_double(page::wall_ms()) }
    serialize(s, a, rv, c) { let v = a.get(0); let ctx = s.get_current_context(); let w = v8::ValueSerializer::new(s, Box::new(Ser)); v8::ValueSerializerHelper::write_header(&w); if v8::ValueSerializerHelper::write_value(&w, ctx, v) == Some(true) { let b = w.release(); rv.set(u8a(s, b)) } }
    deserialize(s, a, rv, c) { let b = bytes(a.get(0)).unwrap_or_default(); let ctx = s.get_current_context(); let r = v8::ValueDeserializer::new(s, Box::new(Ser), &b); if v8::ValueDeserializerHelper::read_header(&r, ctx) == Some(true) { if let Some(v) = v8::ValueDeserializerHelper::read_value(&r, ctx) { rv.set(v) } } }
    microtask(s, a, rv, c) { if let Ok(g) = v8::Local::<v8::Function>::try_from(a.get(0)) { s.enqueue_microtask(g) } }
    dialog(s, a, rv, c) { let (k, m, d) = (st(s, &a, 0), st(s, &a, 1), opt(s, &a, 2).unwrap_or_default()); let (ok, t) = crate::dialogs::ask(c, &k, m, d.clone());
        match (k.as_str(), ok) { ("alert", _) => rv.set_undefined(), ("prompt", true) => rv.set(js_str(s, t.as_deref().unwrap_or(&d))), ("prompt", false) => rv.set_null(), (_, true) => rv.set_bool(true), _ => rv.set_null() } }
    binding(s, a, rv, c) { let (n, p) = (st(s, &a, 0), st(s, &a, 1)); c.page.emit(|| crate::PageEvent::BindingCalled { name: n, payload: p, world: c.world }) }
    popup(s, a, rv, c) { let u = st(s, &a, 0); let u = c.frame.url.borrow().join(&u).map(|x| x.to_string()).unwrap_or(u); c.page.proof.note(|s| s.window(&u)); c.page.emit(|| crate::PageEvent::Popup { url: u }) }
    proxyInfo(s, a, rv, c) { match v8::Local::<v8::Proxy>::try_from(a.get(0)) { Ok(p) => { let v = [p.get_target(s), p.get_handler(s)]; rv.set(v8::Array::new_with_elements(s, &v).into()) } Err(_) => rv.set_null() } }
    promiseInfo(s, a, rv, c) { match v8::Local::<v8::Promise>::try_from(a.get(0)) { Ok(p) => { let (t, r) = match p.state() { v8::PromiseState::Pending => ("pending", v8::undefined(s).into()), v8::PromiseState::Fulfilled => ("fulfilled", p.result(s)), v8::PromiseState::Rejected => ("rejected", p.result(s)) }; let v = [key(s, t), r]; rv.set(v8::Array::new_with_elements(s, &v).into()) } Err(_) => rv.set_null() } }
    sheetSet(s, a, rv, c) { let (n, t) = (int(s, &a, 0), opt(s, &a, 1)); if n >= 0 { let t = t.unwrap_or_else(|| c.frame.foreign_sheets.borrow().get(&(n as NodeId)).map(|t| t.to_string()).unwrap_or_default()); c.frame.set_sheet(n as NodeId, t) } }
    sheetText(s, a, rv, c) { let n = int(s, &a, 0); page::want_layout(c); match c.frame.sheets.borrow().get(&(n as NodeId)).filter(|_| !c.frame.foreign_sheets.borrow().contains_key(&(n as NodeId))) { Some(t) => rv.set(js_str(s, t)), None => rv.set_null() } }
    draw(s, a, rv, c) { let (w, h, t) = (int(s, &a, 0), int(s, &a, 1), st(s, &a, 3)); let Some(l) = crate::layout_provider() else { return throw(s, "NotSupportedError", "canvas drawing is not installed") };
        let imgs: Vec<Vec<u8>> = v8::Local::<v8::Array>::try_from(a.get(4)).map(|l| (0..l.length()).filter_map(|i| l.get_index(s, i)).map(|v| bytes(v).unwrap_or_default()).collect()).unwrap_or_default();
        if let Ok(v) = v8::Local::<v8::ArrayBufferView>::try_from(a.get(2)) { let n = v.byte_length(); if w <= 0 || h <= 0 || n != w as usize * h as usize * 4 { return } if let Some(p) = v.buffer(s).and_then(|b| b.data()) {
            // no script runs until the call returns, so nothing else touches the buffer
            let px = unsafe { std::slice::from_raw_parts_mut((p.as_ptr() as *mut u8).add(v.byte_offset()), n) }; if let Err(e) = l.draw(w as u32, h as u32, px, &t, &imgs) { throw(s, "NotSupportedError", &e) } } } }
    measureText(s, a, rv, c) { let (f, t) = (st(s, &a, 0), st(s, &a, 1)); if let Some(r) = crate::layout_provider().and_then(|l| l.measure_text(&f, &t)) { let v: Vec<v8::Local<v8::Value>> = r.iter().map(|&x| v8::Number::new(s, x as f64).into()).collect(); rv.set(v8::Array::new_with_elements(s, &v).into()) } else { rv.set_null() } }
    decodeImage(s, a, rv, c) { rv.set_null(); if let Some(b) = bytes(a.get(0)) { if let Some((w, h, p)) = crate::layout_provider().and_then(|l| l.decode_image(&b)) { let v = [v8::Integer::new(s, w as i32).into(), v8::Integer::new(s, h as i32).into(), u8a(s, p)]; rv.set(v8::Array::new_with_elements(s, &v).into()) } } }
    setState(s, a, rv, c) { let (m, b) = (int(s, &a, 1) as u32, int(s, &a, 2) as u32); let mut d = c.frame.dom.borrow_mut(); let n = node!(s, a, 0, d); d.set_state(n, m, b) }
    setLive(s, a, rv, c) { let (k, i) = (int(s, &a, 0), int(s, &a, 1)); let mut d = c.frame.dom.borrow_mut(); let n = opt_node(i, &d); let f = match k { 0 => &mut d.focus, 1 => &mut d.hover, _ => &mut d.active }; if *f != n { *f = n; d.version += 1; c.frame.quiet.set(c.frame.quiet.get() + 1) } drop(d); if k == 0 && n != NIL && !c.frame.tree.is_root() { crate::frames::focused_by_script(s, c) } }
    importScript(s, a, rv, c) { let u = st(s, &a, 0); worker::import_script(s, c, &u) }
    zip(s, a, rv, c) { let (f, b, pack) = (st(s, &a, 0), bytes(a.get(1)).unwrap_or_default(), yes(s, &a, 2)); match recode(&f, &b, pack) { Ok(o) => rv.set(u8a(s, o)), Err(e) => throw(s, "TypeError", &e) } }
    // time zone of the page, see 28-timezone.js: (ms, is it a local time) -> offset from UTC in ms;  (ms, locale|null) -> long name
    zoneOffset(s, a, rv, c) { let t = a.get(0).number_value(s).unwrap_or(f64::NAN); let l = yes(s, &a, 1); rv.set_int32(c.page.with_zone(|z| z.offset(t, l).0).unwrap_or(0)) }
    zoneName(s, a, rv, c) { let t = a.get(0).number_value(s).unwrap_or(f64::NAN); let l = opt(s, &a, 1).unwrap_or_else(|| crate::identity::process_locale().into()); let n = c.page.with_zone(|z| z.long_name(t, &l).to_string()).unwrap_or_default(); rv.set(js_str(s, &n)) }
    frameNamed(s, a, rv, c) { rv.set_int32(crate::frames::named(c, &st(s, &a, 0))) }
    frameName(s, a, rv, c) { crate::frames::set_name(c, st(s, &a, 0)) }
    nodeTake(s, a, rv, c) { let v = crate::frames::take(s, c, a.get(0), int(s, &a, 1)); rv.set(v) }
    tool(s, a, rv, c) { let k = st(s, &a, 0); let l = [a.get(1), a.get(2), a.get(3), a.get(4)]; if let Some(v) = crate::webmcp::op(s, c, &k, l) { rv.set(v) } }
    peer(s, a, rv, c) { if let Some(v) = crate::frames::peer(s, c, &a) { rv.set(v) } }
    download(s, a, rv, c) { c.page.proof.note(|s| s.other("it started a download")); let (u, n) = (st(s, &a, 0), st(s, &a, 1)); let d = bytes(a.get(2)).map(|b| (b, st(s, &a, 3))); rv.set_bool(crate::downloads::link(c, &u, n, d)) }
    // for remote objects: a node of another frame by its number for clients; and [number, description] of such a node, or null
    frameNode(s, a, rv, c) { let n = num(s, &a, 0); if n >= 0.0 { let v = crate::frames::node(s, c, n as NodeId); rv.set(v) } else { rv.set_null() } }
    nodeOwner(s, a, rv, c) { if !c.page.multi.get() { return rv.set_null() } let v = crate::frames::whose(s, c, a.get(0)); rv.set(v) }
    // is this function part of the built-in scripts? They are the ones named "rlight:...", see runtime.rs
    builtin(s, a, rv, c) { rv.set_bool(v8::Local::<v8::Function>::try_from(a.get(0)).ok().and_then(|f| f.get_script_origin(s).resource_name()).is_some_and(|n| n.is_string() && n.to_rust_string_lossy(s).starts_with("rlight:"))) }
    // something in this frame is observed: from now on hooks.moved hears of changes to the document, and hooks.geometry of what moves the frame
    scrolled(s, a, rv, c) { c.frame.watch() }
    // the scroll position of a box, or of the window for -1; layout works with it
    scrollAt(s, a, rv, c) { let n = int(s, &a, 0); c.frame.scrolls.borrow_mut().set((n >= 0).then_some(n as NodeId), num(s, &a, 1) as f32, num(s, &a, 2) as f32); let v = c.frame.dom.borrow().version; c.frame.scrolled.set(Some(v)) }
    // [x, y, w, h] of an element in the window; with `lines` that and one more rect for each line it covers
    windowRect(s, a, rv, c) { page::want_layout(c); let n = int(s, &a, 0); if n < 0 { return rv.set(numbers(s, &[0.0; 4])) }
        if !yes(s, &a, 1) { let r = c.frame.window_rect(n as NodeId); return rv.set(numbers(s, &r)) }
        let l = crate::layout_provider().map(|l| c.frame.view(|w| l.window_rects(w, &c.frame.scrolls.borrow(), n as NodeId))).unwrap_or_default(); let v: Vec<v8::Local<v8::Value>> = l.iter().map(|r| numbers(s, r)).collect(); rv.set(v8::Array::new_with_elements(s, &v).into()) }
    // [w, h] of what can be scrolled to in an element
    extent(s, a, rv, c) { page::want_layout(c); let n = int(s, &a, 0); let r = if n < 0 { None } else { crate::layout_provider().map(|l| c.frame.view(|w| l.extent(w, n as NodeId))) }; rv.set(numbers(s, &r.unwrap_or_default())) }
    // (root, -1 = window of the page, -2 = window of this frame; Int32Array of nodes) -> Float64Array, see Frame::sights
    sights(s, a, rv, c) { page::want_layout(c); let r = int(s, &a, 0); let v = c.frame.sights(u32::try_from(r).ok(), r == -2, &node_list(a.get(1))); rv.set(doubles(s, v)) }
    // Int32Array of nodes -> Float64Array, six numbers each, see LayoutProvider::sizes
    sizes(s, a, rv, c) { page::want_layout(c); let l = node_list(a.get(0)); let v = crate::layout_provider().map_or_else(|| vec![[0.0; 6]; l.len()], |p| c.frame.style_view(|w| p.sizes(w, &l))); rv.set(doubles(s, v.iter().flatten().map(|x| f64::from(*x)).collect())) }
    // element that holds the child frame with this name, or -1: `window.<name>`
    childNamed(s, a, rv, c) { rv.set_int32(if c.frame.has_children() { crate::frames::child_named(&c.frame, &st(s, &a, 0)) } else { -1 }) }
    // like queryAll on the document, and in all its shadow trees too
    queryDeep(s, a, rv, c) { let q = st(s, &a, 0); let d = c.frame.dom.borrow(); match d.query_deep(&q) { Ok(r) => rv.set(ids(s, &r)), Err(e) => { drop(d); throw(s, "SyntaxError", &e) } } }
    // the events of an action start now, see action_proof.rs
    acting(s, a, rv, c) { c.page.proof.begin(&c.page) }
    // something changed that native code does not see: 0 the value of a field, 1 the clipboard, 2 a canvas
    changed(s, a, rv, c) { let k = int(s, &a, 0); c.page.proof.note(|s| s.other(["a field got another value", "it wrote to the clipboard", "it drew on a canvas"][k.clamp(0, 2) as usize])) }
    // a drag began: true when the client asked to carry it on itself
    dragOut(s, a, rv, c) { let on = c.page.drags.get(); if on { let d = st(s, &a, 0); c.page.emit(|| crate::PageEvent::DragIntercepted { data: serde_json::from_str(&d).unwrap_or_default() }) } rv.set_bool(on) }
    // Was this thrown by a script of another origin that the page may not read? Its own events get no details then.
    mutedError(s, a, rv, c) { let m = v8::Exception::create_message(s, a.get(0)); rv.set_bool(m.is_opaque()) }
    // What innerText asks of every element, in one call: display, white-space, visibility, text-transform
    textLook(s, a, rv, c) { page::want_layout(c); let n = int(s, &a, 0); let v: Vec<String> = if n < 0 { vec![] } else { crate::layout_provider().map(|l| c.frame.style_view(|w| l.computed_all(w, n as NodeId, &["display", "white-space", "visibility", "text-transform"]))).unwrap_or_default().into_iter().map(Option::unwrap_or_default).collect() }; rv.set(str_list(s, &v)) }
    // Content-Security-Policy, see csp_frame::allows
    cspAllows(s, a, rv, c) { let t = st(s, &a, 2); c.frame.csp.asked_by(s); rv.set_bool(crate::csp_frame::allows(c, int(s, &a, 0), int(s, &a, 1), &t)); c.frame.csp.answered() }
    // Changes with every change of the document, also with those of the parser
    domVersion(s, a, rv, c) { rv.set_double(c.frame.dom.borrow().version as f64) }
    // The encoding that forms use for this label, or null
    charsetFor(s, a, rv, c) { match encoding_rs::Encoding::for_label(st(s, &a, 0).as_bytes()) { Some(e) => rv.set(js_str(s, e.output_encoding().name())), None => rv.set_null() } }
    encodeAs(s, a, rv, c) { let (l, t) = (st(s, &a, 0), st(s, &a, 1)); let e = encoding_rs::Encoding::for_label(l.as_bytes()).unwrap_or(encoding_rs::UTF_8); let v = e.encode(&t).0.into_owned(); rv.set(u8a(s, v)) }
    shadowOpen(s, a, rv, c) { let d = c.frame.dom.borrow(); let n = node!(s, a, 0, d); rv.set_bool(matches!(d.node(n).data, NodeData::ShadowRoot { open: true, .. })) }
    parseUnsafe(s, a, rv, c) { let h = st(s, &a, 1); let n = { let d = c.frame.dom.borrow(); node!(s, a, 0, d) }; rv.set_int32(id(rl_dom::parse_fragment_as(&c.frame.dom, n, &h, true))) }
    // the beginning of a very long text with a note, for messages
    textStart(s, a, rv, c) { rv.set(js_str(s, &crate::js_text::shown(s, a.get(0)))) }
}
/// CompressionStream (pack) and DecompressionStream.
fn recode(format: &str, b: &[u8], pack: bool) -> Result<Vec<u8>, String> {
    use flate2::{Compression, bufread as r}; use std::io::Read;
    const MAX: u64 = 256 << 20; let l = Compression::default(); let mut o = vec![];
    if pack {
        let n = match format { "gzip" => r::GzEncoder::new(b, l).read_to_end(&mut o), "deflate" => r::ZlibEncoder::new(b, l).read_to_end(&mut o), _ => r::DeflateEncoder::new(b, l).read_to_end(&mut o) };
        return n.map(|_| o).map_err(|e| e.to_string());
    }
    let mut left = b;
    let n = match format { "gzip" => r::GzDecoder::new(&mut left).take(MAX).read_to_end(&mut o), "deflate" => r::ZlibDecoder::new(&mut left).take(MAX).read_to_end(&mut o), _ => r::DeflateDecoder::new(&mut left).take(MAX).read_to_end(&mut o) };
    n.map_err(|_| "The compressed data was not valid.".to_string())?;
    if !left.is_empty() { return Err("Junk found after end of compressed data.".into()) }
    if o.len() as u64 >= MAX { return Err("The data is larger than 256 MB.".into()) }
    Ok(o)
}
struct Ser;
impl v8::ValueSerializerImpl for Ser {
    fn throw_data_clone_error<'s>(&self, s: &mut v8::PinScope<'s, '_>, m: v8::Local<'s, v8::String>) { let m = m.to_rust_string_lossy(s); throw(s, "DataCloneError", &m) }
}
impl v8::ValueDeserializerImpl for Ser {}
