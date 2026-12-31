use crate::*;
use rl_dom::*;
use rl_engine::{LayoutProvider, PageView, Scrolls, Viewport};
use std::sync::Arc;

fn page<R>(html: &str, f: impl FnOnce(&PageView) -> R) -> R {
    let mut doc = parse_document(html, true); let sheets = doc.descendants(DOC).filter(|n| doc.tag(*n) == "style").map(|n| (n, Arc::from(doc.text_content(n).as_str()))).collect();
    let v = PageView { doc: &mut doc, url: "about:blank".into(), viewport: Viewport { width: 1000, height: 800, device_scale_factor: 1.0, mobile: false }, scroll: (0.0, 0.0), media: Default::default(), stylesheets: sheets }; f(&v)
}
fn id(v: &PageView, i: &str) -> NodeId { v.doc.descendants(DOC).find(|n| v.doc.attr(*n, "id") == Some(i)).unwrap() }
fn rects(html: &str, ids: &[&str]) -> Vec<Option<[f32; 4]>> { page(&format!("<!doctype html><style>body{{margin:0}}</style>{html}"), |v| { let r = Provider.rects(v); ids.iter().map(|i| r.get(&id(v, i)).copied()).collect() }) }
fn top(v: &PageView, x: f32, y: f32) -> NodeId { Provider.hits(v, &Scrolls::default(), x, y, false)[0] }
fn css_of(html: &str, i: &str, p: &str) -> String { page(&format!("<!doctype html>{html}"), |v| Provider.computed(v, id(v, i), p).unwrap_or("<none>".into())) }

