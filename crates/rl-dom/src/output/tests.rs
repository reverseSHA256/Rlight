use super::*;
use html5ever::{LocalName, QualName, ns};

/// Tiny builder: `<tag a=b>text</tag>`, well-formed input only, so these tests don't depend on the parser.
fn page(html: &str) -> Document {
    let mut d = Document::new();
    let h = d.create_element("html"); d.append(DOC, h);
    let hd = d.create_element("head"); d.append(h, hd);
    let b = d.create_element("body"); d.append(h, b);
    let mut st = vec![b];
    let mut r = html;
    while !r.is_empty() {
        let top = *st.last().unwrap();
        if let Some(x) = r.strip_prefix("</") { let e = x.find('>').unwrap(); assert_eq!(d.tag(top), &x[..e]); st.pop(); r = &x[e + 1..]; }
        else if let Some(x) = r.strip_prefix('<') {
            let e = x.find('>').unwrap();
            let (inner, close) = match x[..e].strip_suffix('/') { Some(i) => (i, true), None => (&x[..e], false) };
            let n = inner.find(' ').unwrap_or(inner.len());
            let el = d.create_element_ns(QualName::new(None, ns!(html), LocalName::from(&inner[..n])), vec![]);
            let mut a = inner[n..].trim();
            while !a.is_empty() {
                let q = a.find('=').unwrap(); let k = &a[..q]; let v = &a[q + 2..]; let z = v.find('"').unwrap();
                d.set_attr(el, k, &v[..z]); a = v[z + 1..].trim_start();
            }
            d.append(if matches!(&inner[..n], "meta" | "title" | "base" | "link") { hd } else { top }, el);
            if !close { st.push(el) }
            r = &x[e + 1..];
        } else { let e = r.find('<').unwrap_or(r.len()); let t = d.create_text(&r[..e]); d.append(top, t); r = &r[e..]; }
    }
    d
}
fn md(h: &str) -> String { to_markdown(&page(h), DOC, Some(&Url::parse("https://x.org/a/b").unwrap())) }
fn tx(h: &str) -> String { to_text(&page(h), DOC) }

