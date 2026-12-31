//! CSS selectors: querySelector, matches, closest, and the matcher used by the layout cascade.
use crate::{DOC, Document, NIL, NodeData, NodeId, Quirks, state};
use cssparser::{CowRcStr, ParseError, Parser as CssParser, ToCss, serialize_identifier, serialize_string};
use html5ever::{LocalName, Namespace, local_name, ns};
use precomputed_hash::PrecomputedHash;
use rustc_hash::FxHashMap;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::{BLOOM_HASH_MASK, BloomFilter};
use selectors::context::{MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches};
use selectors::matching::{ElementSelectorFlags, matches_selector};
use selectors::parser::{AncestorHashes, Component, ParseRelative, SelectorParseErrorKind};
use selectors::{Element, OpaqueElement, SelectorImpl, SelectorList};
use std::borrow::Borrow;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Str(Box<str>);
impl From<&str> for Str { fn from(s: &str) -> Self { Str(s.into()) } }
impl AsRef<str> for Str { fn as_ref(&self) -> &str { &self.0 } }
impl ToCss for Str { fn to_css<W: fmt::Write>(&self, d: &mut W) -> fmt::Result { serialize_string(&self.0, d) } }

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Ident(pub LocalName);
impl From<&str> for Ident { fn from(s: &str) -> Self { Ident(LocalName::from(s)) } }
impl Borrow<LocalName> for Ident { fn borrow(&self) -> &LocalName { &self.0 } }
impl PrecomputedHash for Ident { fn precomputed_hash(&self) -> u32 { self.0.precomputed_hash() } }
impl ToCss for Ident { fn to_css<W: fmt::Write>(&self, d: &mut W) -> fmt::Result { serialize_identifier(&self.0, d) } }

/// Pseudo-classes that depend on element state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PseudoClass {
    AnyLink, Link, Checked, Disabled, Enabled, Required, Optional, ReadOnly, ReadWrite, PlaceholderShown, Default,
    Indeterminate, Defined, Open, Hover, Active, Focus, FocusWithin,
    /// True while one of these `Document::states` bits is set (name, bits).
    State(&'static str, u32), Lang(Box<[Box<str>]>), Dir(bool),
    /// Valid selector for state this DOM does not track (:visited, :autofill ...); never matches.
    Never(Box<str>),
}
impl ToCss for PseudoClass {
    fn to_css<W: fmt::Write>(&self, d: &mut W) -> fmt::Result {
        use PseudoClass::*;
        d.write_str(match self {
            AnyLink => ":any-link", Link => ":link", Checked => ":checked", Disabled => ":disabled", Enabled => ":enabled",
            Required => ":required", Optional => ":optional", ReadOnly => ":read-only", ReadWrite => ":read-write",
            PlaceholderShown => ":placeholder-shown", Default => ":default", Indeterminate => ":indeterminate", Defined => ":defined", Open => ":open",
            Hover => ":hover", Active => ":active", Focus => ":focus", FocusWithin => ":focus-within", State(n, _) => return write!(d, ":{n}"),
            Dir(rtl) => if *rtl { ":dir(rtl)" } else { ":dir(ltr)" },
            Lang(l) => return write!(d, ":lang({})", l.join(", ")),
            Never(n) => return write!(d, ":{n}"),
        })
    }
}
impl selectors::parser::NonTSPseudoClass for PseudoClass {
    fn is_active_or_hover(&self) -> bool { matches!(self, PseudoClass::Active | PseudoClass::Hover) }
    fn is_user_action_state(&self) -> bool { matches!(self, PseudoClass::Active | PseudoClass::Hover | PseudoClass::Focus | PseudoClass::FocusWithin) }
}

/// Pseudo-element, lower-case name without colons ("before", "after", "marker" ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PseudoElement(pub Box<str>);
impl ToCss for PseudoElement { fn to_css<W: fmt::Write>(&self, d: &mut W) -> fmt::Result { write!(d, "::{}", self.0) } }
impl selectors::parser::PseudoElement for PseudoElement {
    fn is_before_or_after(&self) -> bool { matches!(&*self.0, "before" | "after") }
}

#[derive(Clone, Debug)]
pub struct Css;
impl SelectorImpl for Css {
    type ExtraMatchingData<'a> = ();
    type AttrValue = Str;
    type Identifier = Ident;
    type LocalName = Ident;
    type NamespaceUrl = Namespace;
    type NamespacePrefix = Ident;
    type BorrowedNamespaceUrl = Namespace;
    type BorrowedLocalName = LocalName;
    type NonTSPseudoClass = PseudoClass;
    type PseudoElement = PseudoElement;
}

