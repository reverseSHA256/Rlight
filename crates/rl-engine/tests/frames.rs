//! Child frames inside the real engine, no network: srcdoc, data: and about:blank frames.
use rl_engine::*;
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frames_too_deep_are_named() {
    let mut html = String::from("<p>bottom</p>");
    for _ in 0..10 { html = format!("<p>x</p><iframe srcdoc=\"{}\"></iframe>", html.replace('&', "&amp;").replace('"', "&quot;")); }
    let (t, w) = page(&html).await.dump_with_warnings(DumpFormat::Text, DumpOptions::default()).await.unwrap();
    assert_eq!((t.matches("[Frame: ").count(), t.contains("bottom"), w.len()), (8, false, 1), "{t} {w:?}");
    assert_eq!((w[0].url.as_str(), w[0].reason.as_str()), ("about:srcdoc", "it is more than 8 frames deep"));
}
async fn page(html: &str) -> Page {
    let b = Browser::new(BrowserConfig { workers: 1, ..Default::default() }).unwrap();
    let p = b.new_page(PageOptions::default()).await.unwrap();
    p.goto("https://ex.com/a/", NavOptions { html: Some(html.into()), ..Default::default() }).await.unwrap(); p
}
async fn eval(html: &str, js: &str) -> Value { page(html).await.eval(&format!("(async()=>{{{js}}})()")).await.unwrap() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parser_inserted_srcdoc_runs_before_parent_load() {
    let v = eval(r#"<script>var log=[];addEventListener('load',()=>log.push('window'))</script><iframe id=k name=kid onload="log.push('frame')" srcdoc="<p id=v>1</p><script>v.textContent=2;parent.log.push('child');var q=7</script>"></iframe>"#,
        "const w=k.contentWindow,d=k.contentDocument;return [log,d.querySelector('#v').textContent,w.q,w===window,w.parent===window,w.top===window,parent===window,frames[0]===w,frames.length,w.frameElement===k,d.URL,d.baseURI,w.origin,document.querySelectorAll('#v').length]").await;
    assert_eq!(v, json!([["child", "frame", "window"], "2", 7, false, true, true, true, true, 1, true, "about:srcdoc", "https://ex.com/a/", "https://ex.com", 0]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn script_inserted_blank_frame_is_usable_at_once() {
    let v = eval("<body></body>", r#"const f=document.createElement('iframe');const before=f.contentWindow;const loaded=new Promise(r=>f.onload=()=>r(1));document.body.append(f);
        const d=f.contentDocument;d.body.innerHTML='<b>x</b>';const A=f.contentWindow.Array;await loaded;
        const out=[before,d.body.textContent,document.body.textContent,A!==Array,f.contentDocument===d,f.contentWindow.location.href];f.remove();return [...out,f.contentWindow,frames.length]"#).await;
    assert_eq!(v, json!([null, "x", "", true, true, "about:blank", null, 0]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_go_both_ways() {
    let v = eval("<body></body>", r#"const f=document.createElement('iframe');f.srcdoc="<script>onmessage=e=>e.source.postMessage({n:e.data.n+1,o:e.origin,p:e.source===parent},'*')</"+"script>";
        await new Promise(r=>{f.onload=r;document.body.append(f)});const got=new Promise(r=>onmessage=e=>r([e.data,e.origin,e.source===f.contentWindow]));f.contentWindow.postMessage({n:1},'*');return got"#).await;
    assert_eq!(v, json!([{"n": 2, "o": "https://ex.com", "p": true}, "https://ex.com", true]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_origin_is_blocked_but_can_send() {
    let v = eval("<body></body>", r#"const f=document.createElement('iframe');f.src="data:text/html,<script>onmessage=e=>{let r;try{r=parent.document.title}catch(x){r=x.name}e.source.postMessage([r,e.data],'*')}</"+"script>";
        await new Promise(r=>{f.onload=r;document.body.append(f)});const w=f.contentWindow;const got=new Promise(r=>onmessage=e=>r([e.data,e.origin,e.source===w]));w.postMessage('hi','*');
        let n;try{w.document}catch(x){n=x.name}return [f.contentDocument,n,w.parent===window,...await got]"#).await;
    assert_eq!(v, json!([null, "SecurityError", true, ["SecurityError", "hi"], "null", true]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nested_frames_stop_at_a_depth_limit() {
    let v = eval(r#"<iframe id=k srcdoc="<iframe id=n srcdoc='<i>deep</i>'></iframe>"></iframe>"#, "const n=k.contentDocument.querySelector('iframe');return [n.contentDocument.body.textContent,n.contentWindow.top===window,n.contentWindow.parent===k.contentWindow]").await;
    assert_eq!(v, json!(["deep", true, true]));
    let v = eval("<body></body>", r#"let d=document,n=0;while(n<50){const f=d.createElement('iframe');d.body.append(f);if(!f.contentDocument)break;d=f.contentDocument;n++}return n"#).await;
    assert!(v.as_u64().unwrap() >= 3 && v.as_u64().unwrap() < 20, "{v}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_and_sandboxed_frames_do_not_run() {
    let v = eval(r#"<script>var n=0,s=0</script><iframe id=k srcdoc="<script>setInterval(()=>parent.n++,4)</script>"></iframe><iframe sandbox="allow-same-origin" srcdoc="<script>parent.s=1</script>"></iframe>"#,
        "await new Promise(r=>setTimeout(r,60));k.remove();const a=n;await new Promise(r=>setTimeout(r,60));return [a>0,n===a,s]").await;
    assert_eq!(v, json!([true, true, 0]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dump_can_include_frames() {
    let p = page(r#"<p>one</p><iframe name=kid srcdoc="<h1>two</h1><iframe srcdoc='<i>three</i>'></iframe>"></iframe><p>four</p>"#).await;
    let t = p.dump(DumpFormat::Text, DumpOptions { with_frames: true, ..Default::default() }).await.unwrap();
    assert_eq!(t.lines().filter(|l| !l.is_empty() && !l.starts_with('[')).collect::<Vec<_>>(), ["one", "two", "three", "four"]);
    let h = p.dump(DumpFormat::Html, DumpOptions { with_frames: true, ..Default::default() }).await.unwrap();
    assert!(h.contains(r#"<div data-frame="about:srcdoc"><h1>two</h1>"#), "{h}");
    assert!(!p.dump(DumpFormat::Html, DumpOptions::default()).await.unwrap().contains("data-frame"));
    let (t, w) = p.dump_with_warnings(DumpFormat::Text, DumpOptions::default()).await.unwrap();
    assert_eq!((t.trim_end(), w), ("one\n\n[Frame: about:srcdoc]\n\ntwo\n\n[Frame: about:srcdoc]\n\nthree\n\n[End of frame]\n\n[End of frame]\n\nfour", vec![]));
    let f = p.frames().await.unwrap();
    assert_eq!(f.iter().map(|f| (f.id, f.parent, f.name.as_str())).collect::<Vec<_>>(), [(0, None, ""), (1, Some(0), "kid"), (2, Some(1), "")]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nodes_move_between_documents() {
    let v = eval(r#"<iframe id=k srcdoc="<div id=d><b>x</b><i>y</i></div>"></iframe>"#, r#"const w=k.contentWindow,o=w.document,d=o.getElementById('d');let n=0;d.addEventListener('click',()=>n++);
        const c=document.importNode(d,true);document.body.append(d);d.click();return [document.getElementById('d')===d,d.ownerDocument===document,o.getElementById('d'),n,c!==d,c.outerHTML===d.outerHTML,d.firstChild.localName,d.children.length]"#).await;
    assert_eq!(v, json!([true, true, null, 1, true, true, "b", 2]));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_numbers_tell_the_frame() {
    let p = page(r#"<b>main</b><iframe id=k srcdoc="<b>same</b>"></iframe><iframe id=o sandbox="allow-scripts" srcdoc="<b>other</b>"></iframe>"#).await;
    let f = p.frames().await.unwrap(); assert_eq!((f.len(), f[0].base), (3, 0)); assert!(f[1].base != f[2].base && f[1].base > 0xff_ffff && f[2].base > 0xff_ffff);
    assert_eq!(p.frames().await.unwrap()[1].base, f[1].base);
    for (f, text) in f.iter().zip(["main", "same", "other"]) {
        let n = f.base + p.with_frame_view(f.id, |v| v.doc.query(0, "b").unwrap().unwrap()).await.unwrap();
        assert_eq!(p.with_node(n, |v, n| v.doc.text_content(n)).await.unwrap(), text);
        let o = p.runtime(RuntimeCmd::ResolveNode { node: n, world: MAIN_WORLD }).await.unwrap(); let id = o["object"]["objectId"].as_str().unwrap().to_string(); assert_eq!(o["object"]["subtype"], "node", "{o}");
        let r = p.runtime(RuntimeCmd::CallFunctionOn { function: "function(){return this.textContent}".into(), this: Some(id.clone()), args: vec![], return_by_value: true, await_promise: false, world: MAIN_WORLD }).await.unwrap(); assert_eq!(r["result"]["value"], text);
        assert_eq!(p.runtime(RuntimeCmd::NodeForObject { object_id: id }).await.unwrap()["nodeId"], json!(n));
    }
    let n = f[1].base + 1; p.eval("k.remove()").await.unwrap();
    assert!(p.with_node(n, |_, _| ()).await.is_err()); assert!(p.click(Target::Node(n)).await.is_err());
    assert!(p.runtime(RuntimeCmd::ResolveNode { node: n, world: MAIN_WORLD }).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_node_dump_and_live_fields() {
    let p = page("<input value='outside'><iframe srcdoc=\"<section><input value='inside'><b>child</b></section>\"></iframe>").await;
    let child = p.frames().await.unwrap().into_iter().find(|f| f.parent.is_some()).unwrap();
    let (section, input) = p.with_frame_view(child.id, |v| (v.doc.find_tag("section"), v.doc.find_tag("input"))).await.unwrap();
    let node = child.base + section;
    assert_eq!(p.dump(DumpFormat::Text, DumpOptions { node: Some(node), ..Default::default() }).await.unwrap().trim(), "child");
    p.fill(Target::Node(child.base + input), "edited").await.unwrap();
    assert_eq!(p.live_for(node).await.unwrap().fields[&input].value, "edited");
    assert_eq!(p.eval("document.querySelector('input').value").await.unwrap(), "outside");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn isolated_globals_share_the_document() {
    let p = page("<p id=msg>original</p><script>window.answer = 7</script>").await;
    let eval = |world, js: &str| p.runtime(RuntimeCmd::Evaluate {
        expression: js.into(), return_by_value: true, await_promise: false, world,
    });
    let result = eval(1, "let old = typeof window.answer; window.answer = 42; document.querySelector('#msg').textContent = 'edited'; old").await.unwrap();
    assert_eq!(result["result"]["value"], "undefined", "{result}");
    assert_eq!(p.eval("[window.answer, document.querySelector('#msg').textContent]").await.unwrap(), json!([7, "edited"]));
    assert_eq!(eval(1, "window.answer").await.unwrap()["result"]["value"], 42);
    assert_eq!(eval(2, "typeof window.answer").await.unwrap()["result"]["value"], "undefined");
}
/// The SVG classes are made when a script first reads their name on window.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn classes_made_on_first_use_belong_to_their_window() {
    let v = eval(r#"<iframe id=k srcdoc="<svg><path id=p /></svg>"></iframe><svg><rect id=r /></svg>"#, r#"const w=k.contentWindow,C=w.SVGPathElement,p=w.document.querySelector('#p');
        const d=Object.getOwnPropertyDescriptor(window,'SVGRectElement');
        return [p instanceof C,p.constructor===C,C===w.SVGPathElement,C!==SVGPathElement,p instanceof SVGPathElement,Object.getPrototypeOf(C)===w.SVGGeometryElement,C instanceof w.Function,
            r.constructor===SVGRectElement,d.value===SVGRectElement,d.writable,d.enumerable,d.configurable,'get' in d,'SVGLineElement' in window,Object.keys(window).includes('SVGLineElement'),String(SVGLineElement)]"#).await;
    assert_eq!(v, json!([true, true, true, true, false, true, true, true, true, true, false, true, false, true, false, "function SVGLineElement() { [native code] }"]));
    let v = eval("<body></body>", r#"window.SVGUseElement=5;const a=SVGUseElement;delete window.SVGMaskElement;var u=document.createElementNS('http://www.w3.org/2000/svg','use');
        return [a,typeof SVGMaskElement,'SVGMaskElement' in window,u.constructor.name,String(u),u.width.baseVal.value]"#).await;
    assert_eq!(v, json!([5, "undefined", false, "SVGUseElement", "[object SVGUseElement]", 0]));
}
/// zone.js and others replace these functions; a class that is made later must not go through them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn classes_made_on_first_use_do_not_call_replaced_functions() {
    let v = eval("<body></body>", r#"let n=0;const real={};for(const k of ['defineProperty','defineProperties','getOwnPropertyDescriptor','getOwnPropertyDescriptors','setPrototypeOf']){real[k]=Object[k];Object[k]=()=>{n++;throw Error(k)}}
        const own=Reflect.ownKeys;Reflect.ownKeys=()=>{n++;return[]};let r;
        try{const i=document.createElement('input');i.value='a';const f=document.createElement('form');f.append(i);const o=new Option('t','v'),s=document.createElementNS('http://www.w3.org/2000/svg','svg');
            r=[i.value,f.elements.length,o.value,o instanceof HTMLOptionElement,document.createElement('table').insertRow().constructor.name,typeof s.getBBox,typeof HTMLVideoElement.prototype.play,document.createElement('a').relList.length]}catch(e){r=String(e)}
        Object.assign(Object,real);Reflect.ownKeys=own;return [n,r]"#).await;
    assert_eq!(v, json!([0, ["a", 1, "v", true, "HTMLTableRowElement", "function", "function", 0]]));
}
