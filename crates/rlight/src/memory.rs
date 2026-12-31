//! Memory on macOS: large blocks come from the system one by one and go back when they are freed.
//!
//! The system's memory manager keeps freed large blocks for later and has no call that empties this store. Each large page
//! asks for other sizes, so a tab grew by 40 to 90 MB with every page of 50 MB although nothing was in use.
//! A long list that grows is such a block, so it must not be there twice while it moves: see `resize`.
use std::{alloc::{GlobalAlloc, Layout, System}, ptr::null_mut};

const LARGE: usize = 1 << 20;
/// Whole memory pages. Those of Macs with Apple chips have 16 KB, those with Intel chips 4 KB: this fits both.
fn room(size: usize) -> usize { size.next_multiple_of(16384) }
/// A mapping starts at a page; what needs more goes to the system's memory manager.
fn mapped(l: &Layout) -> bool { l.size() >= LARGE && l.align() <= 4096 }
pub struct Blocks;
unsafe impl GlobalAlloc for Blocks {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if !mapped(&l) { return unsafe { System.alloc(l) } }
        unsafe { map(null_mut(), room(l.size())) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { if mapped(&l) { unsafe { self.alloc(l) } } else { unsafe { System.alloc_zeroed(l) } } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { if mapped(&l) { unsafe { libc::munmap(p.cast(), room(l.size())); } } else { unsafe { System.dealloc(p, l) } } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(size, l.align()) };
        if !mapped(&l) && !mapped(&new) { return unsafe { System.realloc(p, l, size) } }
        if mapped(&l) && mapped(&new) { return unsafe { resize(p, l.size(), size) } }
        let q = unsafe { self.alloc(new) };
        if !q.is_null() { unsafe { p.copy_to_nonoverlapping(q, l.size().min(size)); self.dealloc(p, l) } }
        q
    }
}
unsafe fn map(at: *mut u8, size: usize) -> *mut u8 {
    let p = unsafe { libc::mmap(at.cast(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANON, -1, 0) };
    if p == libc::MAP_FAILED { null_mut() } else { p.cast() }
}
/// A mapping gets longer or shorter where it is, when nothing is behind it. Else it moves in pieces, and each piece of the
/// old place goes back at once: a long list is never there twice.
unsafe fn resize(p: *mut u8, old: usize, size: usize) -> *mut u8 {
    const PIECE: usize = 1 << 20;
    let (had, want) = (room(old), room(size));
    unsafe {
        if want < had { libc::munmap(p.add(want).cast(), had - want); }
        if want <= had { return p }
        let end = p.add(had); let more = map(end, want - had);
        if more == end { return p }
        if !more.is_null() { libc::munmap(more.cast(), want - had); }
        let q = map(null_mut(), want); if q.is_null() { return q }
        let mut at = 0; while at < had { let n = PIECE.min(had - at); p.add(at).copy_to_nonoverlapping(q.add(at), n); libc::munmap(p.add(at).cast(), n); at += n; }
        q
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn in_use() -> usize {
        let mut i: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, (&raw mut i).cast()) }, 0); i.ri_phys_footprint as usize
    }
    #[test] fn freed_large_blocks_go_back_to_the_system() {
        let round = |r: usize| { let mut v: Vec<u8> = Vec::new(); while v.len() < 60_000_000 + r * 1_700_000 { v.extend_from_slice(&[7; 65536]); } assert!(v.iter().step_by(4096).all(|b| *b == 7)); let mut l: Vec<Vec<u8>> = vec![]; for i in 0..4 { l.push(vec![1; (5 << 20) + i * r * 300_000]); } };
        round(0); let first = in_use(); for r in 1..12 { round(r); }
        assert!(in_use() < first + (40 << 20), "{} MB, then {} MB", first >> 20, in_use() >> 20);
    }
    fn most() -> usize {
        let mut i: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, (&raw mut i).cast()) }, 0); i.ri_lifetime_max_phys_footprint as usize
    }
    /// 260 MB in a list that doubles: with the old and the new place at the same time it would be 512 MB.
    #[test] fn a_growing_block_is_not_there_twice() {
        let first = in_use(); let mut v: Vec<u8> = Vec::new(); let mut i = 0u64; while v.len() < 260 << 20 { v.extend_from_slice(&[(i % 251) as u8; 65536]); i += 1; }
        assert!(v.chunks(65536).enumerate().all(|(i, c)| c.iter().all(|b| *b == (i % 251) as u8)));
        assert!(most() < first + (400 << 20), "{} MB, at most {} MB", first >> 20, most() >> 20);
    }
    #[test] fn content_survives_a_change_of_size_over_the_limit() {
        let mut v: Vec<u32> = (0..900_000).collect(); v.extend(900_000..3_000_000); v.truncate(500_000); v.shrink_to_fit(); assert!(v.iter().enumerate().all(|(i, x)| i as u32 == *x));
        assert!(vec![0u8; LARGE + 5].iter().all(|b| *b == 0));
    }
}
