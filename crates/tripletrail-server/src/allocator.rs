//! The `tripletrail` binary's allocator: mimalloc (#934), but a small pool of its own for the
//! threads that read connections (#1051).
//!
//! Each open connection holds a thread. With transparent huge pages, mimalloc gave each such
//! thread's first allocations of each size their own 64 KiB page inside a 2 MiB huge page, so
//! an idle connection took about 490 KB (#1045). Turning huge pages off for the whole process
//! made routing 13 to 22% slower. So the threads that read connections take their blocks (up
//! to 1 MiB) from a pool in an address range of its own, without huge pages, shared by all of
//! them, and every other thread allocates from mimalloc as before. A block may be freed on
//! another thread (a request is read on a connection's thread and answered on a worker), and
//! its address tells whose it is: a range check, cheap on every free. (The system allocator in
//! the pool's place kept memory as low, but asking mimalloc whose each freed block was made
//! aggregates up to 30% slower.)

use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// mimalloc, and the pool on the threads that read connections.
pub struct Allocator;

thread_local! {
    /// Whether this thread allocates from the pool. A plain `const` cell, so that reading it
    /// never allocates.
    static POOLED: Cell<bool> = const { Cell::new(false) };
}

fn pooled() -> bool {
    POOLED.with(Cell::get)
}

/// The pool: blocks of a power of two from 16 B to 1 MiB, carved from 64 KiB chunks (or a
/// chunk of their own from 64 KiB up) of one reserved range, and kept on a free list per size
/// once freed. A block is aligned to its size, up to 64 KiB.
mod pool {
    use super::{AtomicUsize, Layout, Mutex, Ordering, PoisonError};

    const SMALLEST: usize = 16;
    pub(super) const LARGEST: usize = 1 << 20;
    const SIZES: usize = 17;
    const CHUNK: usize = 64 << 10;
    /// The address range reserved for the pool, of which only what is used takes memory.
    #[cfg(target_os = "linux")]
    const RESERVED: usize = 1 << 30;

    /// The range's start, and its length once it is reserved (0 before: no address is in it).
    static START: AtomicUsize = AtomicUsize::new(0);
    static LENGTH: AtomicUsize = AtomicUsize::new(0);
    /// How much of the range chunks took.
    static TAKEN: AtomicUsize = AtomicUsize::new(0);

    struct Size {
        /// The first free block, which holds the address of the next (0 ends the list).
        free: usize,
        /// The rest of this size's current chunk.
        next: usize,
        end: usize,
    }

    static BY_SIZE: [Mutex<Size>; SIZES] = [const {
        Mutex::new(Size {
            free: 0,
            next: 0,
            end: 0,
        })
    }; SIZES];

    /// The size of the blocks that hold `layout`, as an index into `BY_SIZE`, or `None` for
    /// a block too large for the pool.
    pub(super) fn size_of(layout: Layout) -> Option<usize> {
        let size = layout.size().max(layout.align()).max(SMALLEST);
        (size <= LARGEST && layout.align() <= CHUNK).then(|| {
            (size.next_power_of_two().trailing_zeros() - SMALLEST.trailing_zeros()) as usize
        })
    }

    /// Whether `p` is in the pool's range.
    pub(super) fn holds(p: *const u8) -> bool {
        (p as usize).wrapping_sub(START.load(Ordering::Relaxed)) < LENGTH.load(Ordering::Relaxed)
    }

    /// A block of size `index`, or null once the range is used up.
    pub(super) fn take(index: usize) -> *mut u8 {
        let size = SMALLEST << index;
        let mut s = BY_SIZE[index]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if s.free != 0 {
            let p = s.free as *mut u8;
            // SAFETY: a free block of the pool holds the next free one's address.
            s.free = unsafe { p.cast::<usize>().read() };
            return p;
        }
        if s.next + size > s.end {
            let chunk = size.max(CHUNK);
            let taken = TAKEN.fetch_add(chunk, Ordering::Relaxed);
            if taken + chunk > LENGTH.load(Ordering::Relaxed) {
                return std::ptr::null_mut();
            }
            s.next = START.load(Ordering::Relaxed) + taken;
            s.end = s.next + chunk;
        }
        let p = s.next as *mut u8;
        s.next += size;
        p
    }

