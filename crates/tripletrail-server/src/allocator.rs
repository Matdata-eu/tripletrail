//! The `tripletrail` binary's allocator: mimalloc (#934), but the system's for the threads
//! that read connections (#1051).
//!
//! Each open connection holds a thread. With transparent huge pages, mimalloc gave each such
//! thread's first allocations of each size their own 64 KiB page inside a 2 MiB huge page, so
//! an idle connection took about 490 KB, against about 75 KB without huge pages (#1045).
//! Turning huge pages off for the whole process made routing 13 to 22% slower, so the threads
//! that read connections allocate from the system allocator instead, which hands out small
//! blocks without a page per size, and every other thread from mimalloc as before. A block
//! may be freed on another thread (a request is read on a connection's thread and answered on
//! a worker), so freeing asks mimalloc whether a block is its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

/// mimalloc, and the system allocator on the threads that read connections.
pub struct Allocator;

thread_local! {
    /// Whether this thread allocates from the system allocator. A plain `const` cell, so
    /// that reading it never allocates.
    static SYSTEM: Cell<bool> = const { Cell::new(false) };
}

/// Whether any thread may have allocated from the system allocator: until then, freeing
/// skips the question of whose block it is.
static MIXED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn mi_is_in_heap_region(p: *const c_void) -> bool;
}

fn on_system() -> bool {
    SYSTEM.with(Cell::get)
}

/// Whether `ptr`, a live block of this allocator, is mimalloc's.
fn is_mimallocs(ptr: *mut u8) -> bool {
    // SAFETY: mimalloc looks the address up in its page map; any address may be asked.
    !MIXED.load(Ordering::Relaxed) || unsafe { mi_is_in_heap_region(ptr.cast()) }
}

// SAFETY: each block is allocated by one of two allocators and freed or grown by the same one,
// which `is_mimallocs` tells.
unsafe impl GlobalAlloc for Allocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if on_system() {
            unsafe { System.alloc(layout) }
        } else {
            unsafe { mimalloc::MiMalloc.alloc(layout) }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if on_system() {
            unsafe { System.alloc_zeroed(layout) }
        } else {
            unsafe { mimalloc::MiMalloc.alloc_zeroed(layout) }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if is_mimallocs(ptr) {
            unsafe { mimalloc::MiMalloc.dealloc(ptr, layout) }
        } else {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let mimallocs = is_mimallocs(ptr);
        if mimallocs != on_system() {
            // Grown by the allocator that made it.
            return if mimallocs {
                unsafe { mimalloc::MiMalloc.realloc(ptr, layout, new_size) }
            } else {
                unsafe { System.realloc(ptr, layout, new_size) }
            };
        }
        // Made by the other allocator than this thread's: moved to this thread's.
        // SAFETY: `GlobalAlloc::realloc`'s contract makes this layout valid.
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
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

/// Makes this thread allocate from the system allocator (`tiny_http` calls it first on each
/// thread that reads connections).
fn use_system_allocator() {
    SYSTEM.with(|s| s.set(true));
}

/// Gives the threads that read connections the system allocator, for the servers started
/// after this, on Linux. Whether it did.
pub(crate) fn set_up_connection_threads() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    MIXED.store(true, Ordering::Relaxed);
    tiny_http::on_connection_thread_start(use_system_allocator)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block a connection's thread allocates is the system's, and is grown and freed on
    /// another thread; a block another thread allocates is mimalloc's, and is grown on a
    /// connection's thread.
    #[test]
    fn blocks_move_between_connection_threads_and_the_others() {
        MIXED.store(true, Ordering::Relaxed);
        let ours: Vec<u64> = (0..1000).collect();
        assert!(is_mimallocs(ours.as_ptr() as *mut u8));
        let (theirs, ours) = std::thread::spawn(move || {
            use_system_allocator();
            let theirs: Vec<u64> = (0..1000).collect();
            assert!(!is_mimallocs(theirs.as_ptr() as *mut u8));
            // A mimalloc block grown here moves to the system allocator.
            let mut ours = ours;
            ours.extend(1000..100_000);
            assert!(!is_mimallocs(ours.as_ptr() as *mut u8));
            (theirs, ours)
        })
        .join()
        .unwrap();
        // A system block grown here stays the system's, and is freed as one.
        let mut theirs = theirs;
        theirs.extend(1000..100_000);
        assert!(!is_mimallocs(theirs.as_ptr() as *mut u8));
        assert_eq!(theirs[99_999], 99_999);
        assert_eq!(ours[99_999], 99_999);
        drop((theirs, ours));
        let after: Vec<u64> = (0..1000).collect();
        assert!(is_mimallocs(after.as_ptr() as *mut u8));
    }
}