#[test] fn text_layout() {
    assert_eq!(tx("<title>T</title><div>a  <b>b</b>\n c</div><script>no</script><p>d</p><p>e<br/>f</p><div hidden=\"\">x</div><div style=\"color:red; display : none\">y</div>"), "a b c\n\nd\n\ne\nf");
    assert_eq!(tx("<table><tr><td>1</td> <td><div>2</div></td><td></td></tr><tr><td>3</td></tr></table><pre>a\n  b\n</pre>z"), "1\t2\t\n3\na\n  b\nz");
    assert_eq!(tx("<table><tr><td>a</td></tr><tr><td></td><td>b</td></tr></table>"), "a\n\tb");
    assert_eq!(tx("<div>a</div><br/>b"), "a\n\nb");
}
#[test] fn markdown_blocks() {
    assert_eq!(md("<h1>Hi <em>you</em></h1><p>a <b> bold </b>b, <a href=\"/c d\">see  it</a>!</p><hr/><img src=\"i.png\" alt=\"x\"/>"), "# Hi *you*\n\na **bold** b, [see it](https://x.org/c%20d)!\n\n---\n\n![x](https://x.org/a/i.png)\n");
    assert_eq!(md("<ul><li>a<ul><li>b</li><li><p>c</p><p>d</p></li></ul></li><li></li><li>e</li></ul><ol start=\"9\"><li>x</li><li>y<pre>k\n\nl</pre></li></ol>"), "- a\n  - b\n  - c\n\n    d\n- e\n\n9. x\n10. y\n\n    ```\n    k\n\n    l\n    ```\n");
    assert_eq!(md("<p>t</p><blockquote><p>q</p><p>r</p><ul><li>s</li></ul></blockquote><p>u</p>"), "t\n\n> q\n>\n> r\n>\n> - s\n\nu\n");
    assert_eq!(md("<pre><code class=\"hl language-rust\">fn a() {\n    b``` }\n</code></pre>"), "````rust\nfn a() {\n    b``` }\n````\n");
    assert_eq!(md("<table><tr><th>A</th><th>B|C</th></tr><tr><td><p>1</p><p>2</p></td><td></td></tr><tr><td colspan=\"2\">z</td></tr></table>"), "| A | B\\|C |\n| --- | --- |\n| 1 2 |  |\n| z |  |\n");
    assert_eq!(md("<table><tr><td><table><tr><td>a</td><td>b</td></tr></table></td></tr></table>"), "| a | b |\n| --- | --- |\n");
}
#[test] fn markdown_spacer_rows() {
    assert_eq!(md("<p>p</p><table><tr><td></td><td></td></tr><tr><td>a</td><td>b</td></tr><tr><td> </td></tr><tr><td>c</td></tr></table>"), "p\n\n| a | b |\n| --- | --- |\n| c |  |\n");
}
#[test] fn markdown_inline() {
    assert_eq!(md("<p>1. a*b snake_case _x_ [y] <i></i><a href=\"/\"></a></p><p># n</p><p>- m</p><p>a<br/>b</p>"), "1\\. a\\*b snake_case \\_x\\_ \\[y\\]\n\n\\# n\n\n\\- m\n\na  \nb\n");
    assert_eq!(md("<b><p>a</p><p>b</p></b><strong><b>c</b></strong>"), "**a**\n\n**b**\n\n**c**\n");
    assert_eq!(md("<p><code>a`b</code> <a href=\"/z\"><h3>T</h3><div>u</div></a></p>"), "``a`b`` [T u](https://x.org/z)\n");
    assert_eq!(md("<ul><li><input type=\"checkbox\" checked=\"\"/> done</li></ul>"), "- [x] done\n");
}
#[test] fn data() {
    let d = page("<base href=\"/r/\"/><meta property=\"og:image\" content=\"1\"/><meta property=\"og:image\" content=\"2\"/><meta name=\"twitter:card\" content=\"s\"/><meta name=\"description\" content=\"d\"/><link rel=\"canonical\" href=\"c\"/>\
        <script type=\"application/ld+json\">{\"@type\":\"A\"}</script><div itemscope=\"\" itemtype=\"P\"><span itemprop=\"name\">N</span><div itemprop=\"addr\" itemscope=\"\"><i itemprop=\"zip\">9</i></div></div>\
        <a href=\"q\">x</a><a href=\"JavaScript:void(0)\">x</a><img src=\"a.png\" srcset=\"a.png 1x, b,c.png 2x\"/><div style=\"background:url('d.png')\"></div>");
    let b = Url::parse("https://x.org/").unwrap();
    let v = structured_data(&d, Some(&b));
    assert_eq!(v["openGraph"]["image"], serde_json::json!(["1", "2"])); assert_eq!(v["twitterCard"]["card"], "s"); assert_eq!(v["meta"]["description"], "d");
    assert_eq!(v["canonical"], "https://x.org/r/c"); assert_eq!(v["jsonLd"][0]["@type"], "A");
    assert_eq!(v["microdata"], serde_json::json!([{"type": "P", "properties": {"name": "N", "addr": {"properties": {"zip": "9"}}}}]));
    assert_eq!(links(&d, Some(&b)), ["https://x.org/r/q"]);
    let a: Vec<_> = assets(&d, Some(&b)).iter().map(|v| v["url"].as_str().unwrap().to_string()).collect();
    assert_eq!(a, ["https://x.org/r/a.png", "https://x.org/r/b,c.png", "https://x.org/r/d.png"]);
}
#[test] fn tree() {
    let d = page("<div><nav><ul><li><a href=\"/h\">Home <b>x</b></a></li></ul></nav><div><h2>Title</h2><p>Some <i>text</i></p><label for=\"q\">Query</label><input id=\"q\" value=\"v\"/><button disabled=\"\"><img alt=\"Go\"/></button><div onclick=\"f()\">Click</div></div></div>");
    let id = |t| d.find_tag(t);
    let click = d.descendants(DOC).find(|&n| d.attr(n, "onclick").is_some()).unwrap();
    assert_eq!(semantic_tree_text(&d), format!("document\n  navigation\n    list\n      listitem\n        link \"Home x\" [{}]\n  heading \"Title\" level=2\n  paragraph \"Some text\"\n  Query\n  textbox \"Query\" value=\"v\" [{}]\n  button \"Go\" disabled [{}]\n    image \"Go\"\n  generic \"Click\" [{click}]\n", id("a"), id("input"), id("button")));
    let v = semantic_tree(&d);
    assert_eq!(v["children"][0]["children"][0]["children"][0]["children"][0]["href"], "/h");
    let i = interactive_elements(&d);
    assert_eq!(i.iter().map(|e| (&*e.role, &*e.name)).collect::<Vec<_>>(), [("link", "Home x"), ("textbox", "Query"), ("button", "Go"), ("generic", "Click")]);
}
#[test] fn stripping() {
    let long = "This is a long sentence, with words that make up an article. ".repeat(6);
    let h = format!("<header><h1>Site</h1></header><nav><a href=\"/\">n</a></nav><div class=\"wrap\"><div class=\"sidebar\"><p>{long}</p></div><div><h1>Head</h1><p>{long}</p><p>{long}</p><p>{long}</p><div class=\"share-box\">tweet</div></div></div><footer>f</footer>");
    let mut d = page(&h);
    strip(&mut d, &["clutter".into()]);
    let t = to_text(&d, DOC);
    assert!(t.starts_with("Head\n\nThis"), "{t}"); assert_eq!(t.matches("article").count(), 18); assert!(!t.contains("tweet") && !t.contains("Site"));
    let mut d = page("<div>short <a href=\"/\">x</a></div><nav>n</nav>");
    strip(&mut d, &["clutter".into()]); assert_eq!(to_text(&d, DOC), "short x");
    let mut d = page("<style>a</style><script>b</script><p style=\"x\" onclick=\"y\">t<img src=\"q\"/></p><i hidden=\"\">h</i><footer>f</footer>");
    strip(&mut d, &["css".into(), "js".into(), "ui".into(), "invisible".into(), "shell".into()]);
    let b = d.find_tag("body"); assert_eq!(d.descendants(b).count(), 2); assert!(d.attrs(d.find_tag("p")).is_empty());
}
#[test] fn deep_and_shadow() {
    let mut d = page("<div></div>");
    let div = d.find_tag("div");
    let mut p = div;
    for i in 0..100_000 { let c = d.create_element(["ul", "li", "blockquote", "b", "span"][i % 5]); d.append(p, c); p = c; }
    let t = d.create_text("deep"); d.append(p, t);
    assert_eq!(to_text(&d, DOC), "deep");
    assert!(semantic_tree_text(&d).contains("deep"));
    strip(&mut d, &["clutter".into(), "shell".into()]);
    let mut d = page("<div>light</div><p>end</p>");
    let div = d.find_tag("div");
    let s = d.create(NodeData::ShadowRoot { host: div, open: true }); let t = d.create_text("dark "); d.append(s, t);
    if let NodeData::Element { shadow, .. } = &mut d.node_mut(div).data { *shadow = s }
    assert_eq!(to_text(&d, DOC), "dark light\n\nend");
}
/// Words are seen where their slot stands; without a slot, or in a slot that is filled, nobody sees them.
#[test] fn slots() {
    let d = crate::parse_document("<div>lost</div><x-a><b slot=t>two</b>one<u slot=no>lost</u><i>more</i><template shadowrootmode=open><p><slot></slot>.</p><slot name=t>lost</slot><slot name=t>again</slot><slot name=z>three</slot></template></x-a><x-b>lost<template shadowrootmode=open></template></x-b><p>end", true);
    let div = d.find_tag("div"); let mut d = d; d.detach(div);
    assert_eq!(to_text_with(&d, DOC, &Frames::default()), "onemore.\n\ntwoagainthree\n\nend");
    assert_eq!(to_markdown(&d, DOC, None), "one*more*.\n\n**two**againthree\n\nend\n");
    let t = semantic_tree_text(&d); assert!(t.contains("onemore") && !t.contains("lost"), "{t}");
    let u = d.find_tag("u"); assert_eq!(to_text_with(&d, u, &Frames::default()), "lost"); // asked for by itself
    let d = crate::parse_document("<button><x-a>Go<template shadowrootmode=open>[<slot></slot>]</template></x-a></button>", true);
    assert_eq!(names(&semantic_tree(&d)), ["document:", "button:[Go]"]);
    let mut d = crate::parse_document("<x-a><template shadowrootmode=open><details><summary>s</summary><p>shut</p></details></template></x-a>", true);
    strip(&mut d, &["invisible".into()]); assert_eq!(to_text_with(&d, DOC, &Frames::default()), "s");
}
/// The words that a picture shows, a line for each `<text>`; nothing of its title, its definitions and the space between its parts.
#[test] fn words_in_a_picture() {
    let d = crate::parse_document("<p>a<svg><title>no</title><desc>no</desc><defs><text>no</text></defs>no<g><text>Q1 <tspan>10%</tspan></text><text>Q2</text><text style='display:none'>no</text>no</g><foreignObject><b>f</b></foreignObject></svg>b<p>c", true);
    assert_eq!(to_text(&d, DOC), "a\nQ1 10%\nQ2\nfb\n\nc");
    assert_eq!(to_markdown(&d, DOC, None), "a\nQ1 10%\nQ2\n**f**b\n\nc\n");
    let t = semantic_tree_text(&d); assert!(["Q1 10%\n", "Q2\n"].iter().all(|w| t.contains(w)) && !t.contains("no"), "{t}");
    let d = crate::parse_document("<table><tr><td>1<td><svg><text>x</text><text>y</text></svg></table><a href=http://h/><svg><title>no</title></svg></a>", true);
    assert_eq!(to_markdown(&d, DOC, None), "| 1 | x y |\n| --- | --- |\n");
}
#[test] fn links_everywhere() {
    let d = crate::parse_document("<x-a>Slotted<template shadowrootmode=open><p><a href=s1>in</a><a href=s2><slot></slot></a></p></template><a href=light>l</a></x-a><map><area href=ar alt=Area></map><a href=pic><svg><title>no</title></svg></a><body><base href=/dir/>", true);
    let u = Url::parse("http://h/a/").unwrap();
    let l: Vec<String> = links_in(&d, DOC, Some(&u)).into_iter().map(|(u, t)| format!("{} {t}", u.strip_prefix("http://h/dir/").unwrap())).collect();
    assert_eq!(l, ["s1 in", "s2 Slottedl", "light l", "ar Area", "pic no"]);
    assert_eq!(links_in(&d, d.find_tag("map"), Some(&u)).len(), 1); assert_eq!(links_in(&d, d.find_tag("x-a"), Some(&u)).len(), 3);
}
/// A value stays in its column when a cell above reaches down into its row.
#[test] fn cells_over_rows() {
    let t = |rows: &str| to_markdown(&crate::parse_document(&format!("<table>{rows}</table>"), true), DOC, None).replace(" --- |", "-").replace("\n|-", "\n-");
    assert_eq!(t("<tr><th>A<th>B<th>C<tr><td rowspan=2>r<td>1<td>2<tr><td>3<td>4<tr><td>5<td>6<td>7"), "| A | B | C |\n---\n| r | 1 | 2 |\n|  | 3 | 4 |\n| 5 | 6 | 7 |\n");
    assert_eq!(t("<tr><td>1<td rowspan=3 colspan=2>x<td>2<tr><td>3<td>4<tr><td>5<tr><td>6<td>7<td>8<td>9"), "| 1 | x |  | 2 |\n----\n| 3 |  |  | 4 |\n| 5 |  |  |  |\n| 6 | 7 | 8 | 9 |\n");
    assert_eq!(t("<tbody><tr><td rowspan=0>a<td>b<tr><td>c<tbody><tr><td>d<td>e"), "| a | b |\n--\n|  | c |\n| d | e |\n"); // it ends with its part of the table
    assert_eq!(t("<tr><td rowspan=2>a<td rowspan=2>b<tr><tr><td>c<td>d"), "| a | b |\n--\n| c | d |\n");
    assert_eq!(t("<tr><td rowspan=2>a<tr><td>b"), "| a |  |\n--\n|  | b |\n"); // two columns, though no row has two cells
}
fn names(v: &serde_json::Value) -> Vec<String> {
    let mut o = vec![format!("{}:{}", v["role"].as_str().unwrap(), v["name"].as_str().unwrap_or(""))];
    for c in v["children"].as_array().into_iter().flatten() { o.extend(names(c)) }
    o
}
const BOX: &str = "<main><div><ul aria-label=\"L\"><li>a</li><li><a href=\"/x\">b</a></li></ul><h2>T</h2><p>c <b>d</b></p></div></main>";
#[test] fn tree_without_containers() {
    let d = page(BOX);
    let v = semantic_tree_of(&d, &TreeOptions { containers: Containers::Named, ..Default::default() });
    assert_eq!(names(&v), ["document:", "list:L", "text:a", "link:b", "heading:T", "text:c d"]);
}
#[test] fn tree_with_every_container() {
    let d = page(BOX);
    let v = semantic_tree_of(&d, &TreeOptions { containers: Containers::All, ..Default::default() });
    assert_eq!(names(&v), ["document:", "generic:", "generic:", "main:", "generic:", "list:L", "listitem:", "text:a", "listitem:", "link:b", "heading:T", "paragraph:", "text:c d"]);
}
#[test] fn tree_of_things_to_use() {
    let d = page(BOX);
    let v = semantic_tree_of(&d, &TreeOptions { only_interactive: true, ..Default::default() });
    assert_eq!(names(&v), ["document:", "link:b", "heading:T"]);
}
#[test] fn tree_depth_is_dom_depth() {
    let d = page(BOX);
    let at = |root, max| names(&semantic_tree_of(&d, &TreeOptions { root, max_depth: Some(max), containers: Containers::Named, ..Default::default() }));
    assert_eq!(at(DOC, 4), ["document:"]);
    assert_eq!(at(DOC, 5), ["document:", "list:L", "heading:T"]);
    assert_eq!(at(d.find_tag("ul"), 1), ["list:L"]);
    assert_eq!(at(d.find_tag("ul"), 2), ["list:L", "text:a", "link:b"]);
}
#[test] fn tree_of_one_node() {
    let d = page(BOX);
    let of = |n| names(&semantic_tree_of(&d, &TreeOptions { root: n, ..Default::default() }));
    assert_eq!(of(d.find_tag("p")), ["paragraph:", "text:c d"]);
    assert_eq!(of(d.find_tag("div"))[..2], ["generic:", "list:L"]);
    assert_eq!(of(d.node(d.find_tag("h2")).first), ["text:T"]);
}
#[test] fn listeners_make_elements_interactive() {
    let long = "word ".repeat(80);
    let d = page(&format!("<div>go</div><p>{long}<i>x</i></p><input type=\"password\" value=\"a\"/><input value=\"old\"/>"));
    let (div, p, body) = (d.find_tag("div"), d.find_tag("p"), d.find_tag("body"));
    let i: Vec<_> = d.descendants(DOC).filter(|&n| d.tag(n) == "input").collect();
    let mut live = Live::default();
    for n in [div, p, body] { live.listeners.insert(n, vec!["click".into()]); }
    live.fields.insert(i[1], LiveField { value: "new".into(), shown: "new".into(), checked: None });
    let l = interactive_elements_in(&d, DOC, Some(&live));
    assert_eq!(l.iter().map(|e| (e.id, &*e.name, e.kind)).collect::<Vec<_>>(), [(div, "go", "listener"), (p, "", "listener"), (i[0], "", "native"), (i[1], "", "native")]);
    assert_eq!(l[0].listeners, ["click"]);
    let v = semantic_tree_of(&d, &TreeOptions { live: Some(&live), ..Default::default() });
    assert_eq!((&v["children"][0]["interactive"], &v["children"][1]["children"][0]["role"], &v["children"][3]["value"]), (&true.into(), &"text".into(), &"new".into()));
}
#[test] fn kinds_of_interactive_elements() {
    let d = page("<a href=\"/\">a</a><div role=\"button\">b</div><div contenteditable=\"\">c</div><div tabindex=\"0\">d</div><div onkeydown=\"x\" tabindex=\"0\">e</div><div tabindex=\"-1\">f</div>");
    let l = interactive_elements(&d);
    assert_eq!(l.iter().map(|e| (&*e.name, e.kind)).collect::<Vec<_>>(), [("a", "native"), ("b", "aria"), ("c", "contenteditable"), ("d", "focusable"), ("e", "listener")]);
    assert_eq!(l[4].listeners, ["keydown"]);
}
#[test] fn strip_and_data_of_one_node() {
    let mut d = page("<nav>n</nav><div><nav>m</nav><script type=\"application/ld+json\">1</script><i itemscope=\"\"><b itemprop=\"k\">v</b></i><dialog open=\"\">q</dialog></div><i itemscope=\"\"></i>");
    let div = d.find_tag("div");
    let v = structured_data_in(&d, div, None);
    assert_eq!((v["jsonLd"].as_array().unwrap().len(), v["microdata"].as_array().unwrap().len()), (1, 1));
    strip_in(&mut d, div, &["shell".into(), "js".into()]);
    assert_eq!(to_text(&d, DOC).split_whitespace().collect::<String>(), "nv");
}
#[test] fn labels_keep_plain_elements_in_the_tree() {
    let d = page("<div aria-label=\"Basket\"><div title=\"\">3 <span title=\"t\">items</span></div></div>");
    let of = |containers| names(&semantic_tree_of(&d, &TreeOptions { containers, ..Default::default() }));
    assert_eq!(of(Containers::Named), ["document:", "generic:Basket", "text:3", "generic:t", "text:items"]);
    assert_eq!(of(Containers::Meaning), ["document:", "text:3 items"]);
}
#[test] fn strip_cleans_the_top_node_too() {
    let mut d = page("<p style=\"x\" onclick=\"y\">a</p><b style=\"z\">b</b>");
    let p = d.find_tag("p");
    strip_in(&mut d, p, &["css".into(), "js".into()]);
    assert_eq!((d.attrs(p).len(), d.attrs(d.find_tag("b")).len()), (0, 1));
}

