//! The queue of page events: every reader gets every event sent after it subscribed.
//!
//! Works like tokio's broadcast channel and uses its errors, but takes memory only for events that some reader has not
//! read yet. The tokio one fills all its places at the start, about 180 KB for each page.
use std::{collections::VecDeque, sync::{Arc, Mutex, MutexGuard}};
use tokio::sync::{Notify, broadcast::error::{RecvError, SendError, TryRecvError}};

/// `first` is the number of the oldest event in `queue`; each event is kept with the number of readers still to come.
struct State<T> { queue: VecDeque<(T, usize)>, first: u64, readers: usize, senders: usize }
struct Shared<T> { state: Mutex<State<T>>, most: usize, news: Notify }
impl<T> Shared<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }
}
impl<T> State<T> {
    fn end(&self) -> u64 { self.first + self.queue.len() as u64 }
    fn forget_read(&mut self) {
        while self.queue.front().is_some_and(|e| e.1 == 0) { self.queue.pop_front(); self.first += 1; }
        if self.queue.is_empty() && self.queue.capacity() > 64 { self.queue = VecDeque::new(); }
    }
}

pub struct Sender<T>(Arc<Shared<T>>);
pub struct Receiver<T> { shared: Arc<Shared<T>>, next: u64 }

/// A reader that is more than `most` events behind loses the oldest ones and is told how many.
pub fn channel<T: Clone>(most: usize) -> Sender<T> {
    Sender(Arc::new(Shared { state: Mutex::new(State { queue: VecDeque::new(), first: 0, readers: 0, senders: 1 }), most, news: Notify::new() }))
}

impl<T: Clone> Sender<T> {
    /// Fails when nobody listens.
    pub fn send(&self, event: T) -> Result<usize, SendError<T>> {
        let mut old = None;
        let mut s = self.0.lock();
        let n = s.readers;
        if n == 0 { return Err(SendError(event)) }
        if s.queue.len() == self.0.most { old = s.queue.pop_front(); s.first += 1; }
        s.queue.push_back((event, n));
        drop(s); drop(old);
        self.0.news.notify_waiters();
        Ok(n)
    }
    pub fn subscribe(&self) -> Receiver<T> { let mut s = self.0.lock(); s.readers += 1; Receiver { shared: self.0.clone(), next: s.end() } }
    /// Number of the next event, to compare with `Receiver::position`
    pub fn position(&self) -> u64 { self.0.lock().end() }
    pub fn receiver_count(&self) -> usize { self.0.lock().readers }
}
impl<T> Clone for Sender<T> { fn clone(&self) -> Self { self.0.lock().senders += 1; Sender(self.0.clone()) } }
impl<T> Drop for Sender<T> {
    fn drop(&mut self) { let last = { let mut s = self.0.lock(); s.senders -= 1; s.senders == 0 }; if last { self.0.news.notify_waiters() } }
}

