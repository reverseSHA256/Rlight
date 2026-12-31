//! Cascade: rule matching, custom properties, computed values.
use crate::css::{self, *};
use crate::types::*;
use rl_dom::{Document, NIL, NodeData, NodeId};
use rl_engine::PageView;
use rustc_hash::{FxHashMap, FxHasher};
use std::{hash::{Hash, Hasher}, sync::{Arc, LazyLock, Mutex}};

pub type Props = FxHashMap<Arc<str>, Arc<str>>;
const UA: &str = r#"
[hidden]:not([hidden=until-found i]),[popover],area,base,basefont,datalist,head,link,meta,noembed,noframes,param,rp,script,style,template,title,dialog:not([open]){display:none}
[hidden=until-found i]{content-visibility:hidden}
html,body,address,blockquote,center,dialog,div,figure,figcaption,footer,form,header,hr,legend,listing,main,p,plaintext,pre,search,xmp,article,aside,h1,h2,h3,h4,h5,h6,hgroup,nav,section,dir,dd,dl,dt,menu,ol,ul,frameset,frame,details,summary,fieldset,optgroup,option,noscript{display:block}
slot{display:contents} li{display:list-item} noscript{display:none}
body{margin:8px} p,blockquote,figure,listing,plaintext,pre,xmp,dl,ol,ul,menu,dir{margin-top:1em;margin-bottom:1em}
blockquote,figure{margin-left:40px;margin-right:40px} dd{margin-left:40px} ol,ul,menu,dir{padding-left:40px} ol{list-style-type:decimal}
ul ul,ol ul{list-style-type:circle;margin-top:0;margin-bottom:0} ul ol,ol ol{margin-top:0;margin-bottom:0} ul ul ul,ol ul ul,ul ol ul{list-style-type:square}
h1{font-size:2em;margin:.67em 0} h2{font-size:1.5em;margin:.83em 0} h3{font-size:1.17em;margin:1em 0} h4{margin:1.33em 0} h5{font-size:.83em;margin:1.67em 0} h6{font-size:.67em;margin:2.33em 0}
h1,h2,h3,h4,h5,h6,b,strong,th{font-weight:bold} i,cite,em,var,address,dfn{font-style:italic} tt,code,kbd,samp,pre,listing,xmp,plaintext{font-family:monospace;font-size:13px}
pre,listing,xmp,plaintext{white-space:pre} pre code,pre samp,pre kbd{font-size:inherit} center{text-align:center} big{font-size:larger} small,sub,sup{font-size:smaller} sub{vertical-align:sub} sup{vertical-align:super}
u,ins{text-decoration:underline} s,strike,del{text-decoration:line-through} a[href]{color:#0000ee;text-decoration:underline;cursor:pointer} mark{background-color:yellow;color:black} nobr{white-space:nowrap}
hr{border:1px inset gray;margin:.5em auto;color:gray} fieldset{border:2px groove #c0c0c0;margin:0 2px;padding:.35em .75em .625em;min-width:min-content} legend{padding:0 2px} summary{display:list-item}
dialog{position:absolute;left:0;right:0;width:fit-content;height:fit-content;margin:auto;border:solid;padding:1em;background-color:white;color:black}
dialog:modal{position:fixed;top:0;bottom:0;max-width:calc(100% - 6px - 2em);max-height:calc(100% - 6px - 2em);overflow:auto}
[popover]:popover-open{display:block;position:fixed;top:0;right:0;bottom:0;left:0;width:fit-content;height:fit-content;margin:auto;border:solid;padding:.25em;overflow:auto;background-color:white;color:black}
table{display:table;box-sizing:border-box;border-spacing:2px;text-indent:0} caption{display:table-caption;text-align:center} tr{display:table-row;vertical-align:inherit} thead,tbody,tfoot{display:table-row-group;vertical-align:middle} td,th{display:table-cell;padding:1px;vertical-align:inherit} th{text-align:center} col,colgroup{display:table-column}
input,textarea,select,button{display:inline-block;font-family:Arial;font-size:13.333px;font-weight:400;font-style:normal;line-height:normal;letter-spacing:0;text-transform:none;text-indent:0;text-align:start;color:black;margin:0}
input,textarea{background-color:white;border:2px inset #767676;padding:1px 2px;cursor:text;box-sizing:content-box} textarea{border-width:1px;border-style:solid;padding:2px;white-space:pre-wrap;font-family:monospace;vertical-align:text-bottom}
select{background-color:white;border:1px solid #767676;box-sizing:border-box;white-space:pre} select option,select optgroup{display:none}
button,input[type=button],input[type=submit],input[type=reset]{background-color:#efefef;border:2px outset #767676;padding:1px 6px;text-align:center;cursor:default;box-sizing:border-box;white-space:pre} button{white-space:normal}
input[type=hidden]{display:none} input[type=checkbox],input[type=radio]{width:13px;height:13px;margin:3px 3px 3px 4px;padding:0;border:1px solid #767676;box-sizing:border-box} input[type=radio]{border-radius:50%;margin:3px 3px 0 5px}
input[type=range]{border:none;padding:0;margin:2px;background-color:transparent} input[type=color]{width:50px;height:27px;box-sizing:border-box} input[type=file]{border:none;background-color:transparent} input[type=image]{border:none;padding:0;background-color:transparent}
img,video,canvas,svg,iframe,embed,object,progress,meter{display:inline-block} iframe{border:2px inset} svg{overflow:hidden} audio:not([controls]){display:none} audio{display:inline-block;width:300px;height:54px} progress{width:10em;height:1em;vertical-align:-0.2em} meter{width:5em;height:1em;vertical-align:-0.2em} ruby{display:inline} rt{font-size:50%} q::before{content:"\201c"} q::after{content:"\201d"}
"#;
static UA_SHEET: LazyLock<Arc<Sheet>> = LazyLock::new(|| Arc::new(parse_sheet(UA, &Media { w: 1280.0, h: 720.0, dpr: 1.0, mobile: false, prefs: Default::default() })));

/// (sheet index, rule index) lists hashed by the key of the last compound selector.
#[derive(Default)]
struct Index { id: FxHashMap<String, Vec<(u32, u32)>>, class: FxHashMap<String, Vec<(u32, u32)>>, tag: FxHashMap<String, Vec<(u32, u32)>>, any: Vec<(u32, u32)>, host: Vec<(u32, u32)> }
pub struct Stylist { sheets: Vec<Arc<Sheet>>, layers: Vec<Vec<u16>>, index: Index, registered: Props }
impl Stylist {
    fn new(sheets: Vec<Arc<Sheet>>) -> Self {
        let mut names: Vec<String> = vec![]; let mut index = Index::default(); let mut registered = Props::default();
        for s in &sheets { for l in &s.layers {
            if names.contains(l) { continue; }
            // sublayers lose to their parent's own rules
            match names.iter().position(|n| l.starts_with(n.as_str()) && l.as_bytes().get(n.len()) == Some(&b'.')) { Some(p) => names.insert(p, l.clone()), None => names.push(l.clone()) }
        } }
        let layers = sheets.iter().map(|s| s.layers.iter().map(|l| names.iter().position(|n| n == l).unwrap() as u16).collect()).collect();
        for (si, s) in sheets.iter().enumerate() {
            for (k, v) in &s.registered { registered.insert(k.clone(), v.clone()); }
            for (ri, r) in s.rules.iter().enumerate() {
                let e = (si as u32, ri as u32);
                if r.host { index.host.push(e); continue; }
                match &r.key { Key::Id(k) => index.id.entry(k.clone()).or_default().push(e), Key::Class(k) => index.class.entry(k.clone()).or_default().push(e), Key::Tag(k) => index.tag.entry(k.clone()).or_default().push(e), Key::Any => index.any.push(e) }
            }
        }
        Stylist { sheets, layers, index, registered }
    }
    /// Matching rules as (cascade key, sheet, rule), unsorted. Sheet 0 is the UA sheet.
    fn collect(&self, doc: &Document, n: NodeId, scope: u8, host_only: bool, out: &mut Vec<Match>) {
        let mut mt = rl_dom::Matcher::new(doc);
        let mut test = |list: &[(u32, u32)]| for &(s, r) in list {
            let rule = &self.sheets[s as usize].rules[r as usize];
            if mt.matches(&rule.sel, n) {
                let layer = if rule.layer == NO_LAYER { NO_LAYER } else { self.layers[s as usize][rule.layer as usize] };
                out.push(Match { scope: if s == 0 { 0 } else { scope }, layer, spec: rule.spec, order: (s, r), pseudo: rule.pseudo, decls: rule.decls.clone() });
            }
        };
        if host_only { test(&self.index.host); return; }
        if let Some(l) = doc.attr(n, "id").and_then(|i| self.index.id.get(i)) { test(l) }
        if let Some(c) = doc.attr(n, "class") {
            let cs: Vec<&str> = c.split_ascii_whitespace().collect();
            for (i, c) in cs.iter().enumerate() { if !cs[..i].contains(c) { if let Some(l) = self.index.class.get(*c) { test(l) } } }
        }
        if let Some(l) = self.index.tag.get(doc.tag(n)) { test(l) }
        test(&self.index.any);
    }
}
struct Match { scope: u8, layer: u16, spec: u32, order: (u32, u32), pseudo: Pseudo, decls: Arc<[Decl]> }

static SHEETS: LazyLock<Mutex<FxHashMap<(u64, usize, [u32; 4]), Arc<Sheet>>>> = LazyLock::new(Default::default);
fn sheet(text: &str, m: &Media) -> Arc<Sheet> {
    let mut h = FxHasher::default(); text.hash(&mut h); let k = (h.finish(), text.len(), [m.w.to_bits(), m.h.to_bits(), m.dpr.to_bits(), m.mobile as u32 | (m.prefs.print as u32) << 1 | (m.prefs.dark as u32) << 2 | (m.prefs.reduced_motion as u32) << 3]);
    if let Some(s) = SHEETS.lock().unwrap().get(&k) { return s.clone(); }
    let s = Arc::new(parse_sheet(text, m)); let mut g = SHEETS.lock().unwrap();
    if g.len() > 512 { g.clear() } g.insert(k, s.clone()); s
}

/// Style of one element with what its children inherit.
#[derive(Clone)]
pub struct Styled { pub cs: Arc<ComputedStyle>, pub vars: Arc<Props> }
#[derive(Clone)]
pub struct PseudoStyle { pub style: Styled, pub content: Option<String> }
#[derive(Clone)]
struct Shared { me: Styled }

pub struct Styler {
    scopes: FxHashMap<NodeId, Arc<Stylist>>, plain: Arc<Stylist>,
    pub media: Media, root_fs: f32,
    share: FxHashMap<(usize, usize, u64), Shared>,
    pub styles: FxHashMap<NodeId, Styled>,
    pub pseudo: FxHashMap<(NodeId, bool), PseudoStyle>,
    keep: Vec<Arc<Props>>,
    /// Only what hides an element is asked for: a normal line height is then a guess, and no font is loaded for it.
    pub hiding_only: bool,
}
fn tree_root(doc: &Document, mut n: NodeId) -> NodeId { while doc.node(n).parent != NIL { n = doc.node(n).parent } n }

impl Styler {
    pub fn new(view: &PageView) -> Self {
        let media = Media { w: view.viewport.width as f32, h: view.viewport.height as f32, dpr: view.viewport.device_scale_factor, mobile: view.viewport.mobile, prefs: view.media };
        let mut by: FxHashMap<NodeId, Vec<Arc<Sheet>>> = FxHashMap::default();
        for (n, text) in &view.stylesheets {
            if (*n as usize) < view.doc.nodes.len() {
                if view.doc.attr(*n, "media").is_some_and(|m| !css::media(m, &media)) { continue; }
                by.entry(tree_root(view.doc, *n)).or_default().push(sheet(text, &media));
            } else { by.entry(rl_dom::DOC).or_default().push(sheet(text, &media)) }
        }
        let scopes = by.into_iter().map(|(k, mut v)| { v.insert(0, UA_SHEET.clone()); (k, Arc::new(Stylist::new(v))) }).collect();
        Styler { scopes, plain: Arc::new(Stylist::new(vec![UA_SHEET.clone()])), media, root_fs: 16.0, share: Default::default(), styles: Default::default(), pseudo: Default::default(), keep: vec![], hiding_only: false }
    }
    pub fn set_root_font(&mut self, fs: f32) { self.root_fs = fs }
    pub fn ctx(&self, fs: f32, lh: f32) -> Ctx { Ctx { fs, rfs: self.root_fs, vw: self.media.w, vh: self.media.h, lh } }
    pub fn root(&self) -> Styled { Styled { cs: Arc::new(ComputedStyle::default()), vars: self.scopes.get(&rl_dom::DOC).map(|s| Arc::new(s.registered.clone())).unwrap_or_default() } }

    pub fn style(&mut self, doc: &Document, n: NodeId, parent: &Styled, scope_root: NodeId) -> Styled {
        if let Some(s) = self.styles.get(&n) { return s.clone(); }
        let mut m = Vec::with_capacity(16);
        let st = self.scopes.get(&scope_root).unwrap_or(&self.plain).clone();
        st.collect(doc, n, 2, false, &mut m);
        if let NodeData::Element { shadow, .. } = &doc.node(n).data { if *shadow != NIL { if let Some(s) = self.scopes.get(shadow) { s.collect(doc, n, 1, true, &mut m) } } }
        m.sort_by(|a, b| (a.scope, a.layer, a.spec, a.order).cmp(&(b.scope, b.layer, b.spec, b.order)));
        let inline = doc.attr(n, "style").unwrap_or(""); let hints = hints(doc, n); let is_root = doc.node(n).parent == rl_dom::DOC;
        let mut h = FxHasher::default();
        for x in &m { (x.decls.as_ptr() as usize, x.scope, x.pseudo as u8).hash(&mut h) }
        inline.hash(&mut h); for d in &hints { d.name.hash(&mut h); d.value.hash(&mut h) } is_root.hash(&mut h);
        let attr_content = m.iter().any(|x| x.pseudo != Pseudo::None);
        let key = (Arc::as_ptr(&parent.cs) as usize, Arc::as_ptr(&parent.vars) as usize, h.finish());
        if !attr_content { if let Some(s) = self.share.get(&key) { let s = s.clone(); self.styles.insert(n, s.me.clone()); return s.me; } }
        let inline_d = decls_of(&strip_comments(inline));
        let me = self.cascade(&m, Pseudo::None, &hints, &inline_d, parent, is_root).unwrap().0;
        if is_root { self.root_fs = me.cs.font_size }
        self.keep.push(me.vars.clone());
        if attr_content {
            for (p, k) in [(Pseudo::Before, false), (Pseudo::After, true)] {
                if let Some((s, mut props)) = self.cascade(&m, p, &[], &[], &me, false) {
                    let content = props.remove("content").and_then(|c| content(&c, doc, n));
                    self.pseudo.insert((n, k), PseudoStyle { style: s, content });
                }
            }
        }
        if !attr_content { self.share.insert(key, Shared { me: me.clone() }); }
        self.styles.insert(n, me.clone()); me
    }

    fn cascade(&self, m: &[Match], pseudo: Pseudo, hints: &[Decl], inline: &[Decl], parent: &Styled, root: bool) -> Option<(Styled, Props)> {
        let mut order: Vec<&Decl> = Vec::with_capacity(32);
        let mine = || m.iter().filter(move |x| x.pseudo == pseudo);
        if pseudo != Pseudo::None && mine().next().is_none() { return None; }
        order.extend(mine().filter(|x| x.scope == 0).flat_map(|x| x.decls.iter()).filter(|d| !d.important));
        order.extend(hints.iter());
        order.extend(mine().filter(|x| x.scope != 0).flat_map(|x| x.decls.iter()).filter(|d| !d.important));
        order.extend(inline.iter().filter(|d| !d.important));
        let mut imp: Vec<&Match> = mine().filter(|x| x.decls.iter().any(|d| d.important)).collect();
        imp.sort_by_key(|x| (std::cmp::Reverse(x.scope), std::cmp::Reverse(x.layer), x.spec, x.order));
        let (ua, author): (Vec<&Match>, Vec<&Match>) = imp.into_iter().partition(|x| x.scope == 0);
        let layered = author.iter().filter(|x| x.layer != NO_LAYER); let open = author.iter().filter(|x| x.layer == NO_LAYER);
        for x in open { order.extend(x.decls.iter().filter(|d| d.important)) }
        order.extend(inline.iter().filter(|d| d.important));
        for x in layered.chain(ua.iter()) { order.extend(x.decls.iter().filter(|d| d.important)) }

        let mut vars = parent.vars.clone();
        if order.iter().any(|d| d.name.starts_with("--")) {
            let mut own: Props = Props::default();
            for d in &order { if d.name.starts_with("--") { own.insert(d.name.clone(), d.value.clone()); } }
            let mut all = (*vars).clone();
            let lookup = |k: &str| own.get(k).cloned().or_else(|| parent.vars.get(k).cloned());
            for (k, v) in &own {
                if css::is_wide(v) { if &**v == "initial" { all.remove(k); } continue; }
                // a variable naming itself is invalid; the depth limit ends longer loops
                let r = if has_var(v) { substitute(v, &|n| if n == &**k { None } else { lookup(n) }, 0) } else { Some(v.to_string()) };
                match r { Some(s) => { all.insert(k.clone(), s.into()); } None => { all.remove(k); } }
            }
            vars = Arc::new(all);
        }
        let mut p: Props = Props::with_capacity_and_hasher(order.len(), Default::default());
        for d in order {
            if d.name.starts_with("--") { continue; }
            if has_var(&d.value) {
                match substitute(&d.value, &|k| vars.get(k).cloned(), 0) {
                    Some(v) => expand(&d.name, v.trim(), &mut |k, v| { p.insert(k.into(), v.into()); }),
                    None => expand(&d.name, "unset", &mut |k, v| { p.insert(k.into(), v.into()); }),
                }
            } else { p.insert(d.name.clone(), d.value.clone()); }
        }
        let cs = self.compute(&mut p, &parent.cs, root);
        Some((Styled { cs: Arc::new(cs), vars }, p))
    }

    fn compute(&self, p: &mut Props, par: &ComputedStyle, root: bool) -> ComputedStyle {
        let init = ComputedStyle::default();
        let mut s = ComputedStyle {
            color: par.color, font_family: par.font_family.clone(), font_size: par.font_size, font_weight: par.font_weight, font_style: par.font_style, line_height: par.line_height, line_height_normal: par.line_height_normal,
            letter_spacing: par.letter_spacing, word_spacing: par.word_spacing, text_align: par.text_align, text_indent: par.text_indent, text_transform: par.text_transform, white_space: par.white_space, break_word: par.break_word, rtl: par.rtl,
            text_shadow: par.text_shadow.clone(), list_style: par.list_style, list_inside: par.list_inside, visibility: par.visibility, pointer_events_none: par.pointer_events_none, ..ComputedStyle::default()
        };
        let mut other = Props::default();
        for k in INHERITED_OTHER { if let Some(v) = par.other.get(*k) { other.insert((*k).into(), v.clone()); } }
        if p.is_empty() { if !other.is_empty() { s.other = Arc::new(other) } return s; }
        // inherit / initial / unset, then the parser; a failed parse leaves the default
        macro_rules! p { ($name:expr, $inh:expr, [$($f:tt)+], $v:ident => $e:expr) => { if let Some(val) = p.remove($name) { let $v = val.trim();
            match $v { "inherit" => s.$($f)+ = par.$($f)+.clone(), "initial" => s.$($f)+ = init.$($f)+.clone(), "unset" | "revert" | "revert-layer" => s.$($f)+ = if $inh { par.$($f)+.clone() } else { init.$($f)+.clone() }, _ => if let Some(x) = $e { s.$($f)+ = x } } } } }
        let pc = self.ctx(if root { 16.0 } else { par.font_size }, par.line_height);
        let mono = p.get("font-family").is_some_and(|f| f.contains("monospace"));
        p!("font-size", true, [font_size], v => css::parse_font_size(v, &pc, if root { 16.0 } else { par.font_size }).or(if mono { Some(13.0) } else { None }));
        let c = Ctx { rfs: if root { s.font_size } else { self.root_fs }, ..self.ctx(s.font_size, par.line_height) };
        let len = |v: &str| parse_len(v, &c); let px = |v: &str| match parse_len(v, &c) { Some(Length::Px(x)) => Some(x), _ => None };
        p!("color", true, [color], v => parse_color(v, par.color));
        let cur = s.color; for b in &mut s.border_color { *b = cur } s.outline_color = cur;
        p!("font-family", true, [font_family], v => Some(split_top(v, b',').iter().map(|f| f.trim_matches(['"', '\'']).to_string()).collect::<Vec<_>>().into()));
        p!("font-weight", true, [font_weight], v => match v { "normal" => Some(400), "bold" => Some(700), "bolder" => Some(if par.font_weight < 350 { 400 } else if par.font_weight < 550 { 700 } else { 900 }), "lighter" => Some(if par.font_weight < 550 { 100 } else if par.font_weight < 750 { 400 } else { 700 }), _ => parse_number(v).map(|n| n.clamp(1.0, 1000.0) as u16) });
        p!("font-style", true, [font_style], v => Some(if v == "italic" { FontStyle::Italic } else if v.starts_with("oblique") { FontStyle::Oblique } else { FontStyle::Normal }));
        // unitless line heights are inherited as a factor
        let lh = p.remove("line-height"); let own = lh.as_deref().map(str::trim).filter(|v| !matches!(*v, "inherit" | "unset" | "revert")).map(str::to_string).or_else(|| other.get("line-height").map(|v| v.to_string()));
        if let Some(v) = own {
            if v == "normal" || v == "initial" { s.line_height_normal = true; other.remove("line-height"); }
            else if let Some(n) = if v.ends_with('%') { None } else { parse_number(&v) } { s.line_height = n * s.font_size; s.line_height_normal = false; other.insert("line-height".into(), v.into()); }
            else if let Some(x) = len(&v).and_then(|l| l.resolve(s.font_size)) { s.line_height = x; s.line_height_normal = false; other.remove("line-height"); }
        }
        if s.line_height_normal { s.line_height = if self.hiding_only { s.font_size * 1.15 } else { crate::layout::normal_line_height(&s) } }
        p!("letter-spacing", true, [letter_spacing], v => if v == "normal" { Some(0.0) } else { len(v).and_then(|l| l.resolve(s.font_size)) });
        p!("word-spacing", true, [word_spacing], v => if v == "normal" { Some(0.0) } else { px(v) });
        p!("text-align", true, [text_align], v => Some(match v { "left" | "-webkit-left" => TextAlign::Left, "right" | "-webkit-right" => TextAlign::Right, "center" | "-webkit-center" => TextAlign::Center, "end" => TextAlign::End, "justify" => TextAlign::Justify, _ => TextAlign::Start }));
        p!("text-indent", true, [text_indent], v => len(v));
        p!("text-transform", true, [text_transform], v => Some(match v { "uppercase" => TextTransform::Uppercase, "lowercase" => TextTransform::Lowercase, "capitalize" => TextTransform::Capitalize, _ => TextTransform::None }));
        p!("white-space", true, [white_space], v => Some(match v { "nowrap" => WhiteSpace::Nowrap, "pre" => WhiteSpace::Pre, "pre-wrap" => WhiteSpace::PreWrap, "pre-line" => WhiteSpace::PreLine, "break-spaces" => WhiteSpace::BreakSpaces, _ => WhiteSpace::Normal }));
        p!("text-wrap", true, [white_space], v => if v == "nowrap" && s.white_space == WhiteSpace::Normal { Some(WhiteSpace::Nowrap) } else { None });
        for k in ["overflow-wrap", "word-break"] { p!(k, true, [break_word], v => if matches!(v, "break-word" | "anywhere" | "break-all") { Some(true) } else if k == "overflow-wrap" { Some(false) } else { None }); }
        p!("direction", true, [rtl], v => Some(v == "rtl"));
        p!("text-shadow", true, [text_shadow], v => Some(parse_shadows(v, cur, &c)));
        p!("list-style-type", true, [list_style], v => Some(match v { "none" => ListStyle::None, "circle" => ListStyle::Circle, "square" => ListStyle::Square, "decimal" => ListStyle::Decimal, "decimal-leading-zero" => ListStyle::DecimalLeadingZero, "lower-alpha" | "lower-latin" => ListStyle::LowerAlpha, "upper-alpha" | "upper-latin" => ListStyle::UpperAlpha, "lower-roman" => ListStyle::LowerRoman, "upper-roman" => ListStyle::UpperRoman, _ => ListStyle::Disc }));
        p!("list-style-position", true, [list_inside], v => Some(v == "inside"));
        p!("visibility", true, [visibility], v => Some(if v.eq_ignore_ascii_case("hidden") { Visibility::Hidden } else if v.eq_ignore_ascii_case("collapse") { Visibility::Collapse } else { Visibility::Visible }));
        p!("pointer-events", true, [pointer_events_none], v => Some(v == "none"));
        p!("display", false, [display], v => { if v.contains("webkit-") && v.contains("box") { other.insert("-webkit-box".into(), "1".into()); } parse_display(v) });
        p!("position", false, [position], v => Some(match v { "relative" => Position::Relative, "absolute" => Position::Absolute, "fixed" => Position::Fixed, "sticky" | "-webkit-sticky" => Position::Sticky, _ => Position::Static }));
        p!("float", false, [float], v => Some(match v { "left" | "inline-start" => Float::Left, "right" | "inline-end" => Float::Right, _ => Float::None }));
        p!("clear", false, [clear], v => Some(match v { "left" | "inline-start" => Clear::Left, "right" | "inline-end" => Clear::Right, "both" => Clear::Both, _ => Clear::None }));
        p!("opacity", false, [opacity], v => parse_number(v).map(|n| n.clamp(0.0, 1.0)));
        let ov = |v: &str| Some(match v { "hidden" => Overflow::Hidden, "clip" => Overflow::Clip, "scroll" => Overflow::Scroll, "auto" | "overlay" => Overflow::Auto, _ => Overflow::Visible });
        p!("overflow-x", false, [overflow_x], v => ov(v)); p!("overflow-y", false, [overflow_y], v => ov(v));
        if s.overflow_x == Overflow::Visible && !matches!(s.overflow_y, Overflow::Visible | Overflow::Clip) { s.overflow_x = Overflow::Auto }
        if s.overflow_y == Overflow::Visible && !matches!(s.overflow_x, Overflow::Visible | Overflow::Clip) { s.overflow_y = Overflow::Auto }
        p!("z-index", false, [z_index], v => Some(parse_number(v).map(|n| n as i32)));
        p!("background-color", false, [background_color], v => parse_color(v, cur));
        for kind in ["background", "mask"] { if let Some(img) = p.remove(&*format!("{kind}-image")) { if !is_wide(&img) {
            let get = |p: &mut Props, k: &str| p.remove(k).filter(|v| !is_wide(v)); let (pos, size, rep) = (get(p, &format!("{kind}-position")), get(p, &format!("{kind}-size")), get(p, &format!("{kind}-repeat")));
            let list = |v: &Option<Arc<str>>| v.as_ref().map(|v| split_top(v, b',').into_iter().map(String::from).collect::<Vec<_>>()).unwrap_or_default(); let (pos, size, rep) = (list(&pos), list(&size), list(&rep));
            other.insert(format!("{kind}-image").into(), img.clone());
            for (i, l) in split_top(&img, b',').iter().enumerate() { if let Some(image) = parse_image(l, cur, &c) {
                let at = |v: &Vec<String>| if v.is_empty() { None } else { Some(v[i % v.len()].clone()) };
                if kind == "mask" { &mut s.mask } else { &mut s.background }.push(BgLayer { image, size: at(&size).map_or(BgSize::Auto, |v| match v.as_str() { "cover" => BgSize::Cover, "contain" => BgSize::Contain, "auto" => BgSize::Auto, v => { let w = words(v); let g = |i: usize| w.get(i).and_then(|x| len(x)).unwrap_or(Length::Auto); BgSize::Size(g(0), g(1)) } }),
                    pos: at(&pos).map_or((Length::ZERO, Length::ZERO), |v| parse_pos(&v, &c)), repeat: at(&rep).map_or((true, true), |r| { let w = words(&r); match w[..] { ["repeat-x"] => (true, false), ["repeat-y"] => (false, true), [a] => (a != "no-repeat", a != "no-repeat"), [a, b, ..] => (a != "no-repeat", b != "no-repeat"), _ => (true, true) } }) });
            } }
        } } }
        const S: [&str; 4] = ["top", "right", "bottom", "left"];
        for i in 0..4 {
            let n = S[i];
            p!(&*format!("border-{n}-style"), false, [border_style[i]], v => parse_border_style(v));
            s.border_width[i] = 3.0;
            p!(&*format!("border-{n}-width"), false, [border_width[i]], v => match v { "thin" => Some(1.0), "medium" => Some(3.0), "thick" => Some(5.0), _ => px(v).map(|x| x.max(0.0)) });
            if matches!(s.border_style[i], BorderStyle::None | BorderStyle::Hidden) { s.border_width[i] = 0.0 } else if s.border_width[i] > 0.0 { s.border_width[i] = s.border_width[i].floor().max(1.0) }
            p!(&*format!("border-{n}-color"), false, [border_color[i]], v => parse_color(v, cur));
            p!(&*format!("margin-{n}"), false, [margin[i]], v => len(v));
            p!(&*format!("padding-{n}"), false, [padding[i]], v => len(v).map(|l| if let Length::Px(x) = l { Length::Px(x.max(0.0)) } else if l == Length::Auto { Length::ZERO } else { l }));
            p!(n, false, [inset[i]], v => len(v));
            let rk = ["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"][i];
            p!(rk, false, [border_radius[i]], v => words(v).first().and_then(|x| len(x)));
        }
        p!("outline-style", false, [outline_style], v => parse_border_style(v)); s.outline_width = 3.0;
        p!("outline-width", false, [outline_width], v => match v { "thin" => Some(1.0), "medium" => Some(3.0), "thick" => Some(5.0), _ => px(v) }); if s.outline_style == BorderStyle::None { s.outline_width = 0.0 }
        p!("outline-color", false, [outline_color], v => parse_color(v, cur));
        p!("box-shadow", false, [box_shadow], v => Some(parse_shadows(v, cur, &c)));
        p!("vertical-align", false, [vertical_align], v => Some(match v { "top" => VerticalAlign::Top, "middle" => VerticalAlign::Middle, "bottom" => VerticalAlign::Bottom, "text-top" => VerticalAlign::TextTop, "text-bottom" => VerticalAlign::TextBottom, "sub" => VerticalAlign::Sub, "super" => VerticalAlign::Super, _ => len(v).and_then(|l| l.resolve(s.line_height)).map_or(VerticalAlign::Baseline, VerticalAlign::Px) }));
        p!("text-overflow", false, [ellipsis], v => Some(v.contains("ellipsis")));
        p!("text-decoration-line", false, [text_decoration], v => Some(TextDecoration { underline: v.contains("underline"), overline: v.contains("overline"), line_through: v.contains("line-through") }));
        p!("text-decoration-color", false, [text_decoration_color], v => Some(if v.eq_ignore_ascii_case("currentcolor") { None } else { parse_color(v, cur) }));
        // decorations reach inline and block descendants, not atomic inlines or out-of-flow boxes
        if s.float == Float::None && !matches!(s.position, Position::Absolute | Position::Fixed) && !matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable) && par.text_decoration.any() {
            let d = &mut s.text_decoration; if !d.any() { s.text_decoration_color = Some(par.text_decoration_color.unwrap_or(par.color)) }
            let q = par.text_decoration; d.underline |= q.underline; d.overline |= q.overline; d.line_through |= q.line_through;
        }
        p!("transform-origin", false, [transform_origin], v => Some(parse_pos(v, &c)));
        p!("object-fit", false, [object_fit], v => Some(match v { "contain" => ObjectFit::Contain, "cover" => ObjectFit::Cover, "none" => ObjectFit::None, "scale-down" => ObjectFit::ScaleDown, _ => ObjectFit::Fill }));
        p!("width", false, [width], v => len(v)); p!("height", false, [height], v => len(v)); p!("min-width", false, [min_width], v => len(v)); p!("min-height", false, [min_height], v => len(v));
        p!("max-width", false, [max_width], v => if v == "none" { Some(Length::Auto) } else { len(v) }); p!("max-height", false, [max_height], v => if v == "none" { Some(Length::Auto) } else { len(v) });
        p!("box-sizing", false, [border_box], v => Some(v == "border-box"));
        p!("aspect-ratio", false, [aspect_ratio], v => Some({ let v = v.trim_start_matches("auto").trim(); let (a, b) = v.split_once('/').unwrap_or((v, "1")); match (parse_number(a), parse_number(b)) { (Some(a), Some(b)) if a > 0.0 && b > 0.0 => Some(a / b), _ => None } }));
        // out-of-flow and floated boxes are blockified
        if root || s.float != Float::None || matches!(s.position, Position::Absolute | Position::Fixed) { s.display = blockify(s.display) }
        for (k, v) in p.iter() {
            if &**k == "content" { continue; }
            match &**v { "inherit" => match par.other.get(k) { Some(x) => { other.insert(k.clone(), x.clone()); } None => { other.remove(k); } }, "initial" => { other.remove(k); } "unset" | "revert" | "revert-layer" => if !INHERITED_OTHER.contains(&&**k) { other.remove(k); }, _ => { other.insert(k.clone(), if v.contains("em") && (&**k).contains("gap") { len(v).and_then(|l| l.resolve(0.0)).map_or(v.clone(), |x| format!("{x}px").into()) } else { v.clone() }); } }
        }
        if !other.is_empty() { s.other = Arc::new(other) }
        s
    }
}
const INHERITED_OTHER: &[&str] = &["line-height", "cursor", "border-collapse", "border-spacing", "caption-side", "empty-cells", "quotes", "user-select", "-webkit-font-smoothing", "font-variant", "font-stretch", "tab-size", "hyphens", "writing-mode", "fill", "stroke", "stroke-width", "color-scheme", "accent-color", "caret-color", "word-break", "orphans", "widows"];
pub fn blockify(d: Display) -> Display { match d { Display::Inline | Display::InlineBlock => Display::Block, Display::InlineFlex => Display::Flex, Display::InlineGrid => Display::Grid, Display::InlineTable => Display::Table, Display::TableCell | Display::TableRow | Display::TableRowGroup | Display::TableCaption => Display::Block, d => d } }
fn parse_pos(v: &str, c: &Ctx) -> (Length, Length) {
    let w = words(v); let (mut x, mut y) = (None, None);
    if w.len() >= 3 { let mut i = 0; while i < w.len() { let off = w.get(i + 1).and_then(|o| parse_len(o, c)); let base = |end: bool| match (end, off) { (false, o) => o.unwrap_or(Length::ZERO), (true, Some(Length::Px(p))) => Length::Calc { px: -p, pct: 1.0 }, (true, Some(Length::Percent(p))) => Length::Percent(1.0 - p), _ => Length::Percent(1.0) };
        match w[i] { "left" => x = Some(base(false)), "right" => x = Some(base(true)), "top" => y = Some(base(false)), "bottom" => y = Some(base(true)), _ => {} } i += if off.is_some() { 2 } else { 1 } } if x.is_some() || y.is_some() { return (x.unwrap_or(Length::Percent(0.5)), y.unwrap_or(Length::Percent(0.5))); } }
    for t in w.iter().take(2) { match *t { "left" => x = Some(Length::ZERO), "right" => x = Some(Length::Percent(1.0)), "top" => y = Some(Length::ZERO), "bottom" => y = Some(Length::Percent(1.0)), "center" => {} t => if let Some(l) = parse_len(t, c) { if x.is_none() && !(w.len() > 1 && std::ptr::eq(t, w[1])) { x = Some(l) } else { y = Some(l) } } } }
    (x.unwrap_or(Length::Percent(0.5)), y.unwrap_or(Length::Percent(0.5)))
}
fn content(v: &str, doc: &Document, n: NodeId) -> Option<String> {
    if matches!(v, "none" | "normal") || is_wide(v) { return None; }
    let mut s = String::new();
    for w in words(split_top(v, b'/')[0]) {
        if w.starts_with(['"', '\'']) { { let q = &w[1..]; s.push_str(&unescape_str(q.strip_suffix(&w[..1]).unwrap_or(q))) } } else if let Some(a) = w.strip_prefix("attr(") { s.push_str(doc.attr(n, a.trim_end_matches(')').trim()).unwrap_or("")) } else if w == "open-quote" { s.push('\u{201c}') } else if w == "close-quote" { s.push('\u{201d}') }
    }
    Some(s)
}
fn unescape_str(s: &str) -> String {
    let mut o = String::new(); let mut it = s.chars().peekable();
    while let Some(c) = it.next() { if c != '\\' { o.push(c); continue; } let mut h = String::new(); while h.len() < 6 && it.peek().is_some_and(|c| c.is_ascii_hexdigit()) { h.push(it.next().unwrap()) }
        if h.is_empty() { if let Some(c) = it.next() { if c != '\n' { o.push(c) } } } else { if it.peek() == Some(&' ') { it.next(); } o.push(u32::from_str_radix(&h, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}')) } }
    o
}
/// Presentational attributes.
fn hints(doc: &Document, n: NodeId) -> Vec<Decl> {
    let mut v = vec![]; let tag = doc.tag(n); let attrs = doc.attrs(n); if attrs.is_empty() && tag != "table" { return v; }
    let mut add = |k: &str, x: String| v.push(Decl { name: k.into(), value: x.into(), important: false });
    // <center> and align=center move a table inside them, and its text starts at the left again
    if tag == "table" {
        let mut p = doc.node(n).parent; while p != NIL && !matches!(doc.tag(p), "center" | "td" | "th" | "table" | "body") && doc.attr(p, "align").is_none() { p = doc.node(p).parent }
        if p != NIL && (doc.tag(p) == "center" || doc.attr(p, "align").is_some_and(|a| matches!(&*a.to_ascii_lowercase(), "center" | "middle"))) { add("text-align", "start".into()); if doc.attr(n, "align").is_none() { add("margin-left", "auto".into()); add("margin-right", "auto".into()) } }
    }
    let dim = |x: &str| -> Option<String> { let x = x.trim(); let e = x.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(x.len()); let k: f32 = x[..e].parse().ok()?; Some(if x[e..].starts_with('%') { format!("{k}%") } else { format!("{k}px") }) };
    for a in attrs {
        let x = &*a.value;
        match (&*a.name.local, tag) {
            ("width", "img" | "video" | "canvas" | "iframe" | "embed" | "object" | "table" | "td" | "th" | "col" | "hr" | "svg") => if let Some(d) = dim(x) { if d != "0px" || !matches!(tag, "table" | "td" | "th") { add("width", d) } },
            ("height", "img" | "video" | "canvas" | "iframe" | "embed" | "object" | "table" | "td" | "th" | "tr" | "svg") => if let Some(d) = dim(x) { add("height", d) },
            ("bgcolor", _) => { let c = if parse_color(x, Color::BLACK).is_none() && x.len() == 6 { format!("#{x}") } else { x.to_string() }; if parse_color(&c, Color::BLACK).is_some() { add("background-color", c) } }
            ("color", "font") | ("text", "body") => { let c = if parse_color(x, Color::BLACK).is_none() { format!("#{x}") } else { x.to_string() }; if parse_color(&c, Color::BLACK).is_some() { add("color", c) } }
            ("face", "font") => add("font-family", x.to_string()),
            ("size", "font") => { let k = x.trim(); let i = match k.as_bytes().first() { Some(b'+') => 3 + k[1..].parse::<i32>().unwrap_or(0), Some(b'-') => 3 - k[1..].parse::<i32>().unwrap_or(0), _ => k.parse().unwrap_or(3) }; add("font-size", ["10px", "13px", "16px", "18px", "24px", "32px", "48px"][(i.clamp(1, 7) - 1) as usize].into()) }
            ("align", "img") => match x.to_ascii_lowercase().as_str() { "left" => add("float", "left".into()), "right" => add("float", "right".into()), "middle" => add("vertical-align", "middle".into()), _ => {} },
            ("align", "table") => match x.to_ascii_lowercase().as_str() { "center" => { add("margin-left", "auto".into()); add("margin-right", "auto".into()) } "right" => add("float", "right".into()), "left" => add("float", "left".into()), _ => {} },
            ("align", _) => add("text-align", x.to_ascii_lowercase()),
            ("valign", _) => add("vertical-align", x.to_ascii_lowercase()),
            ("nowrap", "td" | "th") => add("white-space", "nowrap".into()),
            ("dir", _) => if matches!(x, "rtl" | "ltr") { add("direction", x.into()) },
            ("border", "table") => { let w = x.parse::<f32>().unwrap_or(1.0); if w > 0.0 { for s in ["top", "right", "bottom", "left"] { add(&format!("border-{s}-width"), format!("{w}px")); add(&format!("border-{s}-style"), "outset".into()) } } }
            ("cellspacing", "table") => if let Some(d) = dim(x) { add("border-spacing", d) },
            ("type", "ol") => add("list-style-type", match x { "a" => "lower-alpha", "A" => "upper-alpha", "i" => "lower-roman", "I" => "upper-roman", _ => "decimal" }.into()),
            _ => {}
        }
    }
    if matches!(tag, "td" | "th") {
        let mut t = doc.node(n).parent; while t != NIL && doc.tag(t) != "table" { t = doc.node(t).parent }
        if t != NIL {
            if let Some(d) = doc.attr(t, "cellpadding").and_then(dim) { for s in ["top", "right", "bottom", "left"] { add(&format!("padding-{s}"), d.clone()) } }
            if doc.attr(t, "border").is_some_and(|b| b != "0") { for s in ["top", "right", "bottom", "left"] { add(&format!("border-{s}-width"), "1px".into()); add(&format!("border-{s}-style"), "inset".into()) } }
        }
    }
    v
}

/// Elements that match a rule which may hide them: `display: none`, `visibility` or `content-visibility: hidden`. The other rules
/// are not looked at, so what these elements really get has to be asked for. <html> and <body> do not count: a page that hides
/// all of itself waits for something that did not happen.
pub fn veiled(view: &PageView) -> rustc_hash::FxHashSet<NodeId> {
    #[derive(Default)]
    struct By<'a> { id: FxHashMap<&'a str, Vec<&'a Rule>>, class: FxHashMap<&'a str, Vec<&'a Rule>>, tag: FxHashMap<&'a str, Vec<&'a Rule>>, any: Vec<&'a Rule>, host: Vec<&'a Rule> }
    let d: &Document = view.doc; let mut out = rustc_hash::FxHashSet::default();
    if !view.stylesheets.iter().any(|(_, s)| may_hide(s)) { return out }
    let media = Media { w: view.viewport.width as f32, h: view.viewport.height as f32, dpr: view.viewport.device_scale_factor, mobile: view.viewport.mobile, prefs: view.media };
    let mut sheets: Vec<(NodeId, Arc<Sheet>)> = vec![];
    for (n, text) in &view.stylesheets { let known = (*n as usize) < d.nodes.len(); if may_hide(text) && !(known && d.attr(*n, "media").is_some_and(|m| !css::media(m, &media))) { sheets.push((if known { tree_root(d, *n) } else { rl_dom::DOC }, sheet(text, &media))) } }
    let mut by: FxHashMap<NodeId, By> = FxHashMap::default();
    let hides = |x: &Decl| match &*x.name { "display" => &*x.value == "none" || has_var(&x.value), "visibility" => matches!(&*x.value, "hidden" | "collapse") || has_var(&x.value), "content-visibility" => &*x.value == "hidden", _ => false };
    for (scope, s) in &sheets { for r in s.rules.iter().filter(|r| r.pseudo == Pseudo::None && r.decls.iter().any(hides)) {
        let b = by.entry(*scope).or_default(); if r.host { b.host.push(r); continue }
        match &r.key { Key::Id(k) => b.id.entry(k).or_default().push(r), Key::Class(k) => b.class.entry(k).or_default().push(r), Key::Tag(k) => b.tag.entry(k).or_default().push(r), Key::Any => b.any.push(r) }
    } }
    for (scope, b) in &by {
        let mut mt = rl_dom::Matcher::new(d);
        if let NodeData::ShadowRoot { host, .. } = d.node(*scope).data { if b.host.iter().any(|r| mt.matches(&r.sel, host)) { out.insert(host); } }
        for n in d.descendants(*scope) {
            if !d.is_element(n) || matches!(d.tag(n), "html" | "body") { continue }
            let mut test = |l: Option<&Vec<&Rule>>| l.is_some_and(|l| l.iter().any(|r| mt.matches(&r.sel, n)));
            if test(Some(&b.any)) || (!b.tag.is_empty() && test(b.tag.get(d.tag(n)))) || (!b.id.is_empty() && test(d.attr(n, "id").and_then(|i| b.id.get(i))))
                || (!b.class.is_empty() && d.attr(n, "class").is_some_and(|c| c.split_ascii_whitespace().any(|c| test(b.class.get(c))))) { out.insert(n); }
        }
    }
    out
}
/// A quick look at the text of a style sheet, before anybody reads its rules
fn may_hide(s: &str) -> bool {
    let after = |name: &str, l: &[&str]| s.split(name).skip(1).any(|r| r.trim_start().strip_prefix(':').is_some_and(|v| { let v = v.trim_start(); l.iter().any(|w| v.get(..w.len()).is_some_and(|x| x.eq_ignore_ascii_case(w))) }));
    // "visibility" also finds content-visibility
    after("display", &["none", "var("]) || after("visibility", &["hidden", "collapse", "var("])
}