struct SelParser;
impl<'i> selectors::Parser<'i> for SelParser {
    type Impl = Css;
    type Error = SelectorParseErrorKind;
    fn parse_nth_child_of(&self) -> bool { true }
    fn parse_is_and_where(&self) -> bool { true }
    fn parse_has(&self) -> bool { true }
    fn parse_host(&self) -> bool { true }
    fn is_is_alias(&self, n: &str) -> bool { n.eq_ignore_ascii_case("-webkit-any") || n.eq_ignore_ascii_case("matches") }
    fn parse_non_ts_pseudo_class(&self, name: &str) -> Result<PseudoClass, ParseError<Self::Error>> {
        use PseudoClass::*;
        let n = name.to_ascii_lowercase();
        Ok(match &*n {
            "any-link" | "-webkit-any-link" => AnyLink, "link" => Link, "checked" => Checked, "disabled" => Disabled, "enabled" => Enabled,
            "required" => Required, "optional" => Optional, "read-only" => ReadOnly, "read-write" => ReadWrite,
            "placeholder-shown" => PlaceholderShown, "default" => Default, "indeterminate" => Indeterminate, "defined" => Defined, "open" => Open,
            "hover" => Hover, "active" => Active, "focus" | "focus-visible" => Focus, "focus-within" => FocusWithin,
            "target" => State("target", state::TARGET), "valid" => State("valid", state::VALID), "invalid" => State("invalid", state::INVALID),
            "in-range" => State("in-range", state::IN_RANGE), "out-of-range" => State("out-of-range", state::OUT_OF_RANGE),
            "modal" => State("modal", state::MODAL), "popover-open" => State("popover-open", state::POPOVER_OPEN), "fullscreen" => State("fullscreen", state::FULLSCREEN),
            "visited" | "target-within" | "user-valid" | "user-invalid" | "autofill" | "-webkit-autofill" | "playing" | "paused"
            | "picture-in-picture" | "current" | "past" | "future" | "muted" | "seeking" | "buffering" | "stalled" | "volume-locked" => Never(n.into()),
            _ => return Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement)),
        })
    }
    fn parse_non_ts_functional_pseudo_class(&self, name: &str, p: &mut CssParser<'i>, _: bool) -> Result<PseudoClass, ParseError<Self::Error>> {
        if name.eq_ignore_ascii_case("lang") {
            let l = p.parse_comma_separated(|p| -> Result<Box<str>, ParseError<Self::Error>> { let s: CowRcStr = p.expect_ident_or_string()?.clone(); Ok(Box::from(&*s)) })?;
            return Ok(PseudoClass::Lang(l.into()));
        }
        if name.eq_ignore_ascii_case("dir") {
            let s = p.expect_ident()?.clone();
            return Ok(PseudoClass::Dir(s.eq_ignore_ascii_case("rtl")));
        }
        Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement))
    }
    fn parse_pseudo_element(&self, name: &str) -> Result<PseudoElement, ParseError<Self::Error>> {
        let n = name.to_ascii_lowercase();
        if n.starts_with("-webkit-") || matches!(&*n, "before" | "after" | "marker" | "placeholder" | "selection" | "first-line" | "first-letter" | "backdrop"
            | "file-selector-button" | "cue" | "target-text" | "spelling-error" | "grammar-error" | "details-content" | "view-transition") {
            return Ok(PseudoElement(n.into()));
        }
        Err(ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement))
    }
}

#[derive(Clone, Copy)]
struct El<'a> { d: &'a Document, id: NodeId }
impl fmt::Debug for El<'_> { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "<{}>#{}", self.d.tag(self.id), self.id) } }

fn opaque(d: &Document, id: NodeId) -> OpaqueElement { OpaqueElement::new(d.node(id)) }
fn class_eq(list: &str, name: &str, case: CaseSensitivity) -> bool {
    // Cheap length test first; most elements have one or two classes.
    list.len() >= name.len() && list.split_ascii_whitespace().any(|c| case.eq(c.as_bytes(), name.as_bytes()))
}

