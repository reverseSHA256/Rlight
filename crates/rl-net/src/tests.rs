use super::*;
fn u(s: &str) -> Url { Url::parse(s).unwrap() }

#[test]
fn a_partitioned_cookie_needs_secure() {
    let (j, u) = (CookieJar::default(), Url::parse("https://a.example/").unwrap());
    j.set_from_header(&u, "bad=1; Path=/; Banana; Partitioned"); assert_eq!(j.cookies_for(&u, true), "");
    j.set_from_header(&u, "good=1; Path=/; Banana; Partitioned; Secure"); assert_eq!(j.cookies_for(&u, true), "good=1");
}
#[test]
fn ssrf_literals_and_cidrs() {
    let c = NetClient::new(NetConfig { block_cidrs: vec!["8.8.8.0/24".into(), "-10.1.0.0/16".into()], ..Default::default() }).unwrap();
    let ok = |s: &str| c.check_url(&u(s), ResourceKind::Fetch, None).is_ok();
    for s in ["http://127.0.0.1/", "http://2130706433/", "http://0x7f.1/", "http://[::1]/", "http://[::ffff:127.0.0.1]/", "http://[::ffff:a00:1]/", "http://10.0.0.1/", "http://192.168.1.1/",
        "http://169.254.169.254/latest", "http://100.64.0.1/", "http://[fd00::1]/", "http://[fe80::1]/", "http://0.0.0.0/", "http://[::]/", "http://[64:ff9b::7f00:1]/", "http://localhost/", "http://a.localhost./", "http://8.8.8.8/", "file:///etc/passwd", "ftp://a.com/"] {
        assert!(!ok(s), "{s} must be blocked");
    }
    for s in ["http://1.1.1.1/", "http://10.1.2.3/", "https://example.com/", "http://[2606:4700::1111]/"] { assert!(ok(s), "{s} must pass") }
    let c = NetClient::new(NetConfig { allow_private_network: true, block_cidrs: vec!["127.0.0.2".into()], ..Default::default() }).unwrap();
    assert!(c.check_url(&u("http://127.0.0.1/"), ResourceKind::Fetch, None).is_ok() && c.check_url(&u("http://127.0.0.2/"), ResourceKind::Fetch, None).is_err());
}

#[test]
fn a_page_can_override_the_skipped_types() {
    let c = NetClient::new(NetConfig { options: NetOptions { skip: vec![ResourceKind::Image], ..Default::default() }, ..Default::default() }).unwrap();
    let mut o = Overrides::default();
    assert!(c.skips(ResourceKind::Image, Some(&o)) && !c.skips(ResourceKind::Script, Some(&o)));
    o.set_load(ResourceKind::Image, true);
    o.set_load(ResourceKind::Script, true);
    o.set_load(ResourceKind::Script, false);
    assert!(!c.skips(ResourceKind::Image, Some(&o)) && c.skips(ResourceKind::Script, Some(&o)) && c.skips(ResourceKind::Image, None));
}

