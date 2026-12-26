//! Stand-ins for the workers that wait for their client (enterprise #275).
//!
//! A worker reads a request's body and writes its answer itself, so a client on a slow line
//! holds it for as long as the transfer takes, without using the processor. A [`Crew`] measures
//! how much of its time each of its threads waits like that, and the server starts a stand-in
//! for each that mostly does. So `--threads` requests are worked on at any time,
//! however slow the clients of others are.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tripletrail::geo::sync::LockUnpoisoned;

/// How often the threads are looked at.
pub(crate) const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How many stand-ins a crew may have, whatever its size: each may hold a query's memory.
const STAND_INS: usize = 64;

/// The clock of [`Waits`], in microseconds, never 0.
fn now() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX - 1) + 1
}

/// How long one thread has waited for its clients.
#[derive(Default)]
struct Waits {
    /// The waits that ended, in microseconds.
    total: AtomicU64,
    /// When the wait of now began, or 0.
    since: AtomicU64,
    /// `total`, the wait of now included, when it was last looked at.
    seen: AtomicU64,
}

impl Waits {
    /// The microseconds waited since the last call.
    fn lately(&self, now: u64) -> u64 {
        let since = self.since.load(Ordering::Relaxed);
        let running = if since == 0 {
            0
        } else {
            now.saturating_sub(since)
        };
        let waited = self.total.load(Ordering::Relaxed) + running;
        waited.saturating_sub(self.seen.swap(waited, Ordering::Relaxed))
    }
}

thread_local! {
    /// This thread's waits, when it is of a crew.
    static WAITS: RefCell<Option<Arc<Waits>>> = const { RefCell::new(None) };
}

/// Told by tiny_http before (`true`) and after each read from and write to a connection.
pub(crate) fn client_wait(begins: bool) {
    WAITS.with_borrow(|waits| {
        let Some(waits) = waits else { return };
        if begins {
            waits.since.store(now(), Ordering::Relaxed);
        } else {
            let since = waits.since.swap(0, Ordering::Relaxed);
            if since != 0 {
                let waited = now().saturating_sub(since);
                waits.total.fetch_add(waited, Ordering::Relaxed);
            }
        }
    });
}

/// Threads that answer requests, and the stand-ins of those that wait for their client.
#[derive(Default)]
pub(crate) struct Crew {
    threads: Mutex<Vec<Arc<Waits>>>,
    stand_ins: AtomicUsize,
    /// How many of the threads wait for their client.
    held: AtomicUsize,
}

/// A thread of a crew, until dropped.
pub(crate) struct Member {
    crew: Arc<Crew>,
    waits: Arc<Waits>,
    stand_in: bool,
}

impl Crew {
    /// Makes this thread one of the crew.
    pub(crate) fn join(self: &Arc<Self>) -> Member {
        self.member(false)
    }

    /// Makes this thread one of the stand-ins that [`Crew::missing`] counted.
    pub(crate) fn stand_in(self: &Arc<Self>) -> Member {
        self.member(true)
    }

    fn member(self: &Arc<Self>, stand_in: bool) -> Member {
        let waits = Arc::<Waits>::default();
        self.threads.lock_unpoisoned().push(Arc::clone(&waits));
        WAITS.set(Some(Arc::clone(&waits)));
        Member {
            crew: Arc::clone(self),
            waits,
            stand_in,
        }
    }

    /// Looks at the threads, `elapsed` after the last time, and returns how many stand-ins to
    /// start. They count as started.
    pub(crate) fn missing(&self, elapsed: Duration) -> usize {
        let half = u64::try_from(elapsed.as_micros() / 2).unwrap_or(u64::MAX);
        let now = now();
        let held = self
            .threads
            .lock_unpoisoned()
            .iter()
            .filter(|t| t.lately(now) > half)
            .count();
        // Fewer one at a time: a client that comes and goes does not end and start threads.
        let before = self.held.load(Ordering::Relaxed);
        let held = held.max(before.saturating_sub(1));
        self.held.store(held, Ordering::Relaxed);
        let there = self.stand_ins.load(Ordering::Relaxed);
        let missing = held.min(STAND_INS).saturating_sub(there);
        self.stand_ins.fetch_add(missing, Ordering::Relaxed);
        missing
    }

    /// Whether no stand-in is left.
    pub(crate) fn alone(&self) -> bool {
        self.stand_ins.load(Ordering::Acquire) == 0
    }

    /// Takes back the count of a stand-in that ended, or could not start.
    pub(crate) fn not_started(&self) {
        self.stand_ins.fetch_sub(1, Ordering::Release);
    }
}

impl Member {
    /// Whether this thread is a stand-in that is no longer needed: it then ends, and counts as
    /// ended from here on.
    pub(crate) fn dismissed(&mut self) -> bool {
        if !self.stand_in {
            return false;
        }
        let crew = &self.crew;
        let ended = crew
            .stand_ins
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |there| {
                (there > crew.held.load(Ordering::Relaxed)).then(|| there - 1)
            })
            .is_ok();
        if ended {
            self.stand_in = false;
        }
        ended
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        WAITS.set(None);
        self.crew
            .threads
            .lock_unpoisoned()
            .retain(|w| !Arc::ptr_eq(w, &self.waits));
        if self.stand_in {
            self.crew.not_started();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_waits_for_its_client_gets_a_stand_in() {
        let crew = Arc::<Crew>::default();
        let look = Duration::from_millis(50);
        let _worker = crew.join();
        assert_eq!(crew.missing(look), 0);
        // Working, not waiting.
        std::thread::sleep(look);
        assert_eq!(crew.missing(look), 0);
        // One long wait, looked at while it lasts and after.
        client_wait(true);
        std::thread::sleep(look);
        assert_eq!(crew.missing(look), 1);
        client_wait(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut member = crew.stand_in();
                assert!(!member.dismissed());
                crew.missing(look);
                assert!(member.dismissed());
            });
        });
        assert_eq!(crew.threads.lock_unpoisoned().len(), 1);
        // Many short waits that take most of the time, as of a client that keeps reading.
        for _ in 0..10 {
            client_wait(true);
            std::thread::sleep(look / 10);
            client_wait(false);
        }
        assert_eq!(crew.missing(look), 1);
    }

    #[test]
    fn a_crew_has_so_many_stand_ins_and_no_more() {
        // The clock starts at its first use.
        now();
        let crew = Arc::<Crew>::default();
        for _ in 0..STAND_INS + 10 {
            let waits = Arc::<Waits>::default();
            waits.since.store(1, Ordering::Relaxed);
            crew.threads.lock_unpoisoned().push(waits);
        }
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(crew.missing(Duration::from_millis(5)), STAND_INS);
    }
}
