//! Several cores for one query (#185): a range of rows split into consecutive chunks,
//! worked by the calling thread with help from a pool, the results back in chunk order. So
//! the result is the same, in the same order, as one pass over the whole range.
//!
//! Queries have a pool of their own: on rayon's global pool, a query's chunks queued behind
//! the store's background work after writes (compaction, index rebuilds), and ran slower
//! than on the request thread alone.

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The most threads one query uses; 0 is all cores.
static QUERY_THREADS: AtomicUsize = AtomicUsize::new(0);

/// The pool queries share, made on first use with [`query_threads`] threads.
static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();

fn pool() -> Option<&'static rayon::ThreadPool> {
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(query_threads())
            .thread_name(|i| format!("tripletrail-query-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

/// Below this many rows, work stays on the calling thread: handing chunks to the pool costs
/// more than it saves. The default of [`parallel_rows`].
pub const PARALLEL_ROWS: usize = 65_536;

/// A tuning setting from the environment, read once: a whole number of at least 1, else
/// `default` (#347).
fn tuned(name: &str, default: usize) -> usize {
    setting(std::env::var(name).ok().as_deref(), default)
}

fn setting(value: Option<&str>, default: usize) -> usize {
    value
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&v| v >= 1)
        .unwrap_or(default)
}

/// The rows from which work goes to the query pool: [`PARALLEL_ROWS`], or
/// `TRIPLETRAIL_PARALLEL_ROWS` for measuring other values (#347).
pub fn parallel_rows() -> usize {
    static ROWS: OnceLock<usize> = OnceLock::new();
    *ROWS.get_or_init(|| tuned("TRIPLETRAIL_PARALLEL_ROWS", PARALLEL_ROWS))
}

/// The smallest chunk of [`chunks`]: a 16th of [`parallel_rows`], or
/// `TRIPLETRAIL_CHUNK_ROWS` (#347).
fn chunk_rows() -> usize {
    static ROWS: OnceLock<usize> = OnceLock::new();
    *ROWS.get_or_init(|| tuned("TRIPLETRAIL_CHUNK_ROWS", parallel_rows() / 16))
}

/// The chunks per thread of [`chunks_sized`]: 4, or `TRIPLETRAIL_CHUNKS_PER_THREAD` (#347).
fn chunks_per_thread() -> usize {
    static PARTS: OnceLock<usize> = OnceLock::new();
    *PARTS.get_or_init(|| tuned("TRIPLETRAIL_CHUNKS_PER_THREAD", 4))
}

/// Sets the threads of the query pool (0: as many as cores; 1: queries run on their own
/// thread only). Set it before the first query: the pool is made once, at its first use. 1
/// still turns parallel work off later. Queries share the pool, so concurrent queries don't
/// start more threads than it has.
pub fn set_query_threads(threads: usize) {
    QUERY_THREADS.store(threads, Ordering::Relaxed);
}

/// The cores this process may use, at least 1, found once (#184). The standard library's
/// `available_parallelism` reads `/proc/self/cgroup` and the cgroup's CPU quota files on
/// every call, about 4 system calls, which added up on queries of 1 to 3 ms.
pub fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// The threads one query may use, at least 1.
pub fn query_threads() -> usize {
    match QUERY_THREADS.load(Ordering::Relaxed) {
        0 => cores(),
        n => n,
    }
}

/// `f` over consecutive chunks of `0..n`, in order: one call on the whole range below
/// [`parallel_rows`] rows or with one thread, else chunks of at least a 16th of that (a few
/// per thread, so an uneven chunk doesn't hold the others up).
///
/// The calling thread works through the chunks itself, and the query pool's threads only
/// help: each takes the next chunk not yet taken, if it gets to run. When the cores are busy
/// (the store's background work after writes), the query goes at the speed of its own
/// thread instead of waiting for pool threads to be scheduled.
pub fn chunks<T: Send>(n: usize, f: impl Fn(Range<usize>) -> T + Sync) -> Vec<T> {
    chunks_sized(n, parallel_rows(), chunk_rows(), f)
}

/// [`chunks`] for rows that cost more: one call on the whole range below `parallel` rows,
/// else chunks of at least `least` rows.
pub fn chunks_sized<T: Send>(
    n: usize,
    parallel: usize,
    least: usize,
    f: impl Fn(Range<usize>) -> T + Sync,
) -> Vec<T> {
    if n < parallel || query_threads() == 1 {
        return vec![f(0..n)];
    }
    let parts = ((helpers() + 1) * chunks_per_thread())
        .min(n / least.max(1))
        .max(1);
    let size = n.div_ceil(parts);
    // Fewer parts when the last ones would be empty (50 rows in 16 parts of 4: 13 parts).
    let parts = n.div_ceil(size);
    let next = AtomicUsize::new(0);
    let done: Vec<Mutex<Option<T>>> = (0..parts).map(|_| Mutex::new(None)).collect();
    workers(parts, || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= parts {
                break;
            }
            let out = f(i * size..((i + 1) * size).min(n));
            *done[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(out);
        }
    });
    #[allow(
        clippy::expect_used,
        reason = "the scope ends once every part is taken, and a part taken is done"
    )]
    done.into_iter()
        .map(|slot| {
            slot.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .expect("every chunk is done before the scope ends")
        })
        .collect()
}