#[test]
fn cookies() {
    let j = CookieJar::new();
    let a = u("https://www.example.com/dir/page");
    j.set_from_header(&a, "host=1; HttpOnly");
    j.set_from_header(&a, "dom=2; Domain=example.com; Path=/; SameSite=None; Secure");
    j.set_from_header(&a, "bad=3; Domain=other.com");
    j.set_from_header(&a, "tld=3; Domain=com");
    j.set_from_header(&a, "old=3; Expires=Wed, 21 Oct 2015 07:28:00 GMT");
    j.set_from_header(&a, "strict=4; Path=/; SameSite=Strict; Expires=Fri, 21-Oct-2089 07:28:00 GMT");
    assert_eq!(j.cookies_for(&a, true), "host=1; dom=2; strict=4");
    assert_eq!(j.cookies_for(&a, false), "dom=2; strict=4");
    assert_eq!(j.cookies_for(&u("https://api.example.com/"), true), "dom=2");
    assert_eq!(j.cookies_for(&u("http://www.example.com/dirx"), true), "strict=4");
    assert_eq!(j.header_for(&a, true, SiteContext::CrossSite), "dom=2");
    assert_eq!(j.header_for(&a, true, SiteContext::CrossSiteNavigation), "host=1; dom=2");
    j.set_from_script(&a, "host=9");
    assert!(j.cookies_for(&a, true).contains("host=1"));
    j.set_from_header(&a, "dom=; Domain=example.com; Path=/; Max-Age=0");
    assert_eq!(j.all().len(), 2);
    let j2: Vec<Cookie> = serde_json::from_str(&serde_json::to_string(&j.all()).unwrap()).unwrap();
    assert_eq!(j2, j.all());
    j.delete("host", Some("www.example.com"), None);
    assert_eq!(j.cookies_for(&a, true), "strict=4");
    assert_eq!((site_of("a.b.example.co.uk"), site_of("x.y.github.io"), site_of("example.com")), ("example.co.uk", "y.github.io", "example.com"));
    assert_eq!(date::parse("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784111777.0));
}

#[test]
fn passwords_of_addresses_are_hidden() {
    for (a, b) in [("http://u:pw@h/a: http://u:p%40@h:1?x=1:2@3 end", "http://u:***@h/a: http://u:***@h:1?x=1:2@3 end"), ("socks5://:a@b@h", "socks5://:***@h"), ("\"http://u:é@h\"", "\"http://u:***@h\""),
        ("http://u@h/", "http://u@h/"), ("http://h:80/a:b@c", "http://h:80/a:b@c"), ("http://u:@h", "http://u:@h"), ("mail me: a:b@c", "mail me: a:b@c"), ("://", "://")] { assert_eq!(hide_passwords(a), b) }
    assert_eq!(NetError::Blocked("no: http://u:pw@h/".into()).to_string(), "net::ERR_BLOCKED_BY_CLIENT (no: http://u:***@h/)");
}

#[test]
fn charset_and_data_urls() {
    let h = |s: &str| vec![("content-type".to_string(), s.to_string())];
    assert_eq!(decoder_for(&h("text/html; charset=\"Shift_JIS\""), b"").name(), "Shift_JIS");
    assert_eq!(decoder_for(&h("text/html"), b"<!-- <meta charset=koi8-r> --><META charset='euc-kr'>").name(), "EUC-KR");
    assert_eq!(decoder_for(&[], b"<meta http-equiv=Content-Type content='text/html; charset=windows-1251'>").name(), "windows-1251");
    assert_eq!(decoder_for(&h("text/html; charset=koi8-r"), b"\xef\xbb\xbfx").name(), "UTF-8");
    assert_eq!(decoder_for(&[], b"caf\xe9 x").name(), "windows-1252");
    assert_eq!(decoder_for(&[], "caf\u{e9}".as_bytes()).name(), "UTF-8");
    assert_eq!(parse_data_url("data:text/html;base64,aGk%3D").unwrap(), ("text/html".into(), b"hi".to_vec()));
    assert_eq!(parse_data_url("data:,a%20b").unwrap(), ("text/plain;charset=US-ASCII".into(), b"a b".to_vec()));
}

#[test]
fn streamed_body_has_a_limit() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let mut body = match listener {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                // Socket-restricted builds still exercise the real reqwest chunk
                // reader and size limit with an unknown-length HTTP response.
                let chunks = futures::stream::iter((0..64).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b'x'; 65536]))));
                let reply = tokio_tungstenite::tungstenite::http::Response::new(reqwest::Body::wrap_stream(chunks));
                BodyStream(Body::Net { resp: reply.into(), pause: Duration::from_secs(5), tee: None, end: None,
                    left: MAX_BODY, max: MAX_BODY, _permits: (None, None) })
            }
            result => {
                let l = result.unwrap();
                let url = u(&format!("http://{}/", l.local_addr().unwrap()));
                tokio::spawn(async move {
                    let (mut s, _) = l.accept().await.unwrap();
                    let _ = s.read(&mut [0; 4096]).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n").await;
                    for _ in 0..64 { if s.write_all(&[b'x'; 65536]).await.is_err() { break } }
                });
                let c = NetClient::new(NetConfig { allow_private_network: true, ..Default::default() }).unwrap();
                c.fetch(Request::get(url)).await.unwrap().body
            }
        };
        let mut n = 0;
        let e = loop { match body.chunk().await { Ok(Some(b)) => n += b.len(), Ok(None) => break None, Err(e) => break Some(e) } };
        assert!(matches!(e, Some(NetError::TooLarge(_))) && n > 0 && n <= MAX_BODY, "{n} bytes, {e:?}");
    });
}
