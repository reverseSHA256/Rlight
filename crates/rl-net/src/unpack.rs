//! Unpacks the bodies of answers. Done here and not inside reqwest, which knows only one packing, under its exact name.
use async_compression::tokio::bufread::{DeflateDecoder, ZlibDecoder};
use bytes::Bytes;
use futures::{Stream, StreamExt, TryStreamExt};
use std::{convert::Infallible, io, pin::Pin};
use tokio::io::AsyncRead;
use tokio_util::io::{ReaderStream, StreamReader};
use tower::{Layer, Service};

/// More packings than this on one answer are an attack, not a page.
const MOST: usize = 8;

/// The packings in the order they were put on. None: nothing to do, or one that nobody asked for; the body is given as it came.
fn packings(h: &http::HeaderMap) -> Option<Vec<&'static str>> {
    let mut l = vec![];
    for v in h.get_all("content-encoding") {
        for t in v.to_str().ok()?.split(',') {
            l.push(match t.trim().to_ascii_lowercase().as_str() { "gzip" | "x-gzip" => "gzip", "deflate" => "deflate", "br" => "br", "zstd" => "zstd", "identity" | "" => continue, _ => return None });
        }
    }
    (!l.is_empty()).then_some(l)
}

pub(crate) async fn unpack(r: reqwest::Response) -> Result<reqwest::Response, String> {
    let Some(l) = packings(r.headers()) else { return Ok(r) };
    if l.len() > MOST { return Err(format!("the answer is packed {} times", l.len())) }
    let mut r: http::Response<reqwest::Body> = r.into();
    r.headers_mut().remove("content-encoding"); r.headers_mut().remove("content-length");
    for how in l.into_iter().rev() {
        if how == "deflate" { r = r.map(|b| reqwest::Body::wrap_stream(inflate(b))); continue }
        r.headers_mut().insert("content-encoding", http::HeaderValue::from_static(how));
        let mut r1 = Some(r);
        let mut s = tower_http::decompression::DecompressionLayer::new().layer(tower::service_fn(move |_: http::Request<()>| std::future::ready(Ok::<_, Infallible>(r1.take().unwrap()))));
        let Ok(x) = s.call(http::Request::new(())).await;
        r = x.map(reqwest::Body::wrap);
    }
    Ok(r.into())
}

/// "deflate" is zlib by the standard, but some servers send it without the zlib header, and browsers read both.
fn inflate(b: reqwest::Body) -> impl Stream<Item = io::Result<Bytes>> + Send {
    futures::stream::once(async move {
        let mut b = http_body_util::BodyDataStream::new(b).map_err(io::Error::other).boxed();
        let mut head = vec![];
        while head.len() < 2 { match b.next().await { Some(c) => head.extend_from_slice(&c?), None => break } }
        if head.is_empty() { return Ok(futures::stream::empty().boxed()) }
        let zlib = head.len() > 1 && head[0] & 15 == 8 && (head[0] as u16 * 256 + head[1] as u16) % 31 == 0;
        let all = StreamReader::new(futures::stream::iter([Ok(Bytes::from(head))]).chain(b));
        let r: Pin<Box<dyn AsyncRead + Send>> = if zlib { Box::pin(ZlibDecoder::new(all)) } else { Box::pin(DeflateDecoder::new(all)) };
        Ok::<_, io::Error>(ReaderStream::with_capacity(r, 16 << 10).boxed())
    }).try_flatten()
}
