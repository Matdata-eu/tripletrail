//! Threads for queries without a thread spawn per request (#186): a pool of threads with a
//! deep stack, and one timer thread for every query deadline. Spawning a thread with a
//! 256 MB stack (and a second one to wait for the deadline) took a fifth of the server's
//! time on small queries.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tripletrail::oxigraph::sparql::CancellationToken;

/// How long a pool thread waits for work before it ends.
const IDLE: Duration = Duration::from_secs(30);
/// Pool threads kept waiting at most; the others end after their job.
const MAX_IDLE: usize = 64;

type Job = Box<dyn FnOnce() + Send>;

/// The waiting pool threads, the one that waited least last (#971): a job goes to the thread
/// that ran the previous one, whose core and caches are warm, rather than to whichever a
/// shared condition variable wakes (in practice the one asleep longest, on a cold core, which
/// cost about 0.35 ms of a 0.6 ms small query).
#[derive(Default)]
struct Pool {
    idle: Mutex<Vec<Arc<Slot>>>,
}

/// Where a waiting pool thread is handed its next job.
#[derive(Default)]
struct Slot {
    job: Mutex<Option<Job>>,
    ready: Condvar,
}

static POOL: LazyLock<Pool> = LazyLock::new(Pool::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Spawns a thread that parses, plans, evaluates or serialises queries, with a stack deep
/// enough for the largest query [`tripletrail::complexity`] lets through (#483). Without it, a
/// nested query aborts the process on the default 2 MB stack.
#[allow(
    clippy::expect_used,
    reason = "as std::thread::spawn: a thread that cannot start is out of resources"
)]
pub(crate) fn spawn_deep<F: FnOnce() + Send + 'static>(f: F) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .stack_size(tripletrail::complexity::QUERY_STACK)
        .spawn(f)
        .expect("spawning a thread")
}

/// Runs `f` on a thread with the stack of [`spawn_deep`], right away: on a waiting pool
/// thread if there is one, else on a new one. `f` may block for as long as it likes (it
/// writes a response body the client reads), since a job never waits for another.
pub(crate) fn run_deep<F: FnOnce() + Send + 'static>(f: F) {
    run_in(&POOL, f);
}

fn run_in<F: FnOnce() + Send + 'static>(pool: &'static Pool, f: F) {
    let waiting = lock(&pool.idle).pop();
    if let Some(slot) = waiting {
        *lock(&slot.job) = Some(Box::new(f));
        slot.ready.notify_one();
        return;
    }
    spawn_deep(move || {
        f();
        let slot = Arc::new(Slot::default());
        loop {
            {
                let mut idle = lock(&pool.idle);
                if idle.len() >= MAX_IDLE {
                    return;
                }
                idle.push(Arc::clone(&slot));
            }
            let Some(job) = next_job(pool, &slot) else {
                return;
            };
            // A panic ends this thread, as it ended the thread of its own before.
            job();
        }
    });
}

/// The job handed to `slot`, or `None` when none came for [`IDLE`] and the thread ends.
fn next_job(pool: &Pool, slot: &Arc<Slot>) -> Option<Job> {
    let mut job = lock(&slot.job);
    loop {
        if let Some(job) = job.take() {
            return Some(job);
        }
        let (next, wait) = slot
            .ready
            .wait_timeout(job, IDLE)
            .unwrap_or_else(PoisonError::into_inner);
        job = next;
        if wait.timed_out() && job.is_none() {
            drop(job);
            let mut idle = lock(&pool.idle);
            if let Some(at) = idle.iter().position(|s| Arc::ptr_eq(s, slot)) {
                idle.remove(at);
                return None;
            }
            // Taken off the stack by `run_deep`, whose job is on its way.
            drop(idle);
            job = lock(&slot.job);
        }
    }
}

/// Cancels a token at a time unless dropped first.
pub(crate) struct Deadline {
    due: Option<(Instant, u64)>,
    /// The request whose end cancels the token too.
    request: Option<crate::stop::Joined>,
}

impl Deadline {
    pub(crate) const NONE: Self = Self {
        due: None,
        request: None,
    };

    /// This deadline, and the end of a request.
    pub(crate) fn or_end_of(mut self, request: Option<crate::stop::Joined>) -> Self {
        self.request = request;
        self
    }

    /// Cancels `token` after `timeout`.
    pub(crate) fn after(timeout: Duration, token: CancellationToken) -> Self {
        let timer = &*TIMER;
        // A timeout too far ahead to be an `Instant` never comes.
        let Some(at) = Instant::now().checked_add(timeout) else {
            return Self::NONE;
        };
        let mut state = lock(&timer.state);
        let id = state.next;
        state.next += 1;
        let first = state
            .due
            .first_key_value()
            .is_none_or(|(k, _)| (at, id) < *k);
        state.due.insert((at, id), token);
        if !state.running {
            state.running = true;
            #[allow(
                clippy::expect_used,
                reason = "as std::thread::spawn: a thread that cannot start is out of resources"
            )]
            thread::Builder::new()
                .name("deadlines".into())
                .spawn(|| TIMER.run())
                .expect("spawning a thread");
        } else if first {
            timer.changed.notify_one();
        }
        Self {
            due: Some((at, id)),
            request: None,
        }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        if let Some(key) = self.due.take() {
            lock(&TIMER.state).due.remove(&key);
        }
    }
}

