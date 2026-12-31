//! Accepts clients, but lets only a limited number of connections wait without having sent a request, and not for long.
use axum::{extract::connect_info::Connected, serve::{IncomingStream, Listener}};
use std::{future::Future, io, pin::Pin, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering::Relaxed}}, task::{Context, Poll}, time::Duration};
use tokio::{io::{AsyncRead, AsyncWrite, ReadBuf}, sync::{OwnedSemaphorePermit, Semaphore}, time::Sleep};

/// Time a client has to send its first accepted request.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Door<L> { inner: L, places: Option<Arc<Semaphore>> }
impl<L> Door<L> {
    /// 0 = no limit
    pub fn new(inner: L, max: usize) -> Self { Self { inner, places: (max > 0).then(|| Arc::new(Semaphore::new(max.min(Semaphore::MAX_PERMITS)))) } }
}
/// Tells whether a connection has sent a request that passed the checks. Until then it takes up a place.
#[derive(Clone)]
pub struct Visit(Arc<(AtomicBool, Mutex<Option<OwnedSemaphorePermit>>)>);
impl Visit {
    pub fn arrived(&self) { if !self.0.0.swap(true, Relaxed) { self.0.1.lock().unwrap().take(); } }
}
pub struct Caller<T> { io: T, visit: Visit, end: Option<Pin<Box<Sleep>>> }

impl<L: Listener> Listener for Door<L> {
    type Io = Caller<L::Io>;
    type Addr = L::Addr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        // While all places are taken, new connections stay in the queue of the system.
        let place = match &self.places { Some(s) => s.clone().acquire_owned().await.ok(), None => None };
        let (io, addr) = self.inner.accept().await;
        (Caller { io, visit: Visit(Arc::new((AtomicBool::new(false), Mutex::new(place)))), end: Some(Box::pin(tokio::time::sleep(PATIENCE))) }, addr)
    }
    fn local_addr(&self) -> io::Result<Self::Addr> { self.inner.local_addr() }
}
impl<L: Listener> Connected<IncomingStream<'_, Door<L>>> for Visit {
    fn connect_info(s: IncomingStream<'_, Door<L>>) -> Self { s.io().visit.clone() }
}
impl<T: AsyncRead + Unpin> AsyncRead for Caller<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if let Some(t) = &mut self.end {
            if t.as_mut().poll(cx).is_ready() && !self.visit.0.0.load(Relaxed) { return Poll::Ready(Err(io::ErrorKind::TimedOut.into())) }
            if self.visit.0.0.load(Relaxed) { self.end = None }
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Caller<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> { Pin::new(&mut self.io).poll_write(cx, b) }
    fn poll_write_vectored(mut self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[io::IoSlice<'_>]) -> Poll<io::Result<usize>> { Pin::new(&mut self.io).poll_write_vectored(cx, b) }
    fn is_write_vectored(&self) -> bool { self.io.is_write_vectored() }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.io).poll_flush(cx) }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> { Pin::new(&mut self.io).poll_shutdown(cx) }
}
