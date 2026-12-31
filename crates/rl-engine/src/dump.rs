//! Page output in every text format.
use crate::{api::*, frames, page::Frame};
use anyhow::{Result, anyhow};
use rl_dom::{DOC, Document, NodeId, output as out};
use std::rc::Rc;
/// End of the `<head ...>` tag in serialized HTML; quoted attribute values may hold `>`.
fn head_end(h: &str) -> Option<usize> {
    let i = h.find("<head").filter(|&i| matches!(h.as_bytes().get(i + 5), Some(b'>' | b' ')))?;
    let mut quoted = false;
    h[i..].bytes().position(|c| { if c == b'"' { quoted = !quoted } c == b'>' && !quoted }).map(|p| i + p + 1)
}
/// The document without its hidden parts, when a style sheet hides something or shows what a style attribute hides.
/// Only the style sheets that are here count: `load_sheets` gets those of other files.
/// When a style sheet is missing, nothing is left out: the missing one may show what the others hide. Whoever asks for the hidden parts to go gets that anyway.
fn shown(f: &Rc<Frame>, root: NodeId, cells: bool, hide: Hide) -> Option<out::Unveiled> { if hide == Hide::Never || hide == Hide::Known && !f.knows_styles() { return None } veiled(f, |d, v| out::unveiled(d, root, v, cells)) }
#[derive(Clone, Copy, PartialEq)]
enum Hide { Never, Known, Always }
fn veiled<R>(f: &Rc<Frame>, go: impl FnOnce(&Document, &out::Veil) -> Option<R>) -> Option<R> {
    let l = crate::layout_provider()?;
    f.view(|v| {
        let v: &PageView = v; if v.stylesheets.is_empty() { return None }
        let veil = l.veil(v, out::overruled(v.doc, v.stylesheets.iter().map(|s| &*s.1)))?;
        go(v.doc, &veil)
    })
}
/// Reads the document as the user sees it.
fn seen<R>(f: &Rc<Frame>, s: Option<out::Unveiled>, go: impl FnOnce(&Document) -> R) -> R {
    match s {
        None => go(&f.dom.borrow()), Some(out::Unveiled::Copy(d)) => go(&d),
        Some(out::Unveiled::Cut(l)) => { f.dom.borrow_mut().cut = l; let r = go(&f.dom.borrow()); f.dom.borrow_mut().cut = Default::default(); r }
    }
}
/// A copy of it, for those who take more parts out
fn copy(f: &Rc<Frame>, s: Option<out::Unveiled>) -> Document {
    match s { None => f.dom.borrow().clone(), Some(out::Unveiled::Copy(d)) => *d, Some(out::Unveiled::Cut(l)) => { let mut d = f.dom.borrow().clone(); for n in l { d.detach(n) } d } }
}
pub fn strips_hidden(modes: &[String]) -> bool { modes.iter().any(|m| m.split(',').any(|m| m.trim().eq_ignore_ascii_case("invisible"))) }
/// Text or Markdown of a document with its child frames, each between two marks and with its own base address.
fn read(f: &Rc<Frame>, doc: &Document, root: NodeId, md: bool, strip: &[String], hide: Hide, warn: &mut Vec<FrameWarning>) -> String {
    let mut parts = out::Frames::default();
    if frames::may_warn(f) {
        for n in out::frames_in(doc, root) {
            warn.extend(frames::warning(f, n)); let Some(c) = f.child(n) else { continue };
            let t = { let hide = if hide == Hide::Never { Hide::Known } else { hide }; with_doc(&c, DOC, md, strip, hide, |d| read(&c, d, DOC, md, strip, hide, warn)) }; let t = t.trim();
            if !t.is_empty() { parts.insert(n, format!("[Frame: {}]\n\n{t}\n\n[End of frame]", frames::short(c.url.borrow().as_str()))); }
        }
    }
    if md { out::to_markdown_with(doc, root, Some(&f.base_url()), &parts) } else { out::to_text_with(doc, root, &parts) }
}
fn with_doc<R>(f: &Rc<Frame>, root: NodeId, md: bool, strip: &[String], hide: Hide, go: impl FnOnce(&Document) -> R) -> R {
    let s = shown(f, root, md, hide); if strip.is_empty() { return seen(f, s, go) }
    let mut d = copy(f, s); if (root as usize) < d.nodes.len() { out::strip_in(&mut d, root, strip) } go(&d)
}
fn root_of(doc: &Document, o: &DumpOptions) -> Result<NodeId> {
    Ok(match &o.selector { _ if o.node.is_some() => o.node.filter(|&n| (n as usize) < doc.nodes.len()).ok_or_else(|| anyhow!("no node with this id"))?, Some(s) => doc.query(DOC, s).map_err(|e| anyhow!(e))?.ok_or_else(|| anyhow!("nothing matches {s}"))?, None => DOC })
}
/// The page in one format, and the child frames whose content is missing in it.
pub fn dump(f: &Rc<Frame>, fmt: DumpFormat, o: &DumpOptions) -> Result<(String, Vec<FrameWarning>)> {
    if strips_hidden(&o.strip) { return dump_with(f, fmt, o, Hide::Always) }
    let r = dump_with(f, fmt, o, Hide::Known); let words = matches!(fmt, DumpFormat::Text | DumpFormat::Markdown | DumpFormat::SemanticTree | DumpFormat::SemanticTreeText);
    // an element that somebody names is read, hidden or not
    if words && (o.selector.is_some() || o.node.is_some()) && r.as_ref().map_or(true, |r| r.0.trim().is_empty()) { return dump_with(f, fmt, o, Hide::Never) } r
}
fn dump_with(f: &Rc<Frame>, fmt: DumpFormat, o: &DumpOptions, hide: Hide) -> Result<(String, Vec<FrameWarning>)> {
    let mut warn = vec![]; let base = f.base_url();
    let mut s = if matches!(fmt, DumpFormat::Text | DumpFormat::Markdown) {
        let md = fmt == DumpFormat::Markdown; with_doc(f, o.node.unwrap_or(DOC), md, &o.strip, hide, |d| anyhow::Ok(read(f, d, root_of(d, o)?, md, &o.strip, hide, &mut warn)))?
    } else {
        // addresses count also when they stand in a closed menu
        let (at, gone) = (o.node.unwrap_or(DOC), strips_hidden(&o.strip)); let words = matches!(fmt, DumpFormat::SemanticTree | DumpFormat::SemanticTreeText);
        let write = |doc: &Document| write(doc, fmt, o, &base);
        if o.strip.is_empty() && !o.with_frames { seen(f, if words { shown(f, at, false, hide) } else { None }, write)? } else {
            let mut d = if gone && !words { veiled(f, |d, v| out::unveil(d, at, v)).unwrap_or_else(|| f.dom.borrow().clone()) } else { let s = if words { shown(f, at, false, hide) } else { None }; copy(f, s) };
            if o.with_frames { frames::embed(f, &mut d); warn = frames::warnings(f) } if (at as usize) < d.nodes.len() { out::strip_in(&mut d, at, &o.strip) } write(&d)?
        }
    };
    if let Some(m) = o.max_bytes { if s.len() > m { let mut i = m; while !s.is_char_boundary(i) { i -= 1 } s.truncate(i); s.push_str("\n[truncated]") } }
    Ok((s, warn))
}
fn write(doc: &Document, fmt: DumpFormat, o: &DumpOptions, base: &url::Url) -> Result<String> {
    let root = root_of(doc, o)?;
    Ok(match fmt {
        DumpFormat::Html => { let h = if root == DOC { doc.inner_html(DOC) } else { doc.outer_html(root) }; if o.with_base && doc.find_tag("base") == rl_dom::NIL { let b = format!("<base href=\"{}\">", base.as_str().replace('"', "&quot;")); if let Some(i) = head_end(&h) { format!("{}{b}{}", &h[..i], &h[i..]) } else { b + &h } } else { h } }
        DumpFormat::Links => out::links_in(doc, root, Some(base)).into_iter().map(|l| l.0).collect::<Vec<_>>().join("\n"),
        DumpFormat::Assets => out::assets(doc, Some(base)).iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n"),
        DumpFormat::StructuredData => serde_json::to_string_pretty(&out::structured_data_in(doc, root, Some(base)))?,
        DumpFormat::SemanticTree => out::semantic_tree_of(doc, &out::TreeOptions { root, live: o.fields.as_ref(), ..Default::default() }).to_string(),
        DumpFormat::SemanticTreeText => out::semantic_tree_text_of(doc, root, o.fields.as_ref()),
        DumpFormat::Text | DumpFormat::Markdown => unreachable!("read above"),
    })
}
