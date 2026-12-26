//! `tripletrail store compact` (#759, decision record 0013 §1 and §4): a closed store
//! rewritten with only the terms its quads still use.
//!
//! The dictionary only grows: a term a delete leaves unused keeps its key, and a WKT literal
//! its saved geometry. Compaction writes the next checkpoint from the live terms alone,
//! numbered by **rank**: a live term's new ordinal is the number of live terms up to and
//! including it, so the order of the keys is kept and the dictionary is copied in one pass,
//! key by key, skipping the dead ones. The quads are renumbered and sorted again into every
//! permutation by the bulk load's sorter (an id's kind is in its low bits, so a smaller
//! payload can change the order of two ids), under the memory limit.
//!
//! The result is a checkpoint of the current format, written next to the current one as any
//! checkpoint: until `CURRENT` names it, the store is as it was, and a crash leaves the old
//! checkpoint whole (the unfinished one is removed at the next open, as any stale one).
//! The log is folded in, as by any checkpoint. Term ids are not stable across a compaction
//! (DR 0013, I4): nothing outside a checkpoint holds them, and caches keyed to a checkpoint,
//! such as the saved spatial index, are built again for the new one.

use crate::dict::Dictionary;
use crate::index::{QuadIndex, Sorter};
use crate::persist;
use crate::restore;
use crate::segment::Key;
use crate::{Store, StoreError, TermId};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tripletrail_geo::sync::{LockUnpoisoned, RwLockUnpoisoned};

/// What [`Store::compact`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compacted {
    /// Terms in the dictionary before.
    pub terms_before: u64,
    /// Terms kept: those some quad uses.
    pub terms_after: u64,
    /// The quads, the same before and after.
    pub quads: u64,
    /// Bytes of the current checkpoint before (its files, the log not included).
    pub bytes_before: u64,
    /// Bytes of the new checkpoint.
    pub bytes_after: u64,
    /// How long an online compaction held the writer lock at its cutover, in milliseconds:
    /// how long writes waited for it at most.
    pub cutover_millis: u64,
}

impl Compacted {
    /// Terms dropped.
    pub fn dropped(&self) -> u64 {
        self.terms_before - self.terms_after
    }
}

/// The new ordinal of each live old one: a bit per old ordinal and, every 512 ordinals, the
/// live ones before (a `u32` per 64 bytes of bits, rather than a map of every term).
struct Ranks {
    bits: Vec<u64>,
    /// `before[b]`: live ordinals below `b * 512`.
    before: Vec<u32>,
}

const BLOCK_WORDS: usize = 8;

impl Ranks {
    fn new(bits: Vec<u64>) -> Self {
        let mut before = Vec::with_capacity(bits.len() / BLOCK_WORDS + 1);
        let mut count = 0u32;
        for block in bits.chunks(BLOCK_WORDS) {
            before.push(count);
            count += block.iter().map(|w| w.count_ones()).sum::<u32>();
        }
        Self { bits, before }
    }

    fn is_live(&self, o: usize) -> bool {
        self.bits[o / 64] & 1 << (o % 64) != 0
    }

    /// The new ordinal of the live ordinal `o`: the live ordinals up to and including it
    /// (ordinal 0 is never live, so the first live one becomes 1).
    fn rank(&self, o: usize) -> u64 {
        let word = o / 64;
        let block = word / BLOCK_WORDS;
        let mut n = u64::from(self.before[block]);
        for w in &self.bits[block * BLOCK_WORDS..word] {
            n += u64::from(w.count_ones());
        }
        let mask = if o % 64 == 63 {
            u64::MAX
        } else {
            (1u64 << (o % 64 + 1)) - 1
        };
        n + u64::from((self.bits[word] & mask).count_ones())
    }

    /// The live ordinal whose new ordinal is `n` (1 for the first live one): the inverse of
    /// [`Ranks::rank`], found by a binary search over the blocks and a scan of one.
    fn select(&self, n: u64) -> usize {
        let n = n as u32;
        // The last block with fewer live ordinals before it than `n`.
        let block = self.before.partition_point(|&b| b < n) - 1;
        let mut left = n - self.before[block];
        let mut word = block * BLOCK_WORDS;
        loop {
            let ones = self.bits[word].count_ones();
            if left <= ones {
                break;
            }
            left -= ones;
            word += 1;
        }
        let mut w = self.bits[word];
        for _ in 1..left {
            w &= w - 1;
        }
        word * 64 + w.trailing_zeros() as usize
    }

