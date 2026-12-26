//! Stand-ins for the workers that wait for their client (enterprise #275).
//!
//! A worker reads a request's body and writes its answer itself, so a client on a slow line
//! holds it for as long as the transfer takes, without using the processor. A [`Crew`] measures
//! how much of its time each of its threads waits like that, and the server starts a stand-in
//! for each that mostly does. So `--threads` requests are worked on at any time,
//! however slow the clients of others are.
//!
//! A thread that waits for a body holds next to nothing yet, so those have far more stand-ins
//! than the threads that write an answer (enterprise #281). Once its body is there, a thread
//! waits until fewer than the workers and [`STAND_INS`] are at work.

use std::cell::RefCell;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tripletrail::geo::sync::LockUnpoisoned;

/// How often the threads are looked at.
pub(crate) const LOOK_EVERY: Duration = Duration::from_millis(100);

/// How often they are looked at while more and more of them wait.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// How many stand-ins a crew may have for threads that write an answer, whatever its size: each
/// may hold a query's memory.
const STAND_INS: usize = 64;

/// How many stand-ins a crew may have for threads that wait for a body.
const BODY_STAND_INS: usize = 1024;

/// The bytes that the bodies being waited for may hold together. A thread whose body passes it
/// counts as one that writes an answer.
const BODIES_MAX: usize = 256 << 20;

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
    /// Whether the thread waits for a body, and is not at work.
    body: AtomicBool,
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
    /// The crew this thread is at work for, while it answers a request.
    static WORKING: RefCell<Option<(Arc<Crew>, Arc<Waits>)>> = const { RefCell::new(None) };
    /// While this thread drops a body that nobody read.
    static UNREAD: RefCell<Option<Away>> = const { RefCell::new(None) };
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

/// A thread that waits for a body, and so is not at work, until dropped.
struct Away {
    of: Option<(Arc<Crew>, Arc<Waits>)>,
    /// What of the body it holds.
    bytes: usize,
}

impl Away {
    fn start() -> Self {
        let of = WORKING
            .with_borrow(Clone::clone)
            .filter(|(_, waits)| !waits.body.swap(true, Ordering::Relaxed));
        if let Some((crew, _)) = &of {
            crew.ends_work();
        }
        Self { of, bytes: 0 }
    }

    fn holds(&mut self, more: usize) {
        let Some((crew, _)) = &self.of else { return };
        self.bytes += more;
        if crew.bodies.fetch_add(more, Ordering::Relaxed) + more > BODIES_MAX {
            self.back();
        }
    }

    fn back(&mut self) {
        if let Some((crew, waits)) = self.of.take() {
            crew.begins_work();
            waits.body.store(false, Ordering::Relaxed);
            crew.bodies.fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}

impl Drop for Away {
    fn drop(&mut self) {
        self.back();
    }
}

/// Reads a request's body. While there is one, its thread is not at work: drop it before
/// anything is done with the body, and hold no lock meanwhile.
pub(crate) struct Body<'a> {
    reader: &'a mut dyn Read,
    away: Away,
}

impl<'a> Body<'a> {
    pub(crate) fn new(reader: &'a mut dyn Read) -> Self {
        let away = Away::start();
        Self { reader, away }
    }
}

impl Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.reader.read(buf)?;
        self.away.holds(n);
        Ok(n)
    }
}

/// Told by tiny_http before (`true`) and after it drops a body that nobody read.
pub(crate) fn unread_body(begins: bool) {
    let away = begins.then(Away::start);
    // What was there is dropped here, outside the borrow.
    drop(UNREAD.replace(away));
}