#[derive(Default)]
struct Timer {
    state: Mutex<TimerState>,
    changed: Condvar,
}

#[derive(Default)]
struct TimerState {
    due: BTreeMap<(Instant, u64), CancellationToken>,
    next: u64,
    running: bool,
}

static TIMER: LazyLock<Timer> = LazyLock::new(Timer::default);

impl Timer {
    fn run(&self) {
        let mut state = lock(&self.state);
        loop {
            let now = Instant::now();
            while let Some(entry) = state.due.first_entry() {
                if entry.key().0 > now {
                    break;
                }
                entry.remove().cancel();
            }
            state = match state.due.first_key_value() {
                Some(((at, _), _)) => {
                    let wait = at.saturating_duration_since(now);
                    self.changed
                        .wait_timeout(state, wait)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .changed
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn deadlines_cancel_in_time_order_and_not_when_dropped() {
        let late = CancellationToken::new();
        let early = CancellationToken::new();
        let dropped = CancellationToken::new();
        let _late = Deadline::after(Duration::from_millis(400), late.clone());
        let _early = Deadline::after(Duration::from_millis(50), early.clone());
        drop(Deadline::after(Duration::from_millis(10), dropped.clone()));
        let start = Instant::now();
        while !early.is_cancelled() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "early never cancelled"
            );
            thread::yield_now();
        }
        assert!(!late.is_cancelled());
        while !late.is_cancelled() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "late never cancelled"
            );
            thread::yield_now();
        }
        assert!(start.elapsed() >= Duration::from_millis(300));
        assert!(!dropped.is_cancelled());
        let _never = Deadline::after(Duration::MAX, CancellationToken::new());
    }

    #[test]
    fn jobs_that_block_do_not_hold_up_others() {
        let (done_tx, done_rx) = mpsc::channel();
        // Jobs that all block until the last one starts: a job waiting for a thread would
        // hold them all up.
        let gate = std::sync::Arc::new((Mutex::new(0usize), Condvar::new()));
        for _ in 0..50 {
            let gate = std::sync::Arc::clone(&gate);
            let done = done_tx.clone();
            run_deep(move || {
                let (count, all) = &*gate;
                let mut n = count.lock().unwrap();
                *n += 1;
                all.notify_all();
                let (_n, wait) = all
                    .wait_timeout_while(n, Duration::from_secs(5), |n| *n < 50)
                    .unwrap();
                let _ = done.send(!wait.timed_out());
            });
        }
        for _ in 0..50 {
            assert_eq!(done_rx.recv_timeout(Duration::from_secs(10)), Ok(true));
        }
    }

    #[test]
    fn a_job_runs_on_the_thread_that_waited_least() {
        // A pool of its own, so that other tests' jobs don't take its threads.
        let pool: &'static Pool = Box::leak(Box::default());
        let (tx, rx) = mpsc::channel();
        // Three threads at once, then waiting.
        let gate = std::sync::Arc::new(std::sync::Barrier::new(3));
        for _ in 0..3 {
            let (gate, tx) = (std::sync::Arc::clone(&gate), tx.clone());
            run_in(pool, move || {
                gate.wait();
                tx.send(thread::current().id()).unwrap();
            });
        }
        let first: Vec<_> = (0..3)
            .map(|_| rx.recv_timeout(Duration::from_secs(10)).unwrap())
            .collect();
        while lock(&pool.idle).len() < 3 {
            thread::yield_now();
        }
        // One job after the other: each on the thread that ran the one before.
        let mut ran = Vec::new();
        for _ in 0..20 {
            let tx = tx.clone();
            run_in(pool, move || tx.send(thread::current().id()).unwrap());
            ran.push(rx.recv_timeout(Duration::from_secs(10)).unwrap());
            while lock(&pool.idle).len() < 3 {
                thread::yield_now();
            }
        }
        assert!(first.contains(&ran[0]));
        assert!(ran.iter().all(|t| *t == ran[0]), "{ran:?}");
    }

    #[test]
    fn jobs_have_a_deep_stack() {
        fn depth(n: u32) -> u32 {
            let pad = std::hint::black_box([0u8; 1024]);
            if n == 0 {
                u32::from(pad[0])
            } else {
                depth(n - 1) + 1
            }
        }
        let (tx, rx) = mpsc::channel();
        // 16 MB of stack, more than a default thread has.
        run_deep(move || tx.send(depth(16 * 1024)).unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), 16 * 1024);
    }
}