#[test] fn visible_children_of_hidden_parents() {
    let h = "<div style=\"visibility:hidden\">SECRET <a href=\"/s\">SECRET</a><span style=\"visibility: visible\">seen <b>bold</b></span><h2>SECRET</h2><p style=\"display:none\"><i style=\"visibility:visible\">SECRET</i></p></div><p>end</p>";
    assert_eq!(tx(h), "seen bold\n\nend");
    assert_eq!(md(h), "seen **bold**\n\nend\n");
    assert!(!semantic_tree_text(&page(h)).contains("SECRET") && semantic_tree_text(&page(h)).contains("seen"));
    let b = "<nav style=\"visibility:hidden\"><button>SECRET</button><button style=\"visibility:visible\">go</button></nav>";
    assert_eq!(interactive_elements(&page(b)).iter().map(|e| e.name.clone()).collect::<Vec<_>>(), ["go"]);
    for m in ["invisible", "clutter"] { let mut d = page(h); strip(&mut d, &[m.into()]); let o = d.outer_html(d.document_element()); assert!(o.contains("seen") && !o.contains("SECRET"), "{m}: {o}"); }
    // nothing visible inside: no copy, and the whole part stays out
    let n = page("<div style=\"visibility:hidden\">SECRET<p>SECRET</p></div>x");
    assert!(visible(&n, DOC, None, true).is_none()); assert_eq!(to_text(&n, DOC), "x");
    assert_eq!(md("<table><tr><th>a</th><th>b</th><th>c</th></tr><tr><td>1</td><td style=\"visibility:hidden\">SECRET</td><td>3</td></tr></table>"), "| a | b | c |\n| --- | --- | --- |\n| 1 |  | 3 |\n");
}
#[test] fn code_without_its_hidden_parts() {
    assert_eq!(md("<pre>one <b style=\"visibility:hidden\">SECRET</b><i style=\"display:none\">SECRET<u>SECRET</u></i>two<i hidden=\"\">SECRET</i></pre><p>x <code>a<b hidden=\"\">SECRET</b>b</code></p>"), "```\none two\n```\n\nx `ab`\n");
}
#[test] fn style_sheets_overrule_the_style_attribute() {
    let d = page("<div style=\"visibility:hidden\">one</div><div style=\"display:none\">two</div><div style=\"visibility:hidden\">SECRET<p>three</p></div>");
    let look = |n| Some(Shown { gone: false, hidden: d.tag(n) != "p" && d.text_content(n).contains("SECRET") });
    assert_eq!(to_text(&visible(&d, DOC, Some(&look), false).unwrap(), DOC), "one\ntwo\n\nthree");
    for (css, want) in [("p{visibility:visible}", true), (".a{display:block !important;x:y}", true), (".a{display:block} b{color:red!important}", false), (".a{display:none!important}", false)] { assert_eq!(overruled(&d, [css].into_iter()), want, "{css}") }
    assert!(!overruled(&page("<p>x</p>"), ["p{visibility:visible}"].into_iter()));
}
#[test] fn hidden_parts_of_any_depth() {
    let mut d = Document::new(); let mut p = d.create_element("html"); d.append(DOC, p);
    for i in 0..60_000 { let e = d.create_element("div"); if i % 2 == 0 { d.set_attr(e, "style", "visibility:hidden") } d.append(p, e); p = e; }
    let e = d.create_element("b"); d.set_attr(e, "style", "visibility:visible"); d.append(p, e); let t = d.create_text("deep"); d.append(e, t);
    assert_eq!(to_text(&d, DOC), "deep");
}