    /// `id` renumbered: a dictionary id by the rank of its ordinal, any other as it is.
    fn id(&self, id: u64) -> u64 {
        let t = TermId(id);
        if !t.is_dictionary() {
            return id;
        }
        TermId::new(t.kind(), self.rank(t.payload() as usize)).0
    }
}

/// Bytes of the files in `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

impl Store {
    /// Rewrites the closed store in `dir` with only the terms its quads still use (#759): the
    /// next checkpoint holds the live terms, renumbered, and the space of the dead ones is
    /// given back. The store's answers are the same. Refused while another process has the
    /// store open, while an upgrade waits for `store rollback` or `store upgrade --finish`,
    /// and for a store whose files are of an older version (`store upgrade` first). The keys
    /// kept are written to a file as they are read, not held on the heap. A store without dead terms is left as it is.
    pub fn compact(
        dir: impl AsRef<Path>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Compacted, StoreError> {
        let dir = dir.as_ref();
        if !dir.join("CURRENT").is_file() && !dir.join("FORMAT").is_file() {
            return Err(StoreError::Unsupported(format!(
                "{} is not a TripleTrail store (no FORMAT or CURRENT file)",
                dir.display()
            )));
        }
        restore::check_no_rollback(dir)?;
        // Its checkpoint is written in the formats of this build: an older store would be
        // upgraded with no restore point, which `store upgrade` keeps.
        if !Store::store_info(dir)?.up_to_date() {
            return Err(StoreError::Unsupported(format!(
                "{} is not up to date with this TripleTrail: run tripletrail store upgrade first (it keeps a restore point), then store compact",
                dir.display()
            )));
        }
        let store = Store::open(dir)?;
        store.compact_closed(progress)
    }

    /// [`Store::compact`] of this store, opened for it alone: it cannot be used afterwards
    /// (its writer is closed), as its data in memory is that of the old checkpoint.
    fn compact_closed(self, progress: &mut dyn FnMut(&str)) -> Result<Compacted, StoreError> {
        let inner = &self.inner;
        // Nothing but this may write any more: background merges stop first.
        inner
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        loop {
            let threads = std::mem::take(&mut *inner.merge_threads.lock_unpoisoned());
            if threads.is_empty() {
                break;
            }
            for thread in threads {
                let _ = thread.join();
            }
        }
        let mut writer = self.lock_writer()?;
        let Some(disk) = writer.as_mut() else {
            return Err(StoreError::Unsupported(
                "only a store on disk can be compacted".into(),
            ));
        };
        self.wait_verified()?;
        let (old_dir, _) = persist::generation_paths(disk.dir(), disk.generation());
        let bytes_before = dir_bytes(&old_dir);
        let data = inner.d();
        let mut quads = data.quads.read_unpoisoned().clone();
        quads.spill = Some(Arc::clone(&disk.spill));
        quads.compact();
        let dict = data.dict.read_unpoisoned();
        let Some(renumbered) = renumber(&dict, &quads, &disk.spill, bytes_before, None, progress)?
        else {
            let report = counted(&dict, &quads, bytes_before);
            drop(dict);
            writer.take();
            return Ok(report);
        };
        drop(quads);
        let Renumbered {
            ranks,
            kept,
            index,
            mut report,
        } = renumbered;
        progress("writing the new checkpoint");
        {
            // The geometries of the kept terms, read by their old ordinals.
            let encode = |o: u32, out: &mut Vec<u8>| {
                data.encode_geometry(&dict, ranks.select(u64::from(o)) as u32, out)
            };
            disk.checkpoint(&kept, &index, &encode, self.render_wkt(), true)?;
        }
        let (new_dir, _) = persist::generation_paths(disk.dir(), disk.generation());
        report.bytes_after = dir_bytes(&new_dir);
        let (store_dir, generation) = (disk.dir().to_owned(), disk.generation());
        drop(dict);
        // The data in memory is the old checkpoint's: the writer goes, so nothing more is
        // written from it.
        writer.take();
        drop(writer);
        drop(self);
        persist::remove_stale_now(&store_dir, generation);
        Ok(report)
    }
}

/// The live terms renumbered by rank, and the quads with them (see [`renumber`]).
struct Renumbered {
    ranks: Ranks,
    /// The live keys, in order, streamed to a mapped file.
    kept: Dictionary,
    /// The quads renumbered and sorted again, compacted.
    index: QuadIndex,
    report: Compacted,
}

/// What [`Compacted`] says of data with no dead terms.
fn counted(dict: &Dictionary, quads: &QuadIndex, bytes: u64) -> Compacted {
    Compacted {
        terms_before: dict.len() as u64,
        terms_after: dict.len() as u64,
        quads: quads.len() as u64,
        bytes_before: bytes,
        bytes_after: bytes,
        cutover_millis: 0,
    }
}

/// The live terms of `dict` (those `quads` use) renumbered by rank, the kept keys streamed
/// to `spill`, and the quads renumbered and sorted again into every permutation under the
/// memory limit, or within `sort_memory` when given: decision record 0013 §1. `None` when no
/// term is dead.
fn renumber(
    dict: &Dictionary,
    quads: &QuadIndex,
    spill: &Arc<persist::Spill>,
    bytes_before: u64,
    sort_memory: Option<usize>,
    progress: &mut dyn FnMut(&str),
) -> Result<Option<Renumbered>, StoreError> {
    let terms = dict.len();
    progress(&format!("reading the quads of {terms} terms"));
    let mut bits = vec![0u64; terms / 64 + 1];
    let mut count = 0u64;
    for q in quads.iter() {
        count += 1;
        for id in q {
            let t = TermId(id);
            if t.is_dictionary() {
                let o = t.payload() as usize;
                if o <= terms {
                    bits[o / 64] |= 1 << (o % 64);
                }
            }
        }
    }
    let ranks = Ranks::new(bits);
    let live = if terms == 0 { 0 } else { ranks.rank(terms) };
    if live == terms as u64 {
        progress("no dead terms: the store is left as it is");
        return Ok(None);
    }
    progress(&format!(
        "keeping {live} of {terms} terms, renumbering {count} quads"
    ));
    let kept = dict.keep(
        (1..=terms).filter(|&o| ranks.is_live(o)).map(|o| o as u32),
        spill,
    )?;
    let mut sorter = match sort_memory {
        // The quads sorted in memory make every permutation at once, about three times the
        // bytes of the quads themselves (#888): so those that fit in a third of it.
        Some(bytes) => Sorter::with_cap(
            Some(Arc::clone(spill)),
            bytes / IN_MEMORY_FACTOR / std::mem::size_of::<Key>(),
        ),
        None => Sorter::new(Some(Arc::clone(spill))),
    };
    if sort_memory.is_some_and(|b| {
        (count as usize).saturating_mul(IN_MEMORY_FACTOR * std::mem::size_of::<Key>()) > b
    }) {
        progress("sorting the quads on disk, within the compaction's memory");
    }
    for q in quads.iter() {
        let k: Key = q.map(|id| ranks.id(id));
        sorter.push(k);
    }
    let mut index = QuadIndex::from_sorter(sorter, None, None);
    index.spill = Some(Arc::clone(spill));
    index.compact();
    Ok(Some(Renumbered {
        ranks,
        kept,
        index,
        report: Compacted {
            terms_before: terms as u64,
            terms_after: live,
            quads: count,
            bytes_before,
            bytes_after: bytes_before,
            cutover_millis: 0,
        },
    }))
}

/// How many times the bytes of the quads (32 each) sorting them in memory into every
/// permutation takes, roughly: 2.3 GB more heap for 28 million quads (#888).
const IN_MEMORY_FACTOR: usize = 3;

/// Reads that must not see a compaction replace the data under them (#760, decision record
/// 0013 §3): a snapshot keeps the data it was taken from, but work derived from the data
/// (an engine's spatial index, say) may look ids up in the store itself. The cutover of an
/// online compaction first waits, holding nothing back, for the reads running then to end;
/// only then does it hold new reads back, for a short time at most ([`OnlineCompaction`]'s
/// `hold`), while the last running ones end. Past that, it lets them through and tries
/// again, or gives up.
#[derive(Default)]
pub(crate) struct ReadGate {
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    /// The running reads, by the order they began in.
    running: std::collections::BTreeSet<u64>,
    /// Those of them begun in a transaction: they never wait for the writer lock.
    in_transaction: std::collections::BTreeSet<u64>,
    next: u64,
    closed: bool,
}

thread_local! {
    /// The [`Reading`]s this thread holds: a thread that holds one never waits for the gate,
    /// which would wait for that very one.
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The gates (their addresses) of the stores this thread runs a transaction of: one, or
    /// several when a transaction of one store writes to another.
    static IN_TRANSACTION: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// While it lives, the thread runs a transaction of the gate's store, so it has the writer
/// lock: a read it begins doesn't wait for the gate, which a cutover may have closed before it
/// waits for that lock.
pub(crate) struct InTransaction;

impl InTransaction {
    pub(crate) fn new(gate: &ReadGate) -> Self {
        IN_TRANSACTION.with(|t| t.borrow_mut().push(gate.address()));
        Self
    }
}

impl Drop for InTransaction {
    fn drop(&mut self) {
        IN_TRANSACTION.with(|t| t.borrow_mut().pop());
    }
}

impl ReadGate {
    fn address(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    /// Whether this thread runs a transaction of the gate's store, and so holds its writer lock.
    pub(crate) fn in_transaction(&self) -> bool {
        IN_TRANSACTION.with(|t| t.borrow().contains(&self.address()))
    }

    /// Waits for a change, `left` at most (or for as long as it takes).
    fn wait<'a>(
        &self,
        state: std::sync::MutexGuard<'a, GateState>,
        left: Option<Duration>,
    ) -> std::sync::MutexGuard<'a, GateState> {
        match left {
            None => self
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Some(left) => {
                self.changed
                    .wait_timeout(state, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0
            }
        }
    }

    /// A read begins: its ticket.
    fn enter(&self) -> u64 {
        let mut state = self.state.lock_unpoisoned();
        let in_transaction = self.in_transaction();
        if HELD.with(|h| h.get()) == 0 && !in_transaction {
            while state.closed {
                state = self.wait(state, None);
            }
        }
        let ticket = state.next;
        state.next += 1;
        state.running.insert(ticket);
        if in_transaction {
            state.in_transaction.insert(ticket);
        }
        ticket
    }

    fn leave(&self, ticket: u64) {
        let mut state = self.state.lock_unpoisoned();
        state.running.remove(&ticket);
        state.in_transaction.remove(&ticket);
        self.changed.notify_all();
    }

    /// Waits, holding no read back, until the reads running now have ended (reads that
    /// begin meanwhile may go on): false past `deadline`.
    fn wait_for_running(&self, deadline: Instant) -> bool {
        let mut state = self.state.lock_unpoisoned();
        let now = state.next;
        while state.running.first().is_some_and(|&t| t < now) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self.wait(state, Some(left));
        }
        true
    }

    /// Holds new reads back and waits until `deadline` at most for those running to end, or
    /// with `but_in_transactions` only for those not begun in a transaction: true once none
    /// runs (the gate stays closed until [`ReadGate::open`]), false (and open again) past it.
    fn close(&self, but_in_transactions: bool, deadline: Instant) -> bool {
        let mut state = self.state.lock_unpoisoned();
        state.closed = true;
        let others = |state: &GateState| match but_in_transactions {
            true => state.running.len() > state.in_transaction.len(),
            false => !state.running.is_empty(),
        };
        while others(&state) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.closed = false;
                self.changed.notify_all();
                return false;
            }
            state = self.wait(state, Some(left));
        }
        true
    }

    fn open(&self) {
        self.state.lock_unpoisoned().closed = false;
        self.changed.notify_all();
    }
}