impl<'a> El<'a> {
    fn at(self, id: NodeId) -> El<'a> { El { d: self.d, id } }
    fn is_html(self) -> bool { self.d.qual_name(self.id).is_some_and(|n| n.ns == ns!(html)) }
    fn has(self, a: &str) -> bool { self.d.attr(self.id, a).is_some() }
    fn ancestors(self) -> impl Iterator<Item = NodeId> + 'a {
        let d = self.d; let mut c = d.node(self.id).parent;
        std::iter::from_fn(move || if c == NIL { None } else { let r = c; c = d.node(c).parent; Some(r) })
    }
    fn can_be_disabled(self) -> bool { self.is_html() && matches!(self.d.tag(self.id), "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset") }
    fn disabled(self) -> bool {
        if !self.can_be_disabled() { return false; }
        if self.has("disabled") { return true; }
        let d = self.d;
        if d.tag(self.id) == "option" { let p = d.node(self.id).parent; return p != NIL && d.tag(p) == "optgroup" && d.attr(p, "disabled").is_some(); }
        if d.tag(self.id) == "optgroup" { return false; }
        let mut child = self.id;
        for a in self.ancestors() {
            if d.tag(a) == "fieldset" && d.attr(a, "disabled").is_some() {
                let first_legend = d.children(a).find(|&c| d.tag(c) == "legend");
                if first_legend != Some(child) { return true; }
            }
            child = a;
        }
        false
    }
    fn input_type(self) -> &'a str { self.d.attr(self.id, "type").unwrap_or("text") }
    fn is_checkable(self) -> bool { self.d.tag(self.id) == "input" && { let t = self.input_type(); t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio") } }
    fn is_text_field(self) -> bool {
        match self.d.tag(self.id) {
            "textarea" => true,
            "input" => { let t = self.input_type(); !["checkbox", "radio", "button", "submit", "reset", "image", "file", "hidden", "range", "color"].iter().any(|x| t.eq_ignore_ascii_case(x)) }
            _ => false,
        }
    }
    fn selected(self) -> bool {
        let st = self.d.state(self.id);
        if st & (state::CHECKED | state::UNCHECKED) != 0 { return st & state::CHECKED != 0; }
        if self.has("selected") { return true; }
        // A single select shows its first enabled option when none is marked.
        let d = self.d;
        let Some(sel) = self.ancestors().find(|&a| d.tag(a) == "select") else { return false };
        if d.attr(sel, "multiple").is_some() || d.attr(sel, "size").is_some_and(|s| s.trim().parse::<u32>().is_ok_and(|n| n > 1)) { return false; }
        let mut first = NIL;
        for o in d.descendants(sel) {
            if d.tag(o) != "option" { continue; }
            if d.attr(o, "selected").is_some() || d.state(o) & (state::CHECKED | state::UNCHECKED) != 0 { return false; }
            if first == NIL && !self.at(o).disabled() { first = o; }
        }
        first == self.id
    }
    fn checked(self) -> bool { let st = self.d.state(self.id); self.is_checkable() && if st & (state::CHECKED | state::UNCHECKED) != 0 { st & state::CHECKED != 0 } else { self.has("checked") } }
    fn indeterminate(self) -> bool {
        let (d, id) = (self.d, self.id);
        if d.tag(id) == "progress" { return !self.has("value"); }
        if d.tag(id) != "input" { return false; }
        if self.input_type().eq_ignore_ascii_case("checkbox") { return d.state(id) & state::INDETERMINATE != 0; }
        if !self.input_type().eq_ignore_ascii_case("radio") { return false; }
        // A radio button group in which nothing is checked.
        if self.checked() { return false; }
        let Some(name) = d.attr(id, "name").filter(|n| !n.is_empty()) else { return true };
        let form = |x: NodeId| self.at(x).ancestors().find(|&a| d.tag(a) == "form");
        let (mine, root) = (form(id), self.ancestors().last().unwrap_or(id));
        !d.descendants(mine.unwrap_or(root)).any(|x| d.tag(x) == "input" && d.attr(x, "name") == Some(name) && self.at(x).input_type().eq_ignore_ascii_case("radio") && self.at(x).checked() && form(x) == mine)
    }
    fn read_write(self) -> bool {
        if self.is_text_field() { return !self.has("readonly") && !self.disabled(); }
        std::iter::once(self.id).chain(self.ancestors()).find_map(|a| self.d.attr(a, "contenteditable")).is_some_and(|v| !v.eq_ignore_ascii_case("false"))
    }
    fn pseudo(self, pc: &PseudoClass) -> bool {
        use PseudoClass::*;
        let (d, id) = (self.d, self.id);
        match pc {
            AnyLink | Link => self.is_link(),
            Checked => if d.tag(id) == "option" { self.selected() } else { self.checked() },
            Disabled => self.disabled(),
            Enabled => self.can_be_disabled() && !self.disabled(),
            Required => matches!(d.tag(id), "input" | "select" | "textarea") && self.has("required"),
            Optional => matches!(d.tag(id), "input" | "select" | "textarea") && !self.has("required"),
            ReadWrite => self.read_write(),
            ReadOnly => !self.read_write(),
            PlaceholderShown => self.is_text_field() && self.has("placeholder")
                && if d.state(id) & (state::HAS_VALUE | state::NO_VALUE) != 0 { d.state(id) & state::NO_VALUE != 0 } else if d.tag(id) == "textarea" { d.node(id).first == NIL } else { d.attr(id, "value").unwrap_or("").is_empty() },
            Default => (self.is_checkable() && self.has("checked")) || (d.tag(id) == "option" && self.has("selected")),
            Indeterminate => self.indeterminate(),
            // Names without a dash always are; for the others scripts report it.
            Defined => !self.is_html() || !d.tag(id).contains('-') || d.state(id) & state::DEFINED != 0,
            Hover => d.hover != NIL && d.contains(id, d.hover),
            Active => d.active != NIL && d.contains(id, d.active),
            Focus => d.focus == id,
            FocusWithin => d.focus != NIL && d.contains(id, d.focus),
            State(_, bits) => d.state(id) & bits != 0,
            Open => matches!(d.tag(id), "details" | "dialog") && self.has("open"),
            Lang(l) => {
                let v = std::iter::once(id).chain(self.ancestors()).find_map(|a| d.attr(a, "lang")).unwrap_or("");
                !v.is_empty() && l.iter().any(|w| &**w == "*" || (v.len() >= w.len() && v.as_bytes()[..w.len()].eq_ignore_ascii_case(w.as_bytes()) && (v.len() == w.len() || v.as_bytes()[w.len()] == b'-')))
            }
            Dir(rtl) => std::iter::once(id).chain(self.ancestors()).find_map(|a| d.attr(a, "dir")).is_some_and(|v| v.eq_ignore_ascii_case("rtl")) == *rtl,
            Never(_) => false,
        }
    }
}

impl<'a> Element for El<'a> {
    type Impl = Css;
    #[inline] fn opaque(&self) -> OpaqueElement { opaque(self.d, self.id) }
    #[inline] fn parent_element(&self) -> Option<Self> { let p = self.d.node(self.id).parent; (p != NIL && self.d.is_element(p)).then(|| self.at(p)) }
    fn parent_node_is_shadow_root(&self) -> bool { let p = self.d.node(self.id).parent; p != NIL && matches!(self.d.node(p).data, NodeData::ShadowRoot { .. }) }
    fn containing_shadow_host(&self) -> Option<Self> {
        self.ancestors().find_map(|a| if let NodeData::ShadowRoot { host, .. } = self.d.node(a).data { Some(self.at(host)) } else { None })
    }
    fn is_pseudo_element(&self) -> bool { false }
    fn prev_sibling_element(&self) -> Option<Self> { let mut c = self.d.node(self.id).prev; while c != NIL { if self.d.is_element(c) { return Some(self.at(c)); } c = self.d.node(c).prev; } None }
    fn next_sibling_element(&self) -> Option<Self> { let mut c = self.d.node(self.id).next; while c != NIL { if self.d.is_element(c) { return Some(self.at(c)); } c = self.d.node(c).next; } None }
    fn first_element_child(&self) -> Option<Self> { let mut c = self.d.node(self.id).first; while c != NIL { if self.d.is_element(c) { return Some(self.at(c)); } c = self.d.node(c).next; } None }
    #[inline] fn is_html_element_in_html_document(&self) -> bool { self.is_html() }
    #[inline] fn has_local_name(&self, n: &LocalName) -> bool { self.d.qual_name(self.id).is_some_and(|q| q.local == *n) }
    #[inline] fn has_namespace(&self, n: &Namespace) -> bool { self.d.qual_name(self.id).is_some_and(|q| q.ns == *n) }
    fn is_same_type(&self, o: &Self) -> bool { match (self.d.qual_name(self.id), self.d.qual_name(o.id)) { (Some(a), Some(b)) => a.local == b.local && a.ns == b.ns, _ => false } }
    fn attr_matches(&self, ns: &NamespaceConstraint<&Namespace>, name: &Ident, op: &AttrSelectorOperation<&Str>) -> bool {
        self.d.attrs(self.id).iter().any(|a| a.name.local == name.0 && match ns { NamespaceConstraint::Any => true, NamespaceConstraint::Specific(n) => a.name.ns == **n } && op.eval_str(&a.value))
    }
    fn match_non_ts_pseudo_class(&self, pc: &PseudoClass, _: &mut MatchingContext<Css>) -> bool { self.pseudo(pc) }
    fn match_pseudo_element(&self, _: &PseudoElement, _: &mut MatchingContext<Css>) -> bool { false }
    fn apply_selector_flags(&self, _: ElementSelectorFlags) {}
    fn is_link(&self) -> bool { matches!(self.d.tag(self.id), "a" | "area") && self.has("href") }
    fn is_html_slot_element(&self) -> bool { self.is_html() && self.d.tag(self.id) == "slot" }
    #[inline]
    fn has_id(&self, id: &Ident, case: CaseSensitivity) -> bool { attr_atom(self.d, self.id, &local_name!("id")).is_some_and(|v| case.eq(v.as_bytes(), id.0.as_bytes())) }
    #[inline]
    fn has_class(&self, n: &Ident, case: CaseSensitivity) -> bool { attr_atom(self.d, self.id, &local_name!("class")).is_some_and(|v| class_eq(v, &n.0, case)) }
    fn has_custom_state(&self, _: &Ident) -> bool { false }
    fn imported_part(&self, _: &Ident) -> Option<Ident> { None }
    fn is_part(&self, n: &Ident) -> bool { self.d.attr(self.id, "part").is_some_and(|v| class_eq(v, &n.0, CaseSensitivity::CaseSensitive)) }
    fn is_empty(&self) -> bool { self.d.children(self.id).all(|c| match &self.d.node(c).data { NodeData::Element { .. } => false, NodeData::Text(t) => t.is_empty(), _ => true }) }
    fn is_root(&self) -> bool { self.d.node(self.id).parent == DOC }
    fn add_element_unique_hashes(&self, _: &mut BloomFilter) -> bool { false }
}

#[inline]
fn attr_atom<'a>(d: &'a Document, id: NodeId, name: &LocalName) -> Option<&'a str> {
    match &d.node(id).data { NodeData::Element { attrs, .. } => attrs.iter().find(|a| a.name.local == *name).map(|a| &*a.value), _ => None }
}

