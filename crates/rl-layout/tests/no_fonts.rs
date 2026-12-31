//! What a style sheet hides is known without any font. Loading those of the system takes longer than reading a small page.
//! A file of its own, because the fonts are shared by the whole process.
use rl_dom::{DOC, parse_document};
use rl_engine::{LayoutProvider, PageView, Viewport};
use rl_layout::{Provider, text::fonts_loaded};
use std::sync::Arc;

#[test] fn hiding_loads_no_fonts() {
    let mut doc = parse_document("<style>.h{visibility:hidden} .n{display:none} p{line-height:normal;height:2lh}</style><p class=h id=a>x</p><p class=n id=b>y</p><p id=c>z</p>", true);
    let id = |i: &str| doc.descendants(DOC).find(|n| doc.attr(*n, "id") == Some(i)).unwrap(); let l = [id("a"), id("b"), id("c")];
    let css = doc.descendants(DOC).find(|n| doc.tag(*n) == "style").unwrap(); let sheets = vec![(css, Arc::from(doc.text_content(css).as_str()))];
    let v = PageView { doc: &mut doc, url: "about:blank".into(), viewport: Viewport { width: 1000, height: 800, device_scale_factor: 1.0, mobile: false }, scroll: (0.0, 0.0), media: Default::default(), stylesheets: sheets };
    assert_eq!(Provider.hides(&v, &l), [true, true, false]);
    let veil = Provider.veil(&v, false).unwrap(); let look = |n| { let s = (veil.look)(n).unwrap(); (s.gone, s.hidden) };
    assert_eq!([look(l[0]), look(l[1]), look(l[2])], [(false, true), (true, false), (false, false)]);
    assert!(!fonts_loaded(), "nobody asked for a size");
    assert!(Provider.rects(&v)[&l[2]][3] > 20.0); assert!(fonts_loaded(), "a layout needs them");
}