/// Opens the gate again when dropped.
struct Reopen<'a>(&'a ReadGate);

impl Drop for Reopen<'_> {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// A read of a store that a compaction does not replace the data under (see
/// [`Store::reading`]); the read ends when it is dropped.
pub struct Reading {
    inner: Arc<crate::Inner>,
    thread: std::thread::ThreadId,
    ticket: u64,
}

impl Drop for Reading {
    fn drop(&mut self) {
        if std::thread::current().id() == self.thread {
            HELD.with(|h| h.set(h.get().saturating_sub(1)));
        }
        self.inner.gate.leave(self.ticket);
    }
}

/// How an online compaction ([`Store::compact_online`]) goes about it; the defaults are those
/// of decision record 0013.
#[derive(Clone, Debug)]
pub struct OnlineCompaction {
    /// How long the cutover may wait, in all, for running reads ([`Store::reading`]) to end
    /// and for the writer lock, before it gives up; reads go on meanwhile.
    pub drain: Duration,
    /// How long, at most, the cutover holds new reads back while the last running ones
    /// end, before it lets them through again and tries again, up to `holds` times.
    pub hold: Duration,
    pub holds: usize,
    /// The writes left to catch up with that the cutover applies itself, under the writer
    /// lock: transactions and bytes of log.
    pub tail_transactions: u64,
    pub tail_bytes: u64,
    /// Rounds of catching up without the lock before it gives up (writes outran it).
    pub rounds: usize,
    /// The memory the renumbered quads may take while they are sorted again (#888): past it
    /// they are sorted on disk, as a bulk load past the memory limit is. `None`: the memory
    /// limit's share, as a bulk load (`--memory-limit`), or all in memory without one.
    pub sort_memory: Option<usize>,
}