/// The query pool's threads, 0 when a query keeps to its own thread (`--query-threads 1`,
/// or no pool).
fn helpers() -> usize {
    if query_threads() == 1 {
        return 0;
    }
    pool().map_or(0, rayon::ThreadPool::current_num_threads)
}

/// `work` on the calling thread and on up to `most - 1` of the query pool's threads (#728),
/// each call's result, the caller's first. For work that takes its share itself (the next
/// stripe, chunk or row not yet taken) until none is left: a pool thread busy with another
/// query starts late and finds less, or nothing, to do, so concurrent queries share the pool
/// and start no threads of their own. With `--query-threads 1`, `work` runs once, here.
///
/// The helpers keep the caller's query memory limit (#189) and CRS setting (#564).
pub fn workers<T: Send>(most: usize, work: impl Fn() -> T + Sync) -> Vec<T> {
    let helpers = helpers().min(most.saturating_sub(1));
    if helpers == 0 {
        return vec![work()];
    }
    #[allow(clippy::expect_used, reason = "helpers() is 0 without a pool")]
    let pool = pool().expect("a pool");
    let ids = crate::bgp::query_ids();
    let strict = tripletrail_geo::strict_crs();
    let done: Vec<Mutex<Option<T>>> = (0..helpers).map(|_| Mutex::new(None)).collect();
    let (work, done_ref) = (&work, &done);
    let mine = pool.in_place_scope(|scope| {
        for slot in done_ref {
            scope.spawn(move |_| {
                let out = tripletrail_geo::with_strict_crs(strict, || {
                    crate::bgp::with_query_ids(ids, work)
                });
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(out);
            });
        }
        work()
    });
    let mut all = Vec::with_capacity(helpers + 1);
    all.push(mine);
    all.extend(
        done.into_iter()
            .filter_map(|slot| slot.into_inner().unwrap_or_else(|e| e.into_inner())),
    );
    all
}

/// `f` of each item, in order: on the query pool (see [`chunks_sized`]) in chunks of at least
/// `least` items from `parallel` items, else here. A smaller `least` for a costlier `f`.
pub fn map<T: Sync, U: Send>(
    items: &[T],
    parallel: usize,
    least: usize,
    f: impl Fn(&T) -> U + Sync,
) -> Vec<U> {
    chunks_sized(items.len(), parallel, least, |r| {
        items[r].iter().map(&f).collect::<Vec<U>>()
    })
    .into_iter()
    .flatten()
    .collect()
}

/// `v` sorted, on the query pool from [`parallel_rows`] items, else here. Unstable, so
/// for items whose equal ones can't be told apart (as `(key, row)` pairs): then the order is
/// the same with any number of threads.
pub fn sort_unstable<T: Ord + Send>(v: &mut [T]) {
    use rayon::slice::ParallelSliceMut;
    // The pool only when it is used: with one thread, none is made.
    if v.len() >= parallel_rows()
        && query_threads() > 1
        && let Some(pool) = pool()
    {
        pool.install(|| v.par_sort_unstable());
    } else {
        v.sort_unstable();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_is_found_once_and_at_least_one() {
        let n = cores();
        assert!(n >= 1);
        assert_eq!(cores(), n);
        assert_eq!(
            n,
            std::thread::available_parallelism().map_or(1, |n| n.get())
        );
    }

    #[test]
    fn chunks_cover_the_range_in_order() {
        for n in [0, 1, 100, PARALLEL_ROWS - 1, PARALLEL_ROWS, 1_000_003] {
            let parts = chunks(n, |r| r);
            let mut next = 0;
            for r in &parts {
                assert_eq!(r.start, next);
                next = r.end;
            }
            assert_eq!(next, n);
        }
        // Small ranges in chunks of one row and more: none starts past the end (#4).
        for n in [2, 50, 61, 97] {
            let parts = chunks_sized(n, 2, 1, |r| r);
            assert!(
                parts.iter().all(|r| r.start < r.end && r.end <= n),
                "{n}: {parts:?}"
            );
            assert_eq!(parts.last().map(|r| r.end), Some(n));
        }
    }

    #[test]
    fn settings_are_whole_numbers_of_at_least_one() {
        assert_eq!(setting(None, 7), 7);
        assert_eq!(setting(Some(" 16384 "), 7), 16_384);
        for bad in ["", "0", "-1", "1e4", "many"] {
            assert_eq!(setting(Some(bad), 7), 7, "{bad}");
        }
    }

    #[test]
    fn helpers_keep_the_callers_query_memory() {
        let caller = std::thread::current().id();
        let seen = crate::with_join_memory(64 << 10, || {
            chunks(1_000_003, |_| {
                // Slow enough for the helpers to take chunks too.
                std::thread::sleep(std::time::Duration::from_millis(2));
                (std::thread::current().id(), crate::join_memory())
            })
        });
        if query_threads() > 1 {
            assert!(seen.iter().any(|(t, _)| *t != caller), "no helper ran");
        }
        assert!(seen.iter().all(|&(_, l)| l == 64 << 10), "{seen:?}");
    }
}
