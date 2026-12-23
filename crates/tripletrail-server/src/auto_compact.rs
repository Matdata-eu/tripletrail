//! Compacting the dictionary of a dataset by itself (#760, decision record 0013 §5 and §6):
//! at an idle moment, the server counts the terms no quad uses any more (when a delete
//! happened since the last count and the dictionary grew by 5 % or more, or 5 % of the quads
//! were removed), and when they pass the
//! threshold, compacts the dataset online, as `POST /$/compact/{ds}` does, inside the
//! schedule window if one is set. One compaction runs per server at a time.

use crate::State;
use crate::admin::Entry;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};
use tripletrail::geo::sync::{LockUnpoisoned, RwLockUnpoisoned};
use tripletrail::store::{Dataset, DeadTerms};

/// `serve`'s options for it (`--auto-compact`, `--auto-compact-share`,
/// `--auto-compact-bytes`, `--auto-compact-window`).
#[derive(Clone, Debug)]
pub struct Options {
    /// Off: datasets are compacted only by `POST /$/compact/{ds}` or `store compact`.
    pub enabled: bool,
    /// The share of the dictionary's terms that must be dead, from 0 to 1.
    pub min_share: f64,
    /// And the bytes their keys and geometries take, at least.
    pub min_bytes: u64,
    /// Only inside this window of the day, in the server's local time; `None`: at any idle
    /// moment.
    pub window: Option<Window>,
    /// How long a dataset must go without writes to count as idle.
    pub idle: Duration,
    /// How often the datasets are looked at.
    pub every: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: true,
            min_share: 0.25,
            min_bytes: 64 << 20,
            window: None,
            idle: Duration::from_secs(60),
            every: Duration::from_secs(60),
        }
    }
}

/// A window of the day, `HH:MM-HH:MM`, in minutes since midnight; across midnight when it
/// ends before it starts (`22:00-06:00`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub from: u32,
    pub to: u32,
}

impl Window {
    /// `HH:MM-HH:MM`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("not a window of the day: {text:?} (as 01:00-05:00)");
        let minutes = |t: &str| -> Option<u32> {
            let (h, m) = t.trim().split_once(':')?;
            let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
            (h < 24 && m < 60 || h == 24 && m == 0).then_some(h * 60 + m)
        };
        let (from, to) = text.split_once('-').ok_or_else(bad)?;
        let (from, to) = (minutes(from).ok_or_else(bad)?, minutes(to).ok_or_else(bad)?);
        if from == to {
            return Err(bad());
        }
        Ok(Self { from, to })
    }

    /// Whether `minute` of the day is inside it.
    pub fn contains(self, minute: u32) -> bool {
        if self.from < self.to {
            (self.from..self.to).contains(&minute)
        } else {
            minute >= self.from || minute < self.to
        }
    }
}

/// The minute of the day now, in the server's local time (UTC where it is not known): what
/// [`Options::window`] is compared with.
pub fn local_minute() -> u32 {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    #[cfg(unix)]
    {
        let t = now as libc::time_t;
        // SAFETY: `localtime_r` writes only to `tm`, which lives through the call.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&raw const t, &raw mut tm) }.is_null() {
            return (tm.tm_hour * 60 + tm.tm_min) as u32;
        }
    }
    ((now / 60) % (24 * 60)) as u32
}