impl Default for OnlineCompaction {
    fn default() -> Self {
        Self {
            drain: Duration::from_secs(10),
            hold: Duration::from_millis(250),
            holds: 4,
            tail_transactions: 1_000,
            tail_bytes: 8 << 20,
            rounds: 3,
            sort_memory: None,
        }
    }
}

/// What [`Store::compact_online`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnlineOutcome {
    /// The data was replaced by the compacted data.
    Compacted(Compacted),
    /// There were no dead terms: nothing changed.
    NothingToDo(Compacted),
    /// It stopped and changed nothing, for this reason; it can be tried again later.
    GaveUp(String),
}

/// Why an online compaction stops, changing nothing.
struct GiveUp(String);

impl Store {
    /// A read that a compaction does not replace the data under ([`Store::compact_online`]):
    /// held by whatever looks ids of a snapshot up in the store itself rather than in the
    /// snapshot (work derived from the data, such as an engine's spatial index), for as long
    /// as it does. A compaction's cutover waits for running reads, and holds new ones back
    /// for that short moment. A thread that holds one never waits for another.
    pub fn reading(&self) -> Reading {
        let ticket = self.inner.gate.enter();
        HELD.with(|h| h.set(h.get() + 1));
        Reading {
            inner: Arc::clone(&self.inner),
            thread: std::thread::current().id(),
            ticket,
        }
    }