#[test] fn blocks_and_margins() {
    let r = rects("<div id=a style='height:50px;margin:10px'></div><div id=b style='width:50%;height:calc(20px + 1em);padding:5px;border:1px solid'></div><div id=c style='display:none'><p id=d>x</div>", &["a", "b", "c", "d"]);
    assert_eq!(r[0], Some([10.0, 10.0, 980.0, 50.0])); assert_eq!(r[1], Some([0.0, 70.0, 512.0, 48.0])); assert_eq!(r[2], None); assert_eq!(r[3], None);
}
#[test] fn flex_grid_abs() {
    let r = rects("<div style='display:flex;gap:10px;width:310px'><div id=a style='flex:1;height:10px'></div><div id=b style='flex:2'></div></div><div style='display:grid;grid-template-columns:repeat(3,1fr);width:300px'><i></i><b id=c style='grid-column:2/4;height:7px'></b></div><div style='position:relative;width:200px;height:100px'><div><p style='margin:0'><span id=d style='position:absolute;right:5px;bottom:6px;width:20px;height:10px'></span></div></div><div id=e style='position:fixed;inset:0'></div>", &["a", "b", "c", "d", "e"]);
    assert_eq!(r[0], Some([0.0, 0.0, 100.0, 10.0])); assert_eq!(r[1], Some([110.0, 0.0, 200.0, 10.0])); assert_eq!(r[2], Some([100.0, 10.0, 200.0, 7.0])); assert_eq!(r[3], Some([175.0, 101.0, 20.0, 10.0])); assert_eq!(r[4], Some([0.0, 0.0, 1000.0, 800.0]));
}
#[test] fn text_wraps_and_inline_boxes() {
    let r = rects("<p id=a style='margin:0;width:120px;font:16px/20px Arial'>one two three <b id=b>four</b> five six seven eight nine ten</p><p style='margin:0'><button id=c>Go</button> <a id=d href=#>link <img id=e width=30 height=20></a></p><div id=f style='width:50px;word-break:break-all;font:16px/20px Arial'>abcdefghijklmnopqrstuvwxyz<i>x</i></div>", &["a", "b", "c", "d", "e", "f"]);
    let a = r[0].unwrap(); assert!(a[3] >= 60.0 && a[3] % 20.0 == 0.0, "{a:?}"); let b = r[1].unwrap(); assert!(b[2] > 20.0 && b[2] < 45.0, "{b:?}"); let c = r[2].unwrap(); assert!(c[2] > 20.0 && c[2] < 60.0 && c[3] > 15.0, "{c:?}");
    assert!(r[3].unwrap()[0] > c[0] + c[2]); assert_eq!(&r[4].unwrap()[2..], &[30.0, 20.0]); assert!(r[5].unwrap()[3] >= 80.0, "{:?}", r[5]);
}
#[test] fn tables() {
    let r = rects("<table id=t style='border-spacing:0'><tr id=r><td id=a style='padding:0;width:100px;height:20px'><td id=b style='padding:0;width:50px'></tr><tr><td id=c colspan=2 style='padding:0;height:10px'></table>", &["t", "r", "a", "b", "c"]);
    assert_eq!(r[0], Some([0.0, 0.0, 150.0, 30.0])); assert_eq!(r[1], Some([0.0, 0.0, 150.0, 20.0])); assert_eq!(r[3], Some([100.0, 0.0, 50.0, 20.0])); assert_eq!(r[4], Some([0.0, 20.0, 150.0, 10.0]));
}
#[test] fn floats() {
    let r = rects("<div id=w style='display:flow-root;width:300px'><div id=a style='float:left;width:100px;height:40px'></div><p id=p style='margin:0'>text</p></div>", &["a", "p", "w"]);
    assert_eq!(r[0], Some([0.0, 0.0, 100.0, 40.0])); assert!(r[1].unwrap()[0] >= 99.0, "{:?}", r[1]); assert_eq!(r[2].unwrap()[3], 40.0);
}
#[test] fn cascade() {
    let s = "<style>:root{--c:#ff0000;--p:1px 2px} #a{color:blue} .x{color:green!important} @layer l{#a{width:9px;height:7px!important}} div{width:20px;height:8px!important} @media (min-width:600px) and (max-width:1200px){.x{padding:var(--p)}} @media print{.x{padding:9px}} .x{ &.y{ margin:3px } > span{color:var(--nope,var(--c))} } @supports (display:grid) and (not (foo:bar(1))){.x{opacity:.5}} .x::before{content:'>'}</style><div id=a class='x y' style='color:pink;font-size:20px'><span id=b style='width:2em;display:inline-block;background:url(a.png) no-repeat center/cover, #0f0'>x</span></div>";
    assert_eq!(css_of(s, "a", "color"), "rgb(0, 128, 0)"); assert_eq!(css_of(s, "a", "width"), "20px"); assert_eq!(css_of(s, "a", "height"), "7px"); assert_eq!(css_of(s, "a", "padding"), "1px 2px"); assert_eq!(css_of(s, "a", "margin-left"), "3px"); assert_eq!(css_of(s, "a", "opacity"), "0.5");
    assert_eq!(css_of(s, "b", "color"), "rgb(255, 0, 0)"); assert_eq!(css_of(s, "b", "width"), "40px"); assert_eq!(css_of(s, "b", "background-color"), "rgb(0, 255, 0)"); assert_eq!(css_of(s, "b", "--c"), "#ff0000");
    assert_eq!(css_of("<div style='display:none'><p id=a>x</div>", "a", "display"), "block");
}
#[test] fn hits_and_transforms() {
    page("<!doctype html><style>body{margin:0}</style><div id=a style='width:100px;height:100px'><b id=b style='display:block;height:50px;transform:translate(200px,0)'></b></div><div id=c style='position:absolute;top:0;left:0;width:30px;height:30px'></div>", |v| {
        let h = |x, y| top(v, x, y); assert_eq!(h(5.0, 5.0), id(v, "c")); assert_eq!(h(50.0, 60.0), id(v, "a")); assert_eq!(h(210.0, 10.0), id(v, "b")); assert_eq!(Provider.rects(v)[&id(v, "b")], [200.0, 0.0, 100.0, 50.0]);
    });
}
#[test] fn big_page_is_fast() {
    let mut h = String::from("<!doctype html><style>.r{display:flex}.r a{color:red;padding:2px}</style>"); for i in 0..1500 { h += &format!("<div class=r><a href=x>item {i}</a><p>Some words number {i} in a row</p></div>"); }
    page(&h, |v| { let t = std::time::Instant::now(); let l = build(v); println!("{} boxes in {:?}", l.boxes.len(), t.elapsed()); let l2 = std::time::Instant::now(); crate::layout::build(v); println!("warm {:?}", l2.elapsed()); });
}
#[test] fn deep_and_odd_input() {
    let t = std::time::Instant::now();
    let h = "<span style='display:inline-block'>a ".repeat(40) + &"</span>".repeat(40); page(&h, |v| assert!(build(v).boxes.len() > 40));
    let h = "<div>".repeat(3000) + "<p id=z>x"; page(&h, |v| assert!(!build(v).boxes.is_empty()));
    println!("deep {:?}", t.elapsed());
    for c in ["a{", "}}}a{color:red", "a{b:c;;:;}", "@media{", "@media (", "a{width:calc(", "a::before{content:\"\u{e9}", "a{color:rgb(1,2}", "*{background:url(}", "a{&&{x:y}}", "*{width:calc(1px/0);height:calc(-1px*infinity);margin:1e9px}", "*{font:0/0 x}", "*{font-size:1e30px}", "*{--a:var(--b);--b:var(--a);color:var(--a)}", "*{display:grid;grid-template-columns:repeat(auto-fill,0px)}", "*{grid-column:-99999/99999;display:grid}", "\\", "a{b:\\", "*{display:table-cell}", "*{display:table}", "*{display:inline-block;width:100%}", "*{position:absolute}", "*{float:left}", "*{display:contents}"] {
        page(&format!("<style>{c}</style><ul><li>a<b>c<table><tr><td>d</table></b><img width=5>\u{e9}</ul><input><select><option>x</select>"), |v| { build(v); top(v, 5.0, 5.0); });
    }
}
#[test] fn inline_around_block() {
    let r = rects("<a id=a href=x><span id=s><div style='height:30px;width:200px'>x</div></span></a><table><tr><td style='height:100px;padding:0'><td><b id=m>x</b></table>", &["a", "s", "m"]);
    assert_eq!(r[0], Some([0.0, 0.0, 200.0, 30.0])); assert_eq!(r[1], r[0]); assert!(r[2].unwrap()[1] > 60.0, "{:?}", r[2]);
}
#[test] fn grid_areas() {
    let r = rects("<div style='display:grid;width:300px;grid-template-columns:100px 1fr;grid-template-areas:\"h h\" \"s m\"'><p id=m style='grid-area:m;margin:0;height:9px'></p><p id=h style='grid-area:h;margin:0;height:5px'></p></div>", &["h", "m"]);
    assert_eq!(r, [Some([0.0, 0.0, 300.0, 5.0]), Some([100.0, 5.0, 200.0, 9.0])]);
}
#[test] fn center_moves_the_table_not_its_text() {
    let r = rects("<center><table id=t width=500 style='border-spacing:0'><tr><td style='padding:0'><span id=s>x</span></table></center>", &["t", "s"]);
    assert_eq!(r[0].unwrap()[0], 250.0); assert_eq!(r[1].unwrap()[0], 250.0);
}
#[test] fn closed_popover_is_hidden() { assert_eq!(rects("<div popover id=a>x</div>", &["a"]), [None]); }
#[test] fn hidden_overflow_does_not_widen_the_page() {
    let w = |css: &str| page(&format!("<!doctype html><body style='margin:0;{css}'><div style='width:3000px;height:5px'></div>"), |v| build(v).width);
    assert_eq!(w("overflow-x:hidden"), 1000.0); assert_eq!(w(""), 3000.0);
}
#[test] fn a_box_that_scrolls_does_not_make_the_page_longer() {
    let h = |css: &str| page(&format!("<!doctype html><body style='margin:0;{css}'><div style='height:100px;overflow:auto'><p style='margin:0;height:9000px'></div>"), |v| build(v).height);
    assert_eq!(h(""), 800.0); assert_eq!(page("<!doctype html><body style='margin:0;overflow-y:scroll'><p style='margin:0;height:9000px'>", |v| build(v).height), 9000.0);
}
#[test] fn scroll_positions_move_boxes_and_hits() {
    let h = "<!doctype html><style>body{margin:0}</style><div id=f style='position:fixed;top:0;width:50px;height:20px'></div><div id=s style='height:100px;overflow:auto'><p id=a style='margin:0;height:300px'></p><p id=b style='margin:0;height:300px'></p></div><p id=c style='margin:0;height:3000px'></p>";
    page(h, |v| {
        let mut at = Scrolls::default(); let hit = |at: &Scrolls, x, y| Provider.hits(v, at, x, y, false)[0]; let [f, s, a, b, c] = ["f", "s", "a", "b", "c"].map(|i| id(v, i));
        assert_eq!([hit(&at, 90.0, 50.0), hit(&at, 90.0, 150.0), hit(&at, 5.0, 5.0)], [a, c, f]); assert_eq!(Provider.extent(v, s), [1000.0, 600.0]); assert_eq!(Provider.extent(v, v.doc.document_element()), [1000.0, 3100.0]);
        at.set(Some(s), 0.0, 290.0); assert_eq!([hit(&at, 90.0, 5.0), hit(&at, 90.0, 50.0)], [a, b]); assert_eq!(Provider.window_rects(v, &at, b), [[0.0, 10.0, 1000.0, 300.0]]);
        at.set(None, 0.0, 60.0); assert_eq!([hit(&at, 90.0, 5.0), hit(&at, 90.0, 50.0), hit(&at, 5.0, 5.0)], [b, c, f]); assert_eq!(Provider.window_rects(v, &at, f)[0][1], 0.0);
        at.set(Some(s), 0.0, 0.0); at.set(None, 0.0, 0.0); assert_eq!(at.id, 0); assert_eq!(hit(&at, 90.0, 50.0), a);
    });
}
#[test] fn mask_limits_the_background() {
    use crate::{images::{Images, decode}, paint::{PaintArea, paint}, png::build_scene};
    let svg = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='20'><rect width='10' height='20'/></svg>";
    let mut doc = parse_document("<!doctype html><style>body{margin:0}</style><div id=a>", true); let n = doc.descendants(DOC).find(|n| doc.attr(*n, "id") == Some("a")).unwrap();
    doc.set_attr(n, "style", &format!("width:20px;height:20px;background:red;-webkit-mask:url(\"{svg}\") no-repeat"));
    let v = PageView { doc: &mut doc, url: "https://example.com/".into(), viewport: Viewport { width: 100, height: 50, device_scale_factor: 1.0, mobile: false }, scroll: (0.0, 0.0), media: Default::default(), stylesheets: vec![] };
    let s = build_scene(&v, build(&v)); let mut im = Images::default(); im.insert(svg.into(), Arc::new(decode(&crate::images::data_url(svg).unwrap()).unwrap()));
    let p = paint(&s, &im, PaintArea { x: 0.0, y: 0.0, w: 100.0, h: 50.0, scale: 1.0, base: Some(Color::WHITE), backgrounds: true }).unwrap();
    let at = |x, y| { let c = p.pixel(x, y).unwrap(); [c.red(), c.green(), c.blue()] }; assert_eq!(at(13, 13), [255, 0, 0]); assert_eq!(at(24, 13), [255; 3]);
}
#[test] fn hidden_without_a_layout() {
    let h = "<!doctype html><style>.a{display:none}.b{visibility:hidden}.c{opacity:0}.on .a{display:block}</style><div class=a><p id=x1></div><div class=b><p id=x2></p><p id=y1 style='visibility:visible'></div><div class=c><p id=x3></div><div class=on><div class=a><p id=y2></div></div><p id=y3>";
    page(h, |v| { let l = |k: &[&str]| k.iter().map(|i| id(v, i)).collect::<Vec<_>>(); assert_eq!(Provider.hides(v, &l(&["x1", "x2", "x3"])), [true; 3]); assert_eq!(Provider.hides(v, &l(&["y1", "y2", "y3"])), [false; 3]); });
    // an element of a shadow tree is hidden with its host
    page("<x-a style='display:none'><template shadowrootmode=open><i></i></template></x-a><x-a><template shadowrootmode=open><i></i></template></x-a>", |v| {
        let l: Vec<_> = (0..v.doc.nodes.len() as NodeId).filter(|&n| v.doc.is_element(n) && v.doc.tag(n) == "i").collect(); assert_eq!(Provider.hides(v, &l), [true, false]); });
    page(&"<div>".repeat(30_000), |v| { let n = v.doc.nodes.len() as NodeId - 1; assert_eq!(Provider.hides(v, &[n, n]), [false; 2]); });
    assert_eq!(crate::provider::layouts(), 0);
}
#[test] fn margins_stay_in_the_root_element() {
    let r = rects("<div id=a style='height:1000px;margin:30px 0 50px'></div>", &["a"]); assert_eq!(r[0], Some([0.0, 30.0, 1000.0, 1000.0]));
    page("<!doctype html><div style='height:1000px'></div>", |v| assert_eq!(Provider.rects(v)[&v.doc.document_element()], [0.0, 0.0, 1000.0, 1016.0]));
}
#[test] fn boxes_of_texts_before_and_after() {
    let h = "<!doctype html><style>body{margin:0;font:16px/20px Arial}#a::before{content:'new';background:rgb(255,255,0);padding:0 5px;margin-right:7px}#b::after{content:'x';color:red}</style><p id=p><span id=a>one</span></p><p id=q><span id=b>two</span></p>";
    page(h, |v| {
        let t = build(v); let own: Vec<_> = t.boxes.iter().filter(|b| b.anonymous && !b.fragments.is_empty()).collect(); assert_eq!(own.len(), 1); // one with a colour of the text only needs none
        let (b, a) = (own[0], &t.boxes[t.by_node[&id(v, "a")]]); let x = |w: &str| t.boxes.iter().flat_map(|b| &b.text).find(|r| r.text.contains(w)).map(|r| (r.x, r.x + r.width)).unwrap();
        assert_eq!((b.style.background_color.r, b.rect[0], x("new").0), (255, 0.0, 5.0)); assert!((b.rect[2] - x("new").1 - 5.0).abs() < 0.1 && (x("one").0 - b.rect[2] - 7.0).abs() < 0.1); assert_eq!((a.rect[0], a.rect[0] + a.rect[2]), (0.0, x("one").1));
    });
}
#[test] fn inline_boxes_stand_in_each_other() {
    let h = "<!doctype html><style>body{margin:0;font:16px/20px Arial}</style><p id=p>by <span id=a>one <b id=b style='position:relative'>two <i id=c>three</i></b> four</span> five <img id=i width=9 height=9></p>";
    page(h, |v| {
        let t = build(v); let [p, a, b, c, i] = ["p", "a", "b", "c", "i"].map(|k| t.by_node[&id(v, k)]); let up = |k: usize| t.boxes.iter().position(|x| x.children.contains(&k)).unwrap();
        assert_eq!([up(c), up(b), up(up(a)), up(up(i))], [b, a, p, p]); assert_eq!(t.boxes[b].text.iter().map(|r| &*r.text).collect::<String>(), "two three");
        assert_eq!(crate::pdf::in_order(&t.boxes).iter().map(|r| &*r.text).collect::<String>().trim(), "by one two three four five");
        let r = t.boxes[c].rect; let l = Provider.hits(v, &Scrolls::default(), r[0] + 5.0, r[1] + 5.0, true); assert_eq!(l[..4], ["c", "b", "a", "p"].map(|k| id(v, k)));
    });
}
/// A layout of an older version of a page can never be asked for again: a page that changes all the time must not keep the last ones.
#[test] fn a_page_that_changes_keeps_one_layout() {
    let mut a = parse_document("<p id=a>one</p>", true); let mut b = parse_document("<p>other page</p>", true);
    fn look(d: &mut Document, w: u32) { let v = PageView { doc: d, url: "about:blank".into(), viewport: Viewport { width: w, height: 800, device_scale_factor: 1.0, mobile: false }, scroll: (0.0, 0.0), media: Default::default(), stylesheets: vec![] }; assert!(!Provider.rects(&v).is_empty()); }
    look(&mut b, 1000); for _ in 0..4 { a.version += 1; look(&mut a, 1000); } assert_eq!(crate::provider::layouts(), 2, "the last of each page");
    look(&mut a, 500); assert_eq!(crate::provider::layouts(), 3, "another width of the same version stays");
}
