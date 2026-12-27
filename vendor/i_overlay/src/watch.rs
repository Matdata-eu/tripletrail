//! tripletrail: lets the caller stop an overlay that takes too long or holds too much.
//!
//! An overlay takes the time and the memory of the places where its edges meet, which nobody knows
//! before. The long loops call [`look`], and those on other threads [`Shared::go_on`].

extern crate std;

use alloc::sync::Arc;
#[cfg(feature = "allow_multithreading")]
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The memory of a mark while they are gathered and sorted: a list that has grown, and a copy.
pub(crate) const MARK_BYTES: usize = 64;
/// The memory a segment takes until the outlines are made of it.
pub(crate) const SEGMENT_BYTES: usize = 160;

/// Whether work on any thread may go on and hold so many bytes.
pub type GoOn = Arc<dyn Fn(usize) -> bool + Send + Sync>;

/// How the caller stops an overlay.
pub struct Watch {
    /// Called on the thread that began the overlay, for so much work and with the bytes that it
    /// holds. It leaves the overlay by unwinding.
    pub look: fn(work: usize, bytes: usize),
    /// The same question for the threads that help this one.
    pub shared: fn() -> Option<GoOn>,
}

static WATCH: OnceLock<Watch> = OnceLock::new();

/// Sets the watch of all overlays of the process; only the first call counts.
pub fn set(watch: fn() -> Watch) {
    WATCH.get_or_init(watch);
}

/// Before `work` steps, while the overlay holds `bytes`.
#[inline]
pub(crate) fn look(work: usize, bytes: usize) {
    if let Some(watch) = WATCH.get() {
        (watch.look)(work, bytes);
    }
}

/// The watch of work on several threads, and the marks that they made together.
#[cfg(feature = "allow_multithreading")]
pub(crate) struct Shared {
    go_on: Option<GoOn>,
    marks: AtomicUsize,
    stopped: AtomicBool,
}

#[cfg(feature = "allow_multithreading")]
impl Shared {
    pub(crate) fn new() -> Self {
        Self {
            go_on: WATCH.get().and_then(|watch| (watch.shared)()),
            marks: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
        }
    }

    /// Whether to go on, with `marks` more. Afterwards the thread that began calls [`look`].
    pub(crate) fn go_on(&self, marks: usize) -> bool {
        let Some(go_on) = &self.go_on else {
            return true;
        };
        if self.stopped.load(Ordering::Relaxed) {
            return false;
        }
        let marks = self.marks.fetch_add(marks, Ordering::Relaxed) + marks;
        let goes_on = go_on(marks * MARK_BYTES);
        if !goes_on {
            self.stopped.store(true, Ordering::Relaxed);
        }
        goes_on
    }
}