    /// How many times an online compaction replaced the data of this store since it opened:
    /// term ids of one epoch mean nothing in another (decision record 0013, I4).
    pub fn data_epoch(&self) -> u64 {
        self.inner.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// How long since the quads last changed (or the process began): for work that waits for
    /// an idle moment, as the automatic compaction of a server does (#760).
    pub fn idle_for(&self) -> Duration {
        Duration::from_millis(
            crate::now_ms().saturating_sub(
                self.inner
                    .last_write
                    .load(std::sync::atomic::Ordering::SeqCst),
            ),
        )
    }

    /// Quads removed by the transactions committed since the store opened: whether deletes
    /// may have left dead terms since a count of them ([`Store::dead_terms`]).
    pub fn removed_quads(&self) -> u64 {
        self.inner
            .write_counts
            .removed
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Terms in the dictionary now.
    pub fn dictionary_len(&self) -> usize {
        self.inner
            .d()
            .dict_len
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The directory of an on-disk store and the bytes of its current checkpoint's files
    /// (the log not included): what an online compaction rewrites. None for a store in
    /// memory, and while a write or a bulk load holds the writer lock: it never waits for one.
    pub fn checkpoint_size(&self) -> Option<(std::path::PathBuf, u64)> {
        let writer = match self.inner.writer.try_lock() {
            Ok(writer) => writer,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let disk = writer.as_ref()?;
        let (checkpoint, _) = persist::generation_paths(disk.dir(), disk.generation());
        Some((disk.dir().to_path_buf(), dir_bytes(&checkpoint)))
    }

    /// Whether an online compaction is running.
    pub fn is_compacting(&self) -> bool {
        self.inner
            .compacting
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Compacts this open store on disk while it serves (#760, decision record 0013 §2):
    /// the dictionary without the terms no quad uses, as [`Store::compact`] does for a closed
    /// store. The log is folded in first. The compacted data is built from a snapshot in a
    /// scratch directory beside the checkpoint, without holding up reads or writes, then
    /// caught up with the transactions logged meanwhile, and becomes the next checkpoint
    /// under the writer lock, which writes wait for only then. Snapshots keep the data they
    /// were taken from. Running [`Store::reading`]s are first waited for with nothing held
    /// back (`options.drain` at most); then new ones are held back for `options.hold` at
    /// most while the last ones end, and until the data is replaced (`on_swap` is called
    /// then, with reads held back and the writer lock held, for whatever derived from the
    /// data must be dropped). Term ids change.
    ///
    /// It gives up, changing nothing, when writes outrun it, a bulk load or another
    /// checkpoint comes in between, reads still run after `options.drain` or after
    /// `options.holds` holds, or the store closes; one compaction runs at a time.
    pub fn compact_online(
        &self,
        options: &OnlineCompaction,
        progress: &mut dyn FnMut(&str),
        on_swap: &mut dyn FnMut(),
    ) -> Result<OnlineOutcome, StoreError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.inner.read_only {
            return Err(StoreError::ReadOnly);
        }
        if self.inner.compacting.swap(true, SeqCst) {
            return Ok(OnlineOutcome::GaveUp(
                "another compaction is running".into(),
            ));
        }
        let mut scratch = None;
        let result = self.compact_online_inner(options, progress, on_swap, &mut scratch);
        if let Some(dir) = scratch {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.inner.compacting.store(false, SeqCst);
        match result {
            Ok(outcome) => Ok(outcome),
            Err(Ok(GiveUp(why))) => {
                progress(&format!("gave up: {why}"));
                Ok(OnlineOutcome::GaveUp(why))
            }
            Err(Err(e)) => Err(e),
        }
    }

    #[allow(clippy::type_complexity)]
    fn compact_online_inner(
        &self,
        options: &OnlineCompaction,
        progress: &mut dyn FnMut(&str),
        on_swap: &mut dyn FnMut(),
        scratch_dir: &mut Option<std::path::PathBuf>,
    ) -> Result<OnlineOutcome, Result<GiveUp, StoreError>> {
        use std::sync::atomic::Ordering::SeqCst;
        let inner = &self.inner;
        let stopped = || inner.closed.load(SeqCst);
        // 1. The data to compact, at a position of the log: the log folded in first, so the
        // dictionary is mapped and copied cheaply.
        let (data, quads, dir, generation, mut pos, spill, bytes_before) = {
            let mut writer = self.lock_writer().map_err(Err)?;
            let Some(disk) = writer.as_mut() else {
                return Err(Err(StoreError::Unsupported(
                    "only a store on disk can be compacted".into(),
                )));
            };
            self.wait_verified().map_err(Err)?;
            if disk.log_size() > 0 {
                self.checkpoint_writing(disk, true, false).map_err(Err)?;
            }
            let data = inner.d();
            let quads = data.quads.read_unpoisoned().clone();
            let (checkpoint, _) = persist::generation_paths(disk.dir(), disk.generation());
            (
                data,
                quads,
                disk.dir().to_owned(),
                disk.generation(),
                disk.log_size(),
                Arc::clone(&disk.spill),
                dir_bytes(&checkpoint),
            )
        };
        let mut quads = quads;
        quads.spill = Some(Arc::clone(&spill));
        quads.compact();
        // A copy: the dictionary's lock is not held while the compaction reads it (writers
        // add terms to it). Its keys are mapped, so the copy is cheap.
        let dict = data.dict.read_unpoisoned().clone();
        let render_wkt = self.render_wkt();
        let Some(renumbered) = renumber(
            &dict,
            &quads,
            &spill,
            bytes_before,
            options.sort_memory,
            progress,
        )
        .map_err(Err)?
        else {
            return Ok(OnlineOutcome::NothingToDo(counted(
                &dict,
                &quads,
                bytes_before,
            )));
        };
        drop(quads);
        let Renumbered {
            ranks,
            kept,
            index,
            mut report,
        } = renumbered;
        if stopped() {
            return Err(Ok(GiveUp("the store closed".into())));
        }
        progress("writing the compacted data");
        let target = persist::scratch_dir(&dir, generation);
        *scratch_dir = Some(target.clone());
        let mut scratch = {
            let encode = |o: u32, out: &mut Vec<u8>| {
                data.encode_geometry(&dict, ranks.select(u64::from(o)) as u32, out)
            };
            persist::write_scratch(&target, &kept, &index, &encode, render_wkt).map_err(Err)?
        };
        drop((kept, index, ranks, dict));
        let (sdict, squads, saved) = persist::read_scratch(&mut scratch).map_err(Err)?;
        // The compacted data, as a store in memory that the writes logged meanwhile are
        // applied to.
        let caught = Store::from_parts(sdict, squads, None, saved, false, true);
        caught.inner.background_merges.store(false, SeqCst);
        caught.inner.render_wkt.store(render_wkt, SeqCst);
        caught.inner.d().dict_write().note_compact(render_wkt);
        // 2. Catching up without the lock, while the tail shrinks.
        let mut round = 0;
        loop {
            if stopped() {
                return Err(Ok(GiveUp("the store closed".into())));
            }
            let (transactions, bytes) = catch_up(&caught, &dir, generation, &mut pos)?;
            if transactions <= options.tail_transactions && bytes <= options.tail_bytes {
                break;
            }
            round += 1;
            if round >= options.rounds {
                return Err(Ok(GiveUp(format!(
                    "writes outran it ({transactions} transactions in the last round)"
                ))));
            }
            progress(&format!(
                "caught up with {transactions} transactions written meanwhile"
            ));
        }
        // 3. The cutover. First, holding nothing back, it waits for the reads running then
        // to end. Then it holds new reads back for `hold` at most while the last ones end,
        // and only then takes the writer lock: a request that writes is a read too, from
        // before it waits for that lock (an update's WHERE), so with the lock held it would
        // never end (#1616). Reads begun in a transaction pass the closed gate, and writers
        // that follow each other always have one, so those are waited for with the lock, when
        // no other can begin. Past `hold`, it lets the reads through and tries again.
        progress("replacing the data");
        let deadline = Instant::now() + options.drain;
        let mut tries = 0;
        let (_gate, mut writer, locked) = loop {
            if !inner.gate.wait_for_running(deadline) {
                return Err(Ok(GiveUp(format!(
                    "reads still ran after {} s",
                    options.drain.as_secs()
                ))));
            }
            let until = Instant::now() + options.hold;
            let mut long_write = false;
            if inner.gate.close(true, until) {
                let gate = Reopen(&inner.gate);
                let held = Instant::now();
                match self.lock_writer_until(until).map_err(Err)? {
                    Some(writer) if inner.gate.close(false, until) => break (gate, writer, held),
                    Some(_) => {}
                    None => long_write = true,
                }
            }
            tries += 1;
            if tries >= options.holds.max(1) {
                return Err(Ok(GiveUp(format!(
                    "{} after {tries} waits of {} ms",
                    if long_write {
                        "a write still held the store"
                    } else {
                        "reads still ran"
                    },
                    options.hold.as_millis()
                ))));
            }
            // A long write that is no read: waited for without holding reads back.
            if long_write && self.lock_writer_until(deadline).map_err(Err)?.is_none() {
                return Err(Ok(GiveUp(format!(
                    "writes held the store for {} s",
                    options.drain.as_secs()
                ))));
            }
        };
        let Some(disk) = writer.as_mut() else {
            return Err(Ok(GiveUp("the store closed".into())));
        };
        if disk.generation() != generation {
            return Err(Ok(GiveUp(
                "a checkpoint was written meanwhile (a bulk load, a backup)".into(),
            )));
        }
        catch_up(&caught, &dir, generation, &mut pos)?;
        if pos != disk.log_size() {
            return Err(Ok(GiveUp("the log could not be read to its end".into())));
        }
        // The caught-up data becomes the store's, written as the next checkpoint and then
        // mapped from it, as a checkpoint does with the data it writes.
        let new = caught.inner.d_full();
        {
            let mut cquads = new.quads.read_unpoisoned().clone();
            cquads.spill = Some(Arc::clone(&disk.spill));
            cquads.compact();
            {
                let cdict = new.dict.read_unpoisoned();
                let encode = |o: u32, out: &mut Vec<u8>| new.encode_geometry(&cdict, o, out);
                disk.checkpoint_from(&cdict, &cquads, &encode, render_wkt, &scratch)
                    .map_err(Err)?;
            }
            *new.quads.write_unpoisoned() = cquads;
        }
        match disk.mapped() {
            Ok((pieces, segments)) => {
                let mut dict = new.dict_write();
                dict.replace_saved(pieces);
                dict.note_compact(render_wkt);
                new.quads.write_unpoisoned().use_saved(segments);
            }
            Err(e) => {
                eprintln!("tripletrail-store: compacted checkpoint written but not mapped: {e}")
            }
        }
        let epoch = inner.epoch.load(SeqCst) + 1;
        new.epoch.store(epoch, SeqCst);
        {
            // Under the old data's quads lock, as every change of the generation: a snapshot
            // reads the generation under the lock of the quads it takes (see
            // `Store::snapshot`).
            let old = inner.d();
            let _quads = old.quads.write_unpoisoned();
            inner.data.store(new);
            inner.generation.fetch_add(1, SeqCst);
            inner.epoch.store(epoch, SeqCst);
            // What commits changed is in the old ids (decision record 0013 I3).
            inner.touched.lock_unpoisoned().clear();
        }
        on_swap();
        drop(_gate);
        let (checkpoint, _) = persist::generation_paths(disk.dir(), disk.generation());
        report.bytes_after = dir_bytes(&checkpoint);
        let hooks = inner.checkpoint_hooks.lock_unpoisoned().clone();
        if let Some((path, key)) = crate::clean_checkpoint(disk).filter(|_| !hooks.is_empty()) {
            for hook in hooks {
                hook(self, &path, key);
            }
        }
        drop(writer);
        report.cutover_millis = u64::try_from(locked.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(OnlineOutcome::Compacted(report))
    }
}

/// Applies to `caught` the transactions of log `generation` of the store in `dir` from byte
/// `pos` on, moving `pos` past them: how many, and their bytes. A bulk load in the log, or
/// a log gone, gives up.
///
/// The log is read twice, a piece at a time: for where its complete transactions end, then
/// for their changes, applied in batches (#1597). Held in memory as decoded quads they took
/// about ten times their size in the log.
fn catch_up(
    caught: &Store,
    dir: &Path,
    generation: u64,
    pos: &mut u64,
) -> Result<(u64, u64), Result<GiveUp, StoreError>> {
    use std::io::{BufReader, Read, Seek, SeekFrom};
    let failed = |e: std::io::Error| Err(StoreError::from(e));
    let Some(mut log) = persist::log_from(dir, generation, *pos).map_err(failed)? else {
        return Err(Ok(GiveUp("the log was retired meanwhile".into())));
    };
    let mut scan = persist::LogScan::default();
    let mut piece = Vec::with_capacity(1 << 20);
    loop {
        piece.clear();
        let part = &mut log.by_ref().take(1 << 20);
        if part.read_to_end(&mut piece).map_err(failed)? == 0 {
            break;
        }
        scan.feed(&piece).map_err(Err)?;
        if scan.load() {
            return Err(Ok(GiveUp("a bulk load came in between".into())));
        }
    }
    drop(piece);
    log.seek(SeekFrom::Start(*pos)).map_err(failed)?;
    let changes = crate::log_changes(
        BufReader::with_capacity(1 << 20, log.take(scan.complete())),
        0,
    );
    caught.replay_changes(changes).map_err(Err)?;
    *pos += scan.complete();
    Ok((scan.transactions(), scan.complete()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_count_the_live_ordinals_up_to_each() {
        let live = [1usize, 2, 63, 64, 65, 511, 512, 513, 1000, 4095];
        let mut bits = vec![0u64; 4096 / 64 + 1];
        for &o in &live {
            bits[o / 64] |= 1 << (o % 64);
        }
        let ranks = Ranks::new(bits);
        for (i, &o) in live.iter().enumerate() {
            assert!(ranks.is_live(o));
            assert_eq!(ranks.rank(o), i as u64 + 1, "{o}");
            assert_eq!(ranks.select(i as u64 + 1), o, "{o}");
        }
        assert!(!ranks.is_live(3));
    }
}