impl<T: Clone> Receiver<T> {
    /// Every event before this number was read or lost.
    pub fn position(&self) -> u64 { self.next }
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        let mut s = self.shared.lock();
        if self.next < s.first { let lost = s.first - self.next; self.next = s.first; return Err(TryRecvError::Lagged(lost)) }
        let at = (self.next - s.first) as usize;
        let Some(e) = s.queue.get_mut(at) else { return Err(if s.senders == 0 { TryRecvError::Closed } else { TryRecvError::Empty }) };
        e.1 -= 1; let event = e.0.clone();
        self.next += 1; s.forget_read();
        Ok(event)
    }
    /// Loses nothing when it is dropped before it is ready.
    pub async fn recv(&mut self) -> Result<T, RecvError> {
        let shared = self.shared.clone();
        loop {
            let news = shared.news.notified(); tokio::pin!(news); news.as_mut().enable();
            match self.try_recv() {
                Ok(e) => return Ok(e),
                Err(TryRecvError::Lagged(n)) => return Err(RecvError::Lagged(n)),
                Err(TryRecvError::Closed) => return Err(RecvError::Closed),
                Err(TryRecvError::Empty) => news.await,
            }
        }
    }
}
impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut s = self.shared.lock(); s.readers -= 1;
        let at = self.next.saturating_sub(s.first) as usize;
        for e in s.queue.iter_mut().skip(at) { e.1 -= 1 }
        s.forget_read();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn each_reader_gets_what_came_after_it_and_read_events_are_freed() {
        let tx = channel(8); assert!(tx.send(0).is_err());
        let mut a = tx.subscribe(); assert_eq!(tx.send(1).unwrap(), 1);
        let mut b = tx.subscribe(); assert_eq!(tx.send(2).unwrap(), 2); assert_eq!(tx.receiver_count(), 2);
        assert_eq!((a.try_recv(), a.try_recv(), a.try_recv()), (Ok(1), Ok(2), Err(TryRecvError::Empty)));
        assert_eq!(tx.0.lock().queue.len(), 1);
        assert_eq!((b.try_recv(), b.try_recv()), (Ok(2), Err(TryRecvError::Empty)));
        assert_eq!(tx.0.lock().queue.len(), 0);
    }
    #[test]
    fn a_slow_reader_is_told_how_many_it_lost() {
        let tx = channel(4); let mut slow = tx.subscribe();
        for i in 0..10 { tx.send(i).unwrap(); }
        assert_eq!(slow.try_recv(), Err(TryRecvError::Lagged(6)));
        assert_eq!((0..4).map(|_| slow.try_recv().unwrap()).collect::<Vec<_>>(), [6, 7, 8, 9]);
    }
    #[test]
    fn a_reader_that_leaves_does_not_hold_events() {
        let tx = channel(4); let (mut a, b) = (tx.subscribe(), tx.subscribe());
        for i in 0..6 { tx.send(i).unwrap(); }
        drop(b); assert_eq!(a.try_recv(), Err(TryRecvError::Lagged(2)));
        for i in 2..6 { assert_eq!(a.try_recv(), Ok(i)); }
        assert!(tx.0.lock().queue.is_empty());
        tx.send(6).unwrap(); drop(a); assert!(tx.0.lock().queue.is_empty()); assert!(tx.send(7).is_err());
    }
    #[test]
    fn the_rest_is_read_after_the_last_sender_is_gone() {
        let tx = channel(4); let mut a = tx.subscribe(); let more = tx.clone();
        tx.send(1).unwrap(); drop(tx); assert_eq!(a.try_recv(), Ok(1)); assert_eq!(a.try_recv(), Err(TryRecvError::Empty));
        drop(more); assert_eq!(a.try_recv(), Err(TryRecvError::Closed));
    }
    #[test]
    fn memory_of_a_burst_is_given_back() {
        let tx = channel(4096); let mut a = tx.subscribe();
        for i in 0..3000 { tx.send(i).unwrap(); }
        for i in 0..3000 { assert_eq!(a.try_recv(), Ok(i)); }
        assert!(tx.0.lock().queue.capacity() <= 64);
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn waiting_readers_miss_nothing() {
        let tx = channel(100_000);
        let readers: Vec<_> = (0..4).map(|_| { let mut r = tx.subscribe(); tokio::spawn(async move {
            let mut n = 0u32;
            loop { match tokio::time::timeout(Duration::from_micros(50), r.recv()).await { Err(_) => {} Ok(Ok(v)) => { assert_eq!(v, n); n += 1 } Ok(Err(RecvError::Closed)) => return n, Ok(Err(e)) => panic!("{e}") } }
        }) }).collect();
        for i in 0..20_000u32 { tx.send(i).unwrap(); if i % 64 == 0 { tokio::task::yield_now().await } }
        drop(tx);
        for r in readers { assert_eq!(tokio::time::timeout(Duration::from_secs(20), r).await.unwrap().unwrap(), 20_000); }
    }
}