/// What the subject of a selector must have; lets a cascade bucket its rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key { Id(LocalName), Class(LocalName), Tag(LocalName), Any }

/// A parsed selector or selector list.
#[derive(Clone, Debug)]
pub struct Selector { list: SelectorList<Css>, fast: Option<Key> }

impl Selector {
    /// Parses one selector or a comma-separated list.
    pub fn parse(s: &str) -> Result<Selector, String> {
        let mut p = CssParser::new(s);
        let list = SelectorList::parse(&SelParser, &mut p, ParseRelative::No).map_err(|_| format!("'{s}' is not a valid selector."))?;
        let fast = match list.slice() {
            [one] => {
                let mut it = one.iter_raw_match_order();
                match (it.next(), it.next()) {
                    (Some(Component::ID(i)), None) => Some(Key::Id(i.0.clone())),
                    (Some(Component::Class(c)), None) => Some(Key::Class(c.0.clone())),
                    (Some(Component::LocalName(n)), None) if n.name == n.lower_name => Some(Key::Tag(n.name.0.clone())),
                    (Some(Component::ExplicitUniversalType), None) => Some(Key::Any),
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(Selector { list, fast })
    }
    /// Parses a comma-separated list into one `Selector` per part, each with its own specificity.
    pub fn parse_list(s: &str) -> Result<Vec<Selector>, String> {
        let all = Selector::parse(s)?;
        if all.list.len() == 1 { return Ok(vec![all]); }
        Ok(all.list.slice().iter().map(|x| Selector { list: SelectorList::from_one(x.clone()), fast: None }).collect())
    }
    /// ids << 20 | classes << 10 | tags; the highest one for a list.
    pub fn specificity(&self) -> u32 { self.list.slice().iter().map(|s| s.specificity()).max().unwrap_or(0) }
    /// "before", "after" ... when the (first) selector ends in a pseudo-element.
    pub fn pseudo_element(&self) -> Option<&str> { self.list.slice().first()?.pseudo_element().map(|p| &*p.0) }
    /// False for selectors ending in a pseudo-element; see `Matcher::matches_origin`.
    pub fn matches(&self, d: &Document, id: NodeId) -> bool { Matcher::new(d).matches(self, id) }
    /// Best bucket for the subject element. A list or a selector without id, class or tag gives `Any`.
    pub fn key(&self) -> Key {
        let [one] = self.list.slice() else { return Key::Any };
        let mut k = Key::Any;
        let mut it = one.iter();
        loop {
            for c in it.by_ref() {
                match c {
                    Component::ID(i) => return Key::Id(i.0.clone()),
                    Component::Class(c) => k = Key::Class(c.0.clone()),
                    Component::LocalName(n) if k == Key::Any && n.name == n.lower_name => k = Key::Tag(n.name.0.clone()),
                    _ => {}
                }
            }
            // The compound left of `::before` is the real subject.
            if it.next_sequence() != Some(selectors::parser::Combinator::PseudoElement) { return k; }
        }
    }
}

/// Matches many selectors against one unchanged document, sharing the :nth-* and :has caches.
pub struct Matcher<'a> { d: &'a Document, caches: SelectorCaches, quirks: QuirksMode }
impl<'a> Matcher<'a> {
    pub fn new(d: &'a Document) -> Self {
        let quirks = match d.quirks { Quirks::Full => QuirksMode::Quirks, Quirks::Limited => QuirksMode::LimitedQuirks, Quirks::No => QuirksMode::NoQuirks };
        Matcher { d, caches: SelectorCaches::default(), quirks }
    }
    pub fn matches(&mut self, s: &Selector, id: NodeId) -> bool { self.run(s, id, None, MatchingMode::Normal, None) }
    /// For a selector ending in a pseudo-element: does `id` match the part before it?
    pub fn matches_origin(&mut self, s: &Selector, id: NodeId) -> bool { self.run(s, id, None, MatchingMode::ForStatelessPseudoElement, None) }
    fn run(&mut self, s: &Selector, id: NodeId, scope: Option<OpaqueElement>, mode: MatchingMode, above: Option<&Above>) -> bool {
        if !self.d.is_element(id) { return false; }
        let mut cx = MatchingContext::<Css>::new(mode, above.map(|a| &*a.filter), &mut self.caches, self.quirks, NeedsSelectorFlags::No, MatchingForInvalidation::No);
        cx.scope_element = scope;
        let e = El { d: self.d, id };
        s.list.slice().iter().enumerate().any(|(i, x)| x.has_pseudo_element() == (mode == MatchingMode::ForStatelessPseudoElement) && matches_selector(x, 0, above.map(|a| &a.hashes[i]), e, &mut cx))
    }
    fn above(&self, s: &Selector) -> Option<Vec<AncestorHashes>> {
        let l: Vec<_> = s.list.slice().iter().map(|x| AncestorHashes::new(x, self.quirks)).collect();
        l.iter().any(|h| h.packed_hashes[0] != 0).then_some(l)
    }
}

/// Below this depth a filter of the names, ids and classes above an element tells that `section div` cannot match,
/// without a walk up to the root for each element.
const DEEP: usize = 128;
struct Above { hashes: Vec<AncestorHashes>, filter: Box<BloomFilter> }
impl Above {
    /// `id` and everything over it.
    fn new(d: &Document, mut id: NodeId, hashes: Vec<AncestorHashes>) -> Self {
        let mut a = Above { hashes, filter: Box::default() };
        while id != NIL { a.add(d, id); id = d.node(id).parent; }
        a
    }
    fn add(&mut self, d: &Document, id: NodeId) { each_hash(d, id, |h| self.filter.insert_hash(h)) }
    fn remove(&mut self, d: &Document, id: NodeId) { each_hash(d, id, |h| self.filter.remove_hash(h)) }
}
/// What `AncestorHashes` may ask an element above for.
fn each_hash(d: &Document, id: NodeId, mut f: impl FnMut(u32)) {
    let Some(q) = d.qual_name(id) else { return };
    f(q.local.precomputed_hash() & BLOOM_HASH_MASK); f(q.ns.precomputed_hash() & BLOOM_HASH_MASK);
    if let Some(i) = attr_atom(d, id, &local_name!("id")) { f(LocalName::from(i).precomputed_hash() & BLOOM_HASH_MASK) }
    if let Some(c) = attr_atom(d, id, &local_name!("class")) { for c in c.split_ascii_whitespace() { f(LocalName::from(c).precomputed_hash() & BLOOM_HASH_MASK) } }
}

type Cached = Result<Rc<Selector>, String>;
thread_local! { static CACHE: RefCell<FxHashMap<Box<str>, Cached>> = RefCell::default(); }
/// Parsed selector from the per-thread cache.
pub fn cached_selector(s: &str) -> Cached {
    CACHE.with_borrow_mut(|c| {
        if let Some(r) = c.get(s) { return r.clone(); }
        let r = Selector::parse(s).map(Rc::new);
        if c.len() >= 4096 { c.clear(); }
        c.insert(s.into(), r.clone());
        r
    })
}

impl Document {
    /// Calls `f` for each match in document order until it returns true.
    fn each_match(&self, root: NodeId, sel: &str, mut f: impl FnMut(NodeId) -> bool) -> Result<(), String> {
        let s = cached_selector(sel)?;
        let mut hit = |n: NodeId| f(n);
        match &s.fast {
            Some(Key::Id(i)) if self.quirks != Quirks::Full => {
                for n in self.descendants(root) { if attr_atom(self, n, &local_name!("id")) == Some(&**i) && hit(n) { break; } }
            }
            Some(Key::Class(c)) if self.quirks != Quirks::Full => {
                for n in self.descendants(root) {
                    if attr_atom(self, n, &local_name!("class")).is_some_and(|v| class_eq(v, c, CaseSensitivity::CaseSensitive)) && hit(n) { break; }
                }
            }
            Some(Key::Tag(t)) => for n in self.descendants(root) { if self.qual_name(n).is_some_and(|q| q.local == *t) && hit(n) { break; } },
            Some(Key::Any) => for n in self.descendants(root) { if self.is_element(n) && hit(n) { break; } },
            _ => {
                let mut m = Matcher::new(self);
                let scope = self.is_element(root).then(|| opaque(self, root));
                let (mut n, mut depth) = (root, 0);
                let mut above: Option<Above> = None;
                loop {
                    let first = self.node(n).first;
                    if first != NIL {
                        depth += 1;
                        if let Some(a) = &mut above { a.add(self, n) } else if depth == DEEP { above = m.above(&s).map(|h| Above::new(self, n, h)) }
                        n = first;
                    } else {
                        while n != root && self.node(n).next == NIL { n = self.node(n).parent; depth -= 1; if let Some(a) = &mut above { a.remove(self, n) } }
                        if n == root { break; }
                        n = self.node(n).next;
                    }
                    if m.run(&s, n, scope, MatchingMode::Normal, above.as_ref()) && hit(n) { break; }
                }
            }
        }
        Ok(())
    }
    pub fn query(&self, root: NodeId, sel: &str) -> Result<Option<NodeId>, String> {
        let mut r = None;
        self.each_match(root, sel, |n| { r = Some(n); true })?;
        Ok(r)
    }
    pub fn query_all(&self, root: NodeId, sel: &str) -> Result<Vec<NodeId>, String> {
        let mut r = Vec::new();
        self.each_match(root, sel, |n| { r.push(n); false })?;
        Ok(r)
    }
    /// Matches in the whole document and in every shadow tree of it. For simple selectors: each element is looked at by itself.
    pub fn query_deep(&self, sel: &str) -> Result<Vec<NodeId>, String> {
        let (s, mut m) = (cached_selector(sel)?, Matcher::new(self));
        Ok(self.descendants_deep().filter(|&n| self.is_element(n) && m.matches(&s, n)).collect())
    }
    pub fn matches(&self, id: NodeId, sel: &str) -> Result<bool, String> {
        let s = cached_selector(sel)?;
        Ok(self.is_element(id) && Matcher::new(self).run(&s, id, Some(opaque(self, id)), MatchingMode::Normal, None))
    }
    pub fn closest(&self, id: NodeId, sel: &str) -> Result<Option<NodeId>, String> {
        let s = cached_selector(sel)?;
        let mut m = Matcher::new(self);
        let scope = self.is_element(id).then(|| opaque(self, id));
        let mut c = id;
        for _ in 0..DEEP { if c == NIL { return Ok(None); } if m.run(&s, c, scope, MatchingMode::Normal, None) { return Ok(Some(c)); } c = self.node(c).parent; }
        let mut above = m.above(&s).map(|h| Above::new(self, c, h));
        while c != NIL {
            if let Some(a) = &mut above { a.remove(self, c) }
            if m.run(&s, c, scope, MatchingMode::Normal, above.as_ref()) { return Ok(Some(c)); }
            c = self.node(c).parent;
        }
        Ok(None)
    }
    /// First descendant of `root` with this id.
    pub fn by_id(&self, root: NodeId, id: &str) -> Option<NodeId> {
        if id.is_empty() { return None; }
        self.descendants(root).find(|&n| attr_atom(self, n, &local_name!("id")) == Some(id))
    }
    /// getElementsByTagName: "*" or a qualified name; HTML elements compare in lower case.
    pub fn by_tag(&self, root: NodeId, tag: &str) -> Vec<NodeId> {
        if tag == "*" { return self.descendants(root).filter(|&n| self.is_element(n)).collect(); }
        if tag.contains(':') {
            return self.descendants(root).filter(|&n| self.qual_name(n).is_some_and(|q| match &q.prefix {
                Some(p) if !p.is_empty() => tag.split_once(':') == Some((&**p, &*q.local)),
                _ => *q.local == *tag,
            })).collect();
        }
        let exact = LocalName::from(tag);
        let lower = if tag.bytes().any(|b| b.is_ascii_uppercase()) { LocalName::from(tag.to_ascii_lowercase()) } else { exact.clone() };
        self.descendants(root).filter(|&n| self.qual_name(n).is_some_and(|q| q.local == *(if q.ns == ns!(html) { &lower } else { &exact }) && q.prefix.as_ref().is_none_or(|p| p.is_empty()))).collect()
    }
    /// getElementsByClassName: elements having every class in the space-separated list.
    pub fn by_class(&self, root: NodeId, classes: &str) -> Vec<NodeId> {
        let want: Vec<&str> = classes.split_ascii_whitespace().collect();
        if want.is_empty() { return vec![]; }
        let case = if self.quirks == Quirks::Full { CaseSensitivity::AsciiCaseInsensitive } else { CaseSensitivity::CaseSensitive };
        self.descendants(root).filter(|&n| attr_atom(self, n, &local_name!("class")).is_some_and(|v| want.iter().all(|w| class_eq(v, w, case)))).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::*;
    const H: &str = r#"<!doctype html><html lang=en-GB><body><div id=main class="a b"><p class=x>1</p><p class="x y">2</p><p>3</p><ul><li>1<li class=on>2<li>3<li>4<li>5</ul></div>
<form><fieldset disabled><legend><input id=l></legend><input id=i></fieldset><input type=checkbox checked id=c><select><option id=o1>1<option id=o2>2</select><a href=/x>k</a><a>n</a></form><svg viewBox="0 0 1 1"><linearGradient id=g /></svg><span></span><x-y></x-y></body>"#;
    fn ids(d: &Document, s: &str) -> Vec<String> { d.query_all(DOC, s).unwrap().into_iter().map(|n| d.attr(n, "id").map(str::to_string).unwrap_or_else(|| d.text_content(n))).collect() }
    #[test] fn selectors() {
        let d = parse_document(H, true);
        for (s, want) in [
            ("#main", vec!["main"]), (".x", vec!["1", "2"]), ("p.x.y", vec!["2"]), ("div > p:not(.x)", vec!["3"]), ("li:nth-child(2n+1)", vec!["1", "3", "5"]),
            ("li:nth-last-child(1), .y", vec!["2", "5"]), ("li.on + li", vec!["3"]), ("li.on ~ li", vec!["3", "4", "5"]), ("p:first-child", vec!["1"]),
            (":is(p, li):has(+ .on)", vec!["1"]), ("div:has(> ul)", vec!["main"]), (":where(#main) p:nth-of-type(3)", vec!["3"]), ("input:disabled", vec!["i"]),
            ("input:enabled", vec!["l", "c"]), (":checked", vec!["c", "o1"]), (":any-link", vec!["k"]), ("span:empty", vec![""]), ("[id^=ma]", vec!["main"]),
            ("lineargradient", vec![]), ("linearGradient", vec!["g"]), ("P.x", vec!["1", "2"]), ("p:hover", vec![]), ("div::before", vec![]),
            ("li:nth-child(1 of .on)", vec!["2"]), ("[CLASS~=on]", vec!["2"]), ("#main:lang(en)", vec!["main"]), ("p:only-child", vec![]),
        ] { assert_eq!(ids(&d, s), want, "{s}"); }
        assert_eq!(d.query(DOC, ":root").unwrap(), Some(d.document_element()));
        for bad in ["", "p >", "..a", "p:nope", "[a=]", "a,,b", "!"] { assert!(d.query(DOC, bad).is_err(), "{bad}"); }
        let main = d.by_id(DOC, "main").unwrap();
        assert_eq!(d.query_all(main, ":scope > p").unwrap().len(), 3);
        assert_eq!(d.query_all(main, "body p").unwrap().len(), 3);
        let on = d.query(DOC, ".on").unwrap().unwrap();
        assert_eq!(d.closest(on, "div").unwrap(), Some(main));
        assert!(d.matches(on, "ul li").unwrap());
        assert_eq!(d.by_class(DOC, "b a"), vec![main]);
        assert_eq!(d.by_tag(DOC, "LI").len(), 5);
        assert_eq!(d.by_tag(DOC, "linearGradient").len(), 1);
    }
    #[test] fn live_state() {
        let mut d = parse_document(H, true);
        let (c, o2) = (d.by_id(DOC, "c").unwrap(), d.by_id(DOC, "o2").unwrap());
        d.set_state(c, state::CHECKED | state::UNCHECKED, state::UNCHECKED); d.set_state(o2, state::CHECKED, state::CHECKED); d.focus = c;
        assert_eq!(ids(&d, ":checked"), ["o2"]); assert_eq!(ids(&d, ":focus"), ["c"]); assert!(d.query(DOC, "form:focus-within").unwrap().is_some());
        let v = d.version; d.set_state(c, state::UNCHECKED, 0); assert!(d.version > v); assert_eq!(ids(&d, "input:checked"), ["c"]);
        let x = d.query(DOC, "x-y").unwrap().unwrap(); assert!(!d.matches(x, ":defined").unwrap()); d.set_state(x, state::DEFINED, state::DEFINED); assert!(d.matches(x, ":defined").unwrap());
    }
    #[test] fn cascade_api() {
        let d = parse_document(H, true);
        let main = d.by_id(DOC, "main").unwrap();
        let s = Selector::parse("body > div#main.a").unwrap();
        assert!(s.matches(&d, main));
        assert_eq!(s.specificity(), 1 << 20 | 1 << 10 | 2);
        assert_eq!(s.key(), Key::Id("main".into()));
        let b = Selector::parse("div.a::before").unwrap();
        assert_eq!(b.pseudo_element(), Some("before"));
        assert_eq!(b.key(), Key::Class("a".into()));
        assert!(!b.matches(&d, main));
        assert!(Matcher::new(&d).matches_origin(&b, main));
        assert_eq!(Selector::parse_list("a, .b, #c").unwrap().iter().map(|s| s.specificity()).collect::<Vec<_>>(), [1, 1 << 10, 1 << 20]);
    }
    /// `cargo test --profile fast -p rl-dom -- --ignored --nocapture speed`
    #[test] #[ignore] fn speed() {
        let h = format!("<!doctype html><body>{}", "<div class='row item'><a href='/x' class=link>text here</a><p id=q>some <b>bold</b> words</p></div>".repeat(20_000));
        let mut best = std::time::Duration::MAX;
        let mut d = Document::new();
        for _ in 0..40 { let t = std::time::Instant::now(); d = parse_document(&h, true); best = best.min(t.elapsed()); }
        println!("parse {} KB, {} nodes: {:?}", h.len() / 1024, d.nodes.len(), best);
        for s in [".link", "p", "#none", "div.row > a.link", "div:has(b)", "p:nth-child(2)", "body div p b"] { let t = std::time::Instant::now(); let n = d.query_all(DOC, s).unwrap().len(); println!("{s}: {n} in {:?}", t.elapsed()); }
        let t = std::time::Instant::now(); let o = d.outer_html(DOC); println!("serialize {} KB: {:?}", o.len() / 1024, t.elapsed());
    }
    #[test] fn descendant_selectors_on_a_very_deep_tree() {
        let n = 100_000;
        let d = parse_document(&format!("<!doctype html><section class='top a'><p></p>{}<i id=last class=z></i>", "<div>".repeat(n)), true);
        let t = std::time::Instant::now();
        assert_eq!(d.query_all(DOC, "article div").unwrap().len(), 0);
        assert_eq!(d.query_all(DOC, ".none > div, #none div").unwrap().len(), 0);
        assert_eq!(d.query_all(DOC, "section.a > div").unwrap().len(), 1);
        assert_eq!(d.query_all(DOC, "div div").unwrap().len(), n - 1);
        assert_eq!(d.query_all(DOC, "p ~ div i.z").unwrap(), [d.by_id(DOC, "last").unwrap()]);
        let last = d.by_id(DOC, "last").unwrap();
        assert_eq!(d.closest(last, "article div").unwrap(), None);
        assert_eq!(d.closest(last, "body section").unwrap(), Some(d.find_tag("section")));
        assert!(t.elapsed().as_millis() < 1500, "{:?}", t.elapsed());
    }
    /// The filter that is used below a certain depth must not change any answer.
    #[test] fn deep_and_shallow_answers_agree() {
        let unit = "<ul class='l x'><li id=k>a<b class=c>t</b><li class=x><p><i>1</i></p>";
        for doctype in ["", "<!doctype html>"] {
        let html = format!("{doctype}<main class=m>{}<em>e</em>", unit.repeat(60));
        let d = parse_document(&html, true); let mut m = Matcher::new(&d);
        for s in ["ul li", "li > ul > li.x p i", "main.m #k b", ".l .x .c", "ul > .x + li", "li ~ li i", "nav li", "main > ul > li", "p i, nav b", ":is(ul) b", "li:not(ul p) > p", "ul:has(i) b", "UL LI", "main em", ".L .X", "#K b"] {
            let sel = Selector::parse(s).unwrap();
            let slow: Vec<_> = d.descendants(DOC).filter(|&n| m.matches(&sel, n)).collect();
            assert_eq!(d.query_all(DOC, s).unwrap(), slow, "{s}");
            for n in d.descendants(DOC).collect::<Vec<_>>().into_iter().rev().take(9) {
                let mut c = n; let mut want = None; while c != NIL { if m.matches(&sel, c) { want = Some(c); break; } c = d.node(c).parent; }
                assert_eq!(d.closest(n, s).unwrap(), want, "{s}");
            }
        }
        }
    }
}
