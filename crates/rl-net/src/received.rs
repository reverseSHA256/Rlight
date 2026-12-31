//! Counts what comes in, as it is on the wire, before unpack.rs. Used only when `NetOptions::received` is set.
use http_body_util::BodyExt;
use std::{sync::{Arc, atomic::{AtomicU64, Ordering}}};

pub(crate) fn count(r: reqwest::Response, n: Arc<AtomicU64>) -> reqwest::Response {
    let r: http::Response<reqwest::Body> = r.into();
    // The status line and the headers, as HTTP/1.1 writes them.
    n.fetch_add(17 + r.headers().iter().map(|(k, v)| k.as_str().len() as u64 + v.len() as u64 + 4).sum::<u64>(), Ordering::Relaxed);
    r.map(|b| reqwest::Body::wrap(b.map_frame(move |f| { if let Some(d) = f.data_ref() { n.fetch_add(d.len() as u64, Ordering::Relaxed); } f }))).into()
}