/// The bytes free for this process on the file system of `dir`; `None` where not known.
pub(crate) fn free_bytes(dir: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statvfs` writes only to `s`, which lives through the call; `path` is a
        // NUL-terminated string.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &raw mut s) } != 0 {
            return None;
        }
        #[allow(clippy::useless_conversion)]
        return Some(u64::from(s.f_bavail).saturating_mul(u64::from(s.f_frsize)));
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// The last count of a dataset's dead terms.
#[derive(Clone, Debug)]
pub(crate) struct Count {
    pub(crate) dead: DeadTerms,
    pub(crate) at: SystemTime,
    /// The dictionary's terms, the quads, and the quads removed since the store opened, then.
    dict_len: usize,
    quads: usize,
    removed: u64,
    /// The store's data epoch then: a compaction makes the count stale.
    epoch: u64,
}

impl Count {
    /// The share of dead terms, from 0 to 1.
    pub(crate) fn share(&self) -> f64 {
        if self.dead.terms == 0 {
            0.0
        } else {
            self.dead.dead as f64 / self.dead.terms as f64
        }
    }

    /// The bytes the dead terms take.
    pub(crate) fn bytes(&self) -> u64 {
        self.dead.key_bytes + self.dead.geometry_bytes
    }
}

/// A dataset's compactions, kept with it, for `/$/stats` and `/$/metrics`.
#[derive(Default)]
pub(crate) struct DatasetState {
    pub(crate) count: Mutex<Option<Count>>,
    /// Not before this instant does it try again after it gave up or skipped.
    retry_after: Mutex<Option<Instant>>,
    pub(crate) runs: AtomicU64,
    pub(crate) gave_up: AtomicU64,
    pub(crate) skipped: AtomicU64,
    pub(crate) bytes_freed: AtomicU64,
    pub(crate) nanos: AtomicU64,
    pub(crate) last_cutover_millis: AtomicU64,
}

/// The server's one compaction at a time.
#[derive(Clone, Default)]
pub(crate) struct Running(Arc<AtomicBool>);

impl Running {
    /// Takes the turn, or None when a compaction runs.
    pub(crate) fn take(&self) -> Option<Turn> {
        (!self.0.swap(true, Ordering::SeqCst)).then(|| Turn(Arc::clone(&self.0)))
    }
}

/// The turn of one compaction; the next may run once it is dropped.
pub(crate) struct Turn(Arc<AtomicBool>);

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// The memory an online compaction of a dataset with the memory quota `max_memory` may sort
/// its quads in (#888): a quarter of the quota or of `--memory-limit`, the lower, or without
/// either a quarter of the machine's memory (or its cgroup limit), as the facet indexes; past
/// it the quads are sorted on disk.
pub(crate) fn sort_memory(max_memory: Option<u64>) -> Option<usize> {
    crate::facet_index::budget(max_memory)
}

/// Runs an online compaction of `entry`, its sort within `sort_memory` ([`sort_memory`]),
/// and notes it in its state: what it did.
pub(crate) fn run(
    entry: &Entry,
    sort_memory: Option<usize>,
) -> Result<tripletrail::store::OnlineOutcome, tripletrail::Error> {
    let started = Instant::now();
    let outcome = entry.engine.compact(
        &tripletrail::store::OnlineCompaction {
            sort_memory,
            ..Default::default()
        },
        &mut |line| eprintln!("compact {}: {line}", entry.name),
    )?;
    entry.compaction.nanos.fetch_add(
        u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    note(entry, &outcome);
    Ok(outcome)
}

/// Notes what a compaction of `entry` did in its state.
fn note(entry: &Entry, outcome: &tripletrail::store::OnlineOutcome) {
    use tripletrail::store::OnlineOutcome;
    let s = &entry.compaction;
    match outcome {
        OnlineOutcome::Compacted(c) => {
            // The fresh count first: a reader that sees the new `runs` (Acquire, as
            // `/$/stats` reads it before the count) then sees the count it left (#1519).
            fresh_count(entry, c.terms_after);
            s.bytes_freed.fetch_add(
                c.bytes_before.saturating_sub(c.bytes_after),
                Ordering::Relaxed,
            );
            s.last_cutover_millis
                .store(c.cutover_millis, Ordering::Relaxed);
            s.runs.fetch_add(1, Ordering::Release);
        }
        // The count was stale (terms in use again): it now says so, rather than starting
        // the same compaction every ten intervals until a delete makes it count again.
        OnlineOutcome::NothingToDo(c) => fresh_count(entry, c.terms_after),
        OnlineOutcome::GaveUp(_) => {
            s.gave_up.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Notes that `entry` has no dead terms of its `terms` now: after a compaction, or one that
/// found nothing to do.
fn fresh_count(entry: &Entry, terms: u64) {
    if let Dataset::TripleTrail(store) = entry.engine.store() {
        *entry.compaction.count.lock_unpoisoned() = Some(Count {
            dead: DeadTerms {
                terms,
                ..DeadTerms::default()
            },
            at: SystemTime::now(),
            dict_len: store.dictionary_len(),
            quads: store.len(),
            removed: store.removed_quads(),
            epoch: store.data_epoch(),
        });
    }
}

/// Starts the thread that looks at the datasets every [`Options::every`], until the server
/// stops.
pub(crate) fn watch(state: Weak<State>) {
    let spawned = std::thread::Builder::new()
        .name("tripletrail-auto-compact".into())
        .spawn(move || {
            loop {
                let every = match state.upgrade() {
                    Some(s) => s.options.auto_compact.every,
                    None => return,
                };
                // In short steps, so that a server that stops is not held up.
                let until = Instant::now() + every;
                while Instant::now() < until {
                    std::thread::sleep(every.min(Duration::from_millis(200)));
                    match state.upgrade() {
                        Some(s) if !s.stopping.load(Ordering::Relaxed) => {}
                        _ => return,
                    }
                }
                let Some(state) = state.upgrade() else { return };
                let entries: Vec<Arc<Entry>> = state
                    .registry
                    .read_unpoisoned()
                    .datasets
                    .values()
                    .cloned()
                    .collect();
                for entry in entries {
                    if state.stopping.load(Ordering::Relaxed) {
                        return;
                    }
                    look_at(&state, &entry);
                }
            }
        });
    if let Err(e) = spawned {
        eprintln!("no automatic compaction: {e}");
    }
}

/// Counts the dead terms of `entry` when it is due, and compacts it when they pass the
/// threshold.
fn look_at(state: &State, entry: &Entry) {
    let options = &state.options.auto_compact;
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        return;
    };
    if !store.is_persistent() || store.is_read_only() || is_follower(state, &entry.name) {
        return;
    }
    if store.idle_for() < options.idle || store.is_compacting() {
        return;
    }
    let s = &entry.compaction;
    if s.retry_after
        .lock_unpoisoned()
        .is_some_and(|at| Instant::now() < at)
    {
        return;
    }
    // 1. The count, when the last one is stale.
    let due = match &*s.count.lock_unpoisoned() {
        None => true,
        Some(c) => {
            let removed = store.removed_quads().saturating_sub(c.removed);
            c.epoch != store.data_epoch()
                || removed > 0
                    && (store.dictionary_len() as f64 >= c.dict_len as f64 * 1.05
                        || removed as f64 >= c.quads as f64 * 0.05)
        }
    };
    if due {
        let (dict_len, quads, removed, epoch) = (
            store.dictionary_len(),
            store.len(),
            store.removed_quads(),
            store.data_epoch(),
        );
        let started = Instant::now();
        // Cancelled by a write (or the server stopping).
        let cancelled =
            || store.idle_for() < started.elapsed() || state.stopping.load(Ordering::Relaxed);
        let Some(dead) = store.dead_terms(&cancelled) else {
            return;
        };
        *s.count.lock_unpoisoned() = Some(Count {
            dead,
            at: SystemTime::now(),
            dict_len,
            quads,
            removed,
            epoch,
        });
    }
    // 2. Whether to compact.
    let Some(count) = s.count.lock_unpoisoned().clone() else {
        return;
    };
    if count.dead.dead == 0
        || count.share() < options.min_share
        || count.bytes() < options.min_bytes
    {
        return;
    }
    if options.window.is_some_and(|w| !w.contains(local_minute())) {
        return;
    }
    let retry_later = || {
        *s.retry_after.lock_unpoisoned() = Some(Instant::now() + options.every * 10);
    };
    // Not while a write or a bulk load holds the writer lock: the other datasets' turn would
    // wait for it (and a load is no idle moment).
    let Some((dir, bytes)) = store.checkpoint_size() else {
        return;
    };
    let needed = bytes.saturating_sub(count.bytes()).saturating_mul(6) / 5;
    if let Some(free) = free_bytes(&dir)
        && free < needed
    {
        s.skipped.fetch_add(1, Ordering::Relaxed);
        eprintln!(
            "automatic compaction of dataset {} skipped: {} free on disk, it needs {}",
            entry.name,
            tripletrail::store::bytes_text(free),
            tripletrail::store::bytes_text(needed),
        );
        retry_later();
        return;
    }
    let Some(_turn) = state.compaction.take() else {
        return;
    };
    eprintln!(
        "automatic compaction of dataset {}: {} of {} terms dead ({})",
        entry.name,
        count.dead.dead,
        count.dead.terms,
        tripletrail::store::bytes_text(count.bytes()),
    );
    let task = state.tasks.start("Compact", &entry.name);
    let quota = crate::limits::Limits::of(state, &entry.name).max_memory;
    let done = run(entry, sort_memory(quota));
    let (success, line) = match &done {
        Ok(outcome) => crate::admin::compact_outcome(&entry.name, outcome.clone()),
        Err(e) => (
            false,
            format!("compaction of dataset {} failed: {e}", entry.name),
        ),
    };
    eprintln!("automatic {line}");
    if !matches!(done, Ok(tripletrail::store::OnlineOutcome::Compacted(_))) {
        retry_later();
    }
    let quads = entry.engine.store().len().ok().map(|n| n as u64);
    crate::admin::finish_task(&task, success, line, quads);
}

#[cfg(feature = "replication")]
fn is_follower(state: &State, name: &str) -> bool {
    crate::replication::is_follower(state, name)
}

#[cfg(not(feature = "replication"))]
fn is_follower(_: &State, _: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_may_run_across_midnight() {
        let night = Window::parse("22:00-06:00").unwrap();
        assert!(night.contains(23 * 60));
        assert!(night.contains(5 * 60 + 59));
        assert!(!night.contains(6 * 60));
        assert!(!night.contains(12 * 60));
        let day = Window::parse("01:30-05:00").unwrap();
        assert!(day.contains(90));
        assert!(!day.contains(89));
        assert!(!day.contains(300));
        for bad in ["", "1-2", "25:00-01:00", "01:00-01:00", "01:00"] {
            assert!(Window::parse(bad).is_err(), "{bad}");
        }
    }

    /// A finished compaction stores its fresh dead-term count before it counts the run, so
    /// that `/$/stats` never shows the run with the old count (#1519). The count's lock is
    /// held here while the compaction is noted: the run must not show until it is let go.
    #[test]
    fn a_compaction_counts_its_run_only_after_its_fresh_count() {
        let entry = Arc::new(Entry::new(
            "kg".to_owned(),
            tripletrail::Engine::new_tripletrail(),
            None,
            crate::admin::Mode::ReadWrite,
        ));
        let old = || Count {
            dead: DeadTerms {
                terms: 300,
                dead: 200,
                ..DeadTerms::default()
            },
            at: SystemTime::now(),
            dict_len: 300,
            quads: 0,
            removed: 0,
            epoch: 0,
        };
        *entry.compaction.count.lock_unpoisoned() = Some(old());
        let held = entry.compaction.count.lock_unpoisoned();
        let noting = std::thread::spawn({
            let entry = Arc::clone(&entry);
            move || {
                note(
                    &entry,
                    &tripletrail::store::OnlineOutcome::Compacted(tripletrail::store::Compacted {
                        terms_before: 300,
                        terms_after: 100,
                        ..Default::default()
                    }),
                );
            }
        });
        // Long enough for a run counted first to show: it must not.
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            assert_eq!(entry.compaction.runs.load(Ordering::Acquire), 0);
            std::thread::yield_now();
        }
        drop(held);
        noting.join().unwrap();
        assert_eq!(entry.compaction.runs.load(Ordering::Acquire), 1);
        let count = entry.compaction.count.lock_unpoisoned().clone().unwrap();
        assert_eq!((count.dead.dead, count.dead.terms), (0, 100));
    }
}