    /// Gives back a block of size `index`.
    ///
    /// # Safety
    /// `p` is a live block of the pool, taken with `index`.
    pub(super) unsafe fn give(p: *mut u8, index: usize) {
        let size = SMALLEST << index;
        #[cfg(target_os = "linux")]
        if size >= CHUNK {
            // A chunk of its own: its memory goes back to the system until it is taken again.
            // SAFETY: the block is the pool's, and nothing reads it until it is taken again.
            unsafe { libc::madvise(p.cast(), size, libc::MADV_DONTNEED) };
        }
        let mut s = BY_SIZE[index]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the block is at least 16 bytes, aligned to them, and no longer used.
        unsafe { p.cast::<usize>().write(s.free) };
        s.free = p as usize;
    }

    /// Reserves the range, without huge pages. Whether it did.
    #[cfg(target_os = "linux")]
    pub(super) fn reserve() -> bool {
        static RESERVED_ONCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *RESERVED_ONCE.get_or_init(|| {
            let length = RESERVED + CHUNK;
            // SAFETY: a new private mapping, which takes memory only where it is written.
            let p = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    length,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE,
                    -1,
                    0,
                )
            };
            if p == libc::MAP_FAILED {
                return false;
            }
            // SAFETY: the mapping just made.
            unsafe { libc::madvise(p, length, libc::MADV_NOHUGEPAGE) };
            START.store((p as usize).next_multiple_of(CHUNK), Ordering::Relaxed);
            LENGTH.store(RESERVED, Ordering::Relaxed);
            true
        })
    }
}