/// Threads that answer requests, and the stand-ins of those that wait for their client.
#[derive(Default)]
pub(crate) struct Crew {
    threads: Mutex<Vec<Arc<Waits>>>,
    stand_ins: AtomicUsize,
    /// How many of the threads wait for their client, as far as they get stand-ins.
    held: AtomicUsize,
    /// How many of the threads are no stand-ins: they stay until the server stops.
    workers: AtomicUsize,
    /// How many of the threads are at work.
    working: Mutex<usize>,
    /// Told when one no longer is.
    ended: Condvar,
    /// The bytes of the bodies being waited for.
    bodies: AtomicUsize,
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
        self.workers.fetch_add(1, Ordering::Relaxed);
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
        let (mut bodies, mut others) = (0, 0);
        for thread in self.threads.lock_unpoisoned().iter() {
            if thread.lately(now) > half {
                if thread.body.load(Ordering::Relaxed) {
                    bodies += 1;
                } else {
                    others += 1;
                }
            }
        }
        let held = bodies.min(BODY_STAND_INS) + others.min(STAND_INS);
        // Fewer bit by bit: a client that comes and goes does not end and start threads.
        let before = self.held.load(Ordering::Relaxed);
        let held = held.max(before.saturating_sub(1 + before / 8));
        self.held.store(held, Ordering::Relaxed);
        let there = self.stand_ins.load(Ordering::Relaxed);
        let missing = held.saturating_sub(there);
        self.stand_ins.fetch_add(missing, Ordering::Relaxed);
        missing
    }

    /// Counts this thread as at work, once fewer than the workers and [`STAND_INS`] are.
    fn begins_work(&self) {
        let most = self.workers.load(Ordering::Relaxed) + STAND_INS;
        let working = self.working.lock_unpoisoned();
        let mut working = self
            .ended
            .wait_while(working, |n| *n >= most)
            .unwrap_or_else(PoisonError::into_inner);
        *working += 1;
    }

    fn ends_work(&self) {
        *self.working.lock_unpoisoned() -= 1;
        self.ended.notify_one();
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

/// Ends the work of [`Member::work`], also when it panics.
struct Work<'a>(&'a Crew);

impl Drop for Work<'_> {
    fn drop(&mut self) {
        WORKING.set(None);
        self.0.ends_work();
    }
}

impl Member {
    /// Answers a request with `f`, which may wait for bodies ([`Body`]).
    pub(crate) fn work<T>(&self, f: impl FnOnce() -> T) -> T {
        self.crew.begins_work();
        WORKING.set(Some((Arc::clone(&self.crew), Arc::clone(&self.waits))));
        let _work = Work(&self.crew);
        f()
    }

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
    fn threads_that_wait_for_a_body_are_not_at_work() {
        let crew = Arc::<Crew>::default();
        let most = STAND_INS + 1;
        let member = crew.join();
        member.work(|| {
            assert_eq!(*crew.working.lock_unpoisoned(), 1);
            let mut text = String::new();
            let mut sent = "text".as_bytes();
            let mut body = Body::new(&mut sent);
            body.read_to_string(&mut text).unwrap();
            assert_eq!(*crew.working.lock_unpoisoned(), 0);
            assert_eq!(crew.bodies.load(Ordering::Relaxed), 4);
            // Too many at work: this one goes on when one of them ends.
            *crew.working.lock_unpoisoned() = most;
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    assert_eq!(crew.bodies.load(Ordering::Relaxed), 4);
                    crew.ends_work();
                });
                drop(body);
            });
            assert_eq!(*crew.working.lock_unpoisoned(), most);
            assert_eq!(crew.bodies.load(Ordering::Relaxed), 0);
            *crew.working.lock_unpoisoned() = 1;
            // Bodies that hold too much count as work again.
            let mut zeros = std::io::repeat(0).take(BODIES_MAX as u64 + 1);
            let mut body = Body::new(&mut zeros);
            std::io::copy(&mut body, &mut std::io::sink()).unwrap();
            assert_eq!(*crew.working.lock_unpoisoned(), 1);
        });
        assert_eq!(*crew.working.lock_unpoisoned(), 0);
    }

    #[test]
    fn a_crew_has_so_many_stand_ins_and_no_more() {
        // The clock starts at its first use.
        now();
        let crew = Arc::<Crew>::default();
        for i in 0..STAND_INS + 30 {
            let waits = Arc::<Waits>::default();
            waits.since.store(1, Ordering::Relaxed);
            waits.body.store(i < 20, Ordering::Relaxed);
            crew.threads.lock_unpoisoned().push(waits);
        }
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(crew.missing(Duration::from_millis(5)), STAND_INS + 20);
    }
}