// SAFETY: a block in the pool's range is the pool's, given back to the size its layout names
// (the layout it was taken or last grown with); every other block is mimalloc's.
unsafe impl GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if pooled()
            && let Some(index) = pool::size_of(layout)
        {
            let p = pool::take(index);
            if !p.is_null() {
                return p;
            }
        }
        unsafe { mimalloc::MiMalloc.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if pooled()
            && let Some(index) = pool::size_of(layout)
        {
            let p = pool::take(index);
            if !p.is_null() {
                // SAFETY: the block holds `layout`.
                unsafe { p.write_bytes(0, layout.size()) };
                return p;
            }
        }
        unsafe { mimalloc::MiMalloc.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if pool::holds(ptr) {
            // Always a size: the pool holds no block too large for it.
            if let Some(index) = pool::size_of(layout) {
                // SAFETY: the pool's block, taken or last grown with this layout.
                unsafe { pool::give(ptr, index) }
            }
        } else {
            unsafe { mimalloc::MiMalloc.dealloc(ptr, layout) }
        }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: `GlobalAlloc::realloc`'s contract makes this layout valid.
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        let in_pool = pool::holds(ptr);
        if in_pool && pool::size_of(new) == pool::size_of(layout) {
            // Still fits its block.
            return ptr;
        }
        if !in_pool && !(pooled() && pool::size_of(new).is_some()) {
            return unsafe { mimalloc::MiMalloc.realloc(ptr, layout, new_size) };
        }
        // Moved: out of the pool, or into it on a thread that reads connections.
        let moved = unsafe { self.alloc(new) };
        if !moved.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(ptr, moved, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        moved
    }
}

/// Makes this thread allocate from the pool (`tiny_http` calls it first on each thread that
/// reads connections).
#[cfg(target_os = "linux")]
fn use_pool() {
    POOLED.with(|s| s.set(true));
}

/// Gives the threads that read connections the pool, for the servers started after this, on
/// Linux. Whether it did.
pub(crate) fn set_up_connection_threads() -> bool {
    #[cfg(target_os = "linux")]
    if pool::reserve() {
        return tiny_http::on_connection_thread_start(use_pool);
    }
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn pools<T>(v: &[T]) -> bool {
        pool::holds(v.as_ptr().cast())
    }

    /// Runs `f` on a thread such as those that read connections: one on the pool.
    #[allow(
        clippy::unwrap_used,
        reason = "a test's helper: a failed assertion in `f` fails it"
    )]
    fn on_a_connection_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        assert!(pool::reserve());
        std::thread::spawn(move || {
            use_pool();
            f()
        })
        .join()
        .unwrap()
    }

    /// A block grown on a thread of the other kind moves to that thread's allocator, and each
    /// block is freed by the allocator that made it, whichever thread frees it.
    #[test]
    fn blocks_move_between_connection_threads_and_the_others() {
        let ours: Vec<u64> = (0..1000).collect();
        let (theirs, ours) = on_a_connection_thread(move || {
            let theirs: Vec<u64> = (0..1000).collect();
            assert!(pools(&theirs));
            // A mimalloc block grown here moves to the pool.
            let mut ours = ours;
            ours.extend(1000..10_000);
            assert!(pools(&ours));
            (theirs, ours)
        });
        assert!(pools(&theirs) && pools(&ours));
        // A pool block grown here moves to mimalloc.
        let mut theirs = theirs;
        theirs.extend(1000..10_000);
        assert!(!pools(&theirs));
        assert!(theirs.iter().copied().eq(0..10_000));
        assert!(ours.iter().copied().eq(0..10_000));
        // `ours` is the pool's, given back here; the next block of its size reuses it.
        let freed = ours.as_ptr() as usize;
        drop((theirs, ours));
        let again = on_a_connection_thread(|| (0..10_000u64).collect::<Vec<_>>());
        assert_eq!(again.as_ptr() as usize, freed);
        let after: Vec<u64> = (0..1000).collect();
        assert!(!pools(&after));
    }

    /// Large blocks cross thread kinds both ways, freed, shrunk and grown on the other kind of
    /// thread: the pool's largest (1 MiB), and mimalloc's (64 MiB, 1 GiB) on any thread.
    #[test]
    fn large_blocks_cross_thread_kinds() {
        const MIB: usize = 1 << 20;
        // A block of `len` zeroed bytes, with its first and last byte set.
        fn block(len: usize) -> Vec<u8> {
            let mut v = vec![0; len];
            v[0] = 1;
            v[len - 1] = 2;
            v
        }
        fn intact(v: &[u8], len: usize) -> bool {
            v.len() == len && v[0] == 1 && v[len - 1] == 2 && v[len / 2] == 0
        }
        for len in [pool::LARGEST, 64 * MIB, 1024 * MIB] {
            let pooled = len <= pool::LARGEST;
            // Made on another thread, freed on a connection thread.
            let made = block(len);
            assert!(!pools(&made));
            on_a_connection_thread(move || assert!(intact(&made, len)));
            // Made on a connection thread, freed on another.
            let made = on_a_connection_thread(move || block(len));
            assert_eq!(pools(&made), pooled);
            assert!(intact(&made, len));
            drop(made);
            // Shrunk on the other kind of thread, with the bytes kept.
            let mut shrunk = on_a_connection_thread(move || block(len));
            shrunk.truncate(4096);
            shrunk[4095] = 2;
            shrunk.shrink_to_fit();
            assert!(!pools(&shrunk) && intact(&shrunk, 4096));
            let made = block(len);
            let shrunk = on_a_connection_thread(move || {
                let mut v = made;
                v.truncate(4096);
                v[4095] = 2;
                v.shrink_to_fit();
                v
            });
            assert!(pools(&shrunk) && intact(&shrunk, 4096));
            // Grown on the other kind of thread, past the pool's sizes (not the 1 GiB block,
            // which would take 2 GiB).
            if len <= 64 * MIB {
                let mut grown = on_a_connection_thread(move || block(len));
                grown.resize(2 * len, 3);
                assert!(!pools(&grown) && grown[len - 1] == 2 && grown[2 * len - 1] == 3);
                let made = block(len);
                let grown = on_a_connection_thread(move || {
                    let mut v = made;
                    v.resize(2 * len, 3);
                    v
                });
                assert!(!pools(&grown) && grown[len - 1] == 2 && grown[2 * len - 1] == 3);
            }
        }
    }
}
