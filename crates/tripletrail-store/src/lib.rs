//! An RDF quad store built for spatial and routing workloads.
//!
//! - Terms get **64-bit ids** from a dictionary; canonical `xsd:integer` and `xsd:boolean`
//!   literals are stored inside the id. Ids are dense, so derived structures (spatial index,
//!   routing graphs) can index arrays by them.
//! - Quads are kept in **eight sorted, compressed permutations** (SPOG, POSG, OSPG, GSPO, GPOS,
//!   GOSP, and PSOG / GPSO for predicate scans sorted by subject), so every triple pattern is
//!   one range scan. Writes go to a small sorted delta that
//!   is folded into new segments now and then.
//! - **Geometry literals are parsed once**, when they are first stored, and kept by term id.
//! - [`Snapshot`] implements [`spareval::QueryableDataset`], so the same SPARQL evaluator,
//!   custom functions and SERVICE handlers run on it as on Oxigraph's store.
//! - On disk, a store is a checkpoint (dictionary plus segments) and a write-ahead log of
//!   the transactions since; see [`Store::open`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// What a library crate has to say goes through `tripletrail_geo::messages` (#2238).
#![cfg_attr(not(test), deny(clippy::print_stderr, clippy::print_stdout))]

mod bgp;
mod buf;
mod changes;
mod check;
mod compact;
mod dataset;
mod dict;
pub mod entail;
mod estimate;
mod geobin;
mod geoms;
pub mod grant;
mod id;
mod index;
mod labels;
mod log_text;
pub mod names;
pub mod par;
mod pending;
mod persist;
mod ranks;
mod restore;
mod rows;
mod segment;
mod stats;
mod steps;
mod sub_select;
mod table;
mod update;
mod upgrade;
mod wkt;

pub use bgp::{
    BgpCount, CompiledBgp, DEFAULT_JOIN_MEMORY, IdRows, IdSlot, IdTriple, join_memory,
    memory_limit, set_join_memory, with_join_memory,
};
pub use check::{CheckedWrite, WriteCheck};
pub use compact::{Compacted, OnlineCompaction, OnlineOutcome, Reading};
pub use dataset::{Dataset, DatasetError, QuadIter, RowView};
pub use dict::KindUsage;
pub use labels::BlankNodes;
pub use persist::{LogEntry, LogScan, STORE_FORMAT, Version, transform_stamps};
pub use restore::{RestorePoint, Rollback};
pub use upgrade::{
    FORMAT_STEPS, FileVersion, FormatStep, PlannedStep, StepKind, StoreInfo, UpgradePolicy,
    bytes_text, set_upgrade_policy, upgrade_policy,
};

/// Where a store's write-ahead log stands (see [`Store::log_position`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPosition {
    /// The store's timeline: new for every store directory, so that positions of different
    /// incarnations of a dataset never mix.
    pub timeline: String,
    /// The generation of the log being written (bumped by every checkpoint).
    pub generation: u64,
    /// Its length on disk, in bytes, ending with a complete entry.
    pub length: u64,
}

/// What [`Store::read_log`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogRead {
    /// The store no longer has that log (retired and not kept), or not that far: a follower
    /// must start again from a base backup.
    Gone,
    /// Bytes of the log from the offset asked for.
    Bytes {
        bytes: Vec<u8>,
        /// The length of that log known to be on disk.
        end: u64,
        /// Whether the log is retired (a checkpoint followed it): nothing more is written to
        /// it, and the next generation's log follows.
        retired: bool,
    },
}

/// Calls `f` with each complete entry of write-ahead log bytes (as [`Store::read_log`] reads
/// them) until it returns `false`; returns how many bytes those entries take, which is where
/// the next read starts. An entry cut short at the end is left for the next read.
pub fn scan_log(bytes: &[u8], f: impl FnMut(LogEntry) -> bool) -> Result<u64, StoreError> {
    persist::scan_log_bytes(bytes, std::path::Path::new(persist::LOG_PART), f)
}

/// The changes (added, or removed) of the write-ahead log bytes `log` reads, past the first
/// `skip` transactions, in order, decoded one at a time (#1594). `log` ends with a complete
/// entry ([`LogScan::complete`] says where the last one ends).
pub fn log_changes(
    log: impl std::io::BufRead,
    skip: u64,
) -> impl Iterator<Item = Result<(bool, Quad), StoreError>> {
    persist::log_changes(log, skip, persist::LOG_PART.into())
}
pub use id::{DateTimeValue, Kind, Numeric, TermId};
pub use ranks::StringRanks;
pub use rows::{RowFilter, SharedHidden};
pub use steps::LoadStep;
pub use sub_select::{Planned, SubSelects};
pub use table::{
    HeldTables, is_table_column, register_table, register_table_with_terms, table_scope,
};
pub use update::{
    PrepareWhere, RowGuard, RowsOn, RunWhere, STORED_DEFAULT_GRAPH, UpdateError, WhereRead,
    WhereRows, read_stored_default_graph,
};

use changes::NetChanges;
use dict::{Dictionary, Encoded};
use index::{Pattern, QuadIndex, Sorter};
use oxigraph::io::{RdfFormat, RdfParseError, RdfParser};
use oxigraph::model::{
    GraphName, GraphNameRef, NamedNode, NamedNodeRef, NamedOrBlankNode, NamedOrBlankNodeRef, Quad,
    QuadRef, Term, TermRef,
};
use pending::Pending;
use rayon::iter::Either;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use spareval::{CancellationToken, ExpressionTerm, InternalQuad, QueryableDataset};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, RwLock};
use tripletrail_geo::sync::{LockUnpoisoned, RwLockUnpoisoned};
use tripletrail_geo::{Geom, parse_wkt_literal_uncached};

/// For `with_document_loader`: a JSON-LD file's remote `@context` is not fetched, as a load
/// makes no requests of its own. The parser puts the context's URL before the message (#1768).
pub fn no_remote_context(
    _url: &str,
) -> Result<oxigraph::io::LoadedDocument, Box<dyn std::error::Error + Send + Sync>> {
    Err(
        "TripleTrail does not fetch remote JSON-LD contexts. Put the context in the file, or \
         convert the file to Turtle or N-Triples first"
            .into(),
    )
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Parse(#[from] RdfParseError),
    #[error("corrupt store file {0}")]
    Corrupt(String),
    #[error("{0}")]
    Unsupported(String),
    /// The directory holds a store of Oxigraph, in RocksDB.
    #[error(
        "{0} is a store of Oxigraph or pyoxigraph (RocksDB), not of TripleTrail. It was left as \
         it is. To move its data, dump it to N-Quads with the program that made it, and load that \
         file into a new dataset"
    )]
    OxigraphStore(String),
    #[error("the dataset is read-only")]
    ReadOnly,
    /// A write from inside a [`Store::transaction`] of the same store, on its thread: it would
    /// wait for that transaction, which waits for it.
    #[error(
        "this thread is inside a transaction of this store: write through the transaction, or \
         after it"
    )]
    InTransaction,
    /// A commit past the write grant of the request ([`grant`]): nothing was written.
    #[error("{0}")]
    Forbidden(String),
    /// The check of writes ([`Store::set_write_check`]) refused this one: nothing was written.
    #[error("{0}")]
    Refused(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// A bulk load of so many quads while writes are checked: nothing was loaded.
    #[error(
        "a load of {0} quads is too large to be checked: while writes are checked, one load has \
         at most {SMALL_LOAD}"
    )]
    LoadNotChecked(usize),
    /// The entailment that the store keeps was stopped before it followed this write
    /// ([`entail::stop_writes_with`]): nothing was written.
    #[error(
        "the write was stopped before the dataset's entailment was brought up to date: nothing \
         was written"
    )]
    EntailmentStopped,
    /// More than this many triples follow from the write by the entailment that the store
    /// keeps ([`entail::most_inferred`]): nothing was written.
    #[error(
        "more than {0} triples would be inferred with this write: nothing was written. A long \
         chain of classes, or of a transitive property, gives a number of triples that grows \
         with the square of its length"
    )]
    EntailmentTooLarge(usize),
    /// Another process has the store open for writing (or, to write, has it open at all).
    #[error("the store {0} is in use by another process")]
    Locked(String),
}

/// Quads parsed per batch handed to the interning thread (see [`Store::bulk_load_with`]).
#[cfg(not(test))]
const PARSE_BATCH: usize = 65_536;
/// Small in tests, so loads hand over several batches.
#[cfg(test)]
const PARSE_BATCH: usize = 3;
/// Writes are folded into the segments once the delta holds this many quads.
/// How much N-Triples / N-Quads text a bulk load reads and parses at a time.
#[cfg(not(test))]
const PARSE_BLOCK: usize = 64 << 20;
/// Small in tests, so loads cross block boundaries and lines longer than a block.
#[cfg(test)]
const PARSE_BLOCK: usize = 100;
const COMPACT_AT: usize = 65_536;
/// An entailment that changes this many quads is folded into the segments at its commit,
/// whatever the delta holds (#1036): left in the delta, the derived graph (the whole kept
/// entailment, at start) made every read after each later write go through tens of
/// thousands of delta keys. The entailment itself read the whole store, so the fold costs
/// it no more than it already took.
const FOLD_ENTAILED: usize = 4096;
/// A transaction that takes longer than this logs where its time went (#437).
const SLOW_COMMIT: std::time::Duration = std::time::Duration::from_secs(1);

/// What [`Store::commit`] did, for the log of slow commits.
#[derive(Default)]
struct Applied {
    /// The delta was folded into the segments (runs written).
    folded: Option<index::Folded>,
    /// Time spent writing a checkpoint, zero without one.
    checkpoint: std::time::Duration,
    /// The [`Store::generation`] the commit made; `None` when it changed nothing.
    generation: Option<u64>,
}
/// Bulk loads of at most this many quads into a store that holds data are applied like a
/// transaction (see [`Store::bulk_load`]).
const SMALL_LOAD: usize = 100_000;

/// What [`Store::restore`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// The logged transactions replayed onto the base backup.
    pub transactions: u64,
    /// The write-ahead logs read.
    pub logs: u64,
    /// The commit time of the last transaction replayed (milliseconds since 1970), when the
    /// log records it.
    pub last_commit: Option<u64>,
    /// The quads of the restored store.
    pub quads: usize,
}

/// A quad store. Cheap to clone; clones share the data.
#[derive(Clone)]
pub struct Store {
    /// Shared by the clones of this store: when the last one goes, so does the writer.
    /// Dropped first (fields drop in order), so [`Open`] still finds the store.
    _open: Arc<Open>,
    inner: Arc<Inner>,
}

/// Closes a store when the last of its clones is dropped, even while a merge in the
/// background still holds the store: the merge stops, its files are removed, and the writer
/// goes, and with it the directory's lock, so the store can be opened again at once and
/// nothing writes in its directory any more.
struct Open(std::sync::Weak<Inner>);

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(inner) = self.0.upgrade() {
            // A log grown past its size that no commit could fold (#1560) is folded now,
            // rather than replayed whole by every later open.
            Store::borrowing(Arc::clone(&inner)).checkpoint_if_due(true);
            inner
                .closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            // A merge that finishes meanwhile may start another before it sees `closed`:
            // joined in turn.
            loop {
                let threads = std::mem::take(&mut *inner.merge_threads.lock_unpoisoned());
                if threads.is_empty() {
                    break;
                }
                for thread in threads {
                    let _ = thread.join();
                }
            }
            inner.writer.lock_unpoisoned().take();
        }
    }
}

/// A store opened whose log is not yet all replayed: dropped before the replay finished (an
/// error or a panic), it takes the store's disk away (#1562).
struct Partial<'a>(Option<&'a Store>);

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        if let Some(store) = self.0 {
            store.inner.writer.lock_unpoisoned().take();
        }
    }
}

/// A number no other store of this process has had.
fn next_store_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Store {
    fn with_inner(inner: Inner) -> Self {
        let inner = Arc::new(inner);
        Self {
            _open: Arc::new(Open(Arc::downgrade(&inner))),
            inner,
        }
    }

    /// A handle on the store of `inner` whose drop does not close it, for the code that runs
    /// as the store closes or from a thread of its own.
    fn borrowing(inner: Arc<Inner>) -> Self {
        Self {
            _open: Arc::new(Open(std::sync::Weak::new())),
            inner,
        }
    }
}

impl Data {
    /// The parsed geometry of a stored geometry literal, parsing it on first use.
    fn geometry(&self, id: TermId) -> Option<Arc<Geom>> {
        if id.kind() != Kind::Geometry {
            return None;
        }
        let o = id.payload() as u32;
        if o == 0 {
            return None;
        }
        self.geometries.get_or_parse(o, || {
            // Saved with the checkpoint: decoded, not parsed.
            if let Some(g) = self.geometries.saved(o) {
                return Some(Some(Arc::new(g)));
            }
            // Decoded under the lock, parsed outside it.
            let term = {
                let dict = self.dict.read_unpoisoned();
                if o as usize > dict.len() {
                    return None;
                }
                // Kept in binary form in the dictionary.
                if let Some(g) = dict.geometry_record(o).and_then(geobin::decode) {
                    return Some(Some(Arc::new(g)));
                }
                dict.term(o)
            };
            Some(parse_wkt_literal_uncached(&term))
        })
    }

    /// See [`Snapshot::geometry_frame_box`].
    /// The frame box a checkpoint saved for a projected geometry, if it did: never computed.
    fn geometry_saved_frame_box(&self, id: TermId) -> Option<[f32; 4]> {
        if id.kind() != Kind::Geometry {
            return None;
        }
        self.geometries.saved_frame_box(id.payload() as u32)
    }

    fn geometry_frame_box(&self, id: TermId) -> Option<[f32; 4]> {
        use geo::BoundingRect;
        if id.kind() != Kind::Geometry {
            return None;
        }
        let o = id.payload() as u32;
        if let Some(b) = self.geometries.saved_frame_box(o) {
            return Some(b);
        }
        // A geographic geometry's own box, as saved when it was.
        if let Some((crs, b)) = self.geometries.saved_bbox(o)
            && crs.is_geographic()
        {
            return b.map(geobin::outward);
        }
        let g = self.geometry_transient(id)?;
        if g.crs.is_geographic() {
            let r = g.geometry.bounding_rect()?;
            return Some(geobin::outward([
                r.min().x,
                r.min().y,
                r.max().x,
                r.max().y,
            ]));
        }
        tripletrail_geo::frame_box(&g.geometry, &g.crs).map(geobin::outward)
    }

    /// The parsed geometry of a stored geometry literal, without keeping it: the one already
    /// parsed if there is one, else decoded or parsed for this caller only. A join that reads
    /// millions of polygons once each (#2) would otherwise keep them all in memory.
    fn geometry_transient(&self, id: TermId) -> Option<Arc<Geom>> {
        if id.kind() != Kind::Geometry {
            return None;
        }
        let o = id.payload() as u32;
        if o == 0 {
            return None;
        }
        if let Some(g) = self.geometries.peek(o) {
            return g;
        }
        if let Some(g) = self.geometries.saved(o) {
            return Some(Arc::new(g));
        }
        let term = {
            let dict = self.dict.read_unpoisoned();
            if o as usize > dict.len() {
                return None;
            }
            if let Some(g) = dict.geometry_record(o).and_then(geobin::decode) {
                return Some(Arc::new(g));
            }
            dict.term(o)
        };
        parse_wkt_literal_uncached(&term)
    }
}

/// What one commit changed (see [`Store::touched_between`]).
struct Touched {
    generation: u64,
    /// The subject, predicate and object of each quad it added or removed, sorted, once.
    triples: Vec<[u64; 3]>,
}

/// Commits larger than this are not kept for [`Store::touched_between`].
const TOUCHED_QUADS: usize = 1 << 16;

/// How many commits [`Store::touched_between`] can look back over: this many whatever their
/// size, and up to [`TOUCHED_SMALL_COMMITS`] that changed few quads together (a stream of
/// small writes between two reads of what is derived from the data, #1732).
const TOUCHED_COMMITS: usize = 64;
const TOUCHED_SMALL_COMMITS: usize = 4096;

/// A triple term of the dictionary and the ids of its parts ([`Snapshot::triple_terms`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TripleTermIds {
    /// The triple term's own id.
    pub id: u64,
    /// The ids of its subject, predicate and object; [`TripleTermIds::ABSENT`] for a term the
    /// dictionary does not hold, which no filter hides.
    pub subject: u64,
    pub predicate: u64,
    pub object: u64,
    /// Its object is itself a triple term.
    pub nested: bool,
}

impl TripleTermIds {
    /// The id of a part the dictionary does not hold.
    pub const ABSENT: u64 = u64::MAX;
}

/// The most copies of triples in several graphs [`Snapshot::union_copies`] keeps (32 bytes and
/// a hash slot each); past them the union is left to the evaluator's merge.
pub const MAX_UNION_COPIES: usize = 4_000_000;

/// `T` on cache lines of its own: what many threads write (a lock's count of readers, say) does
/// not share a line with what they only read.
#[repr(align(128))]
struct Padded<T>(T);

impl<T> std::ops::Deref for Padded<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// The data of a store: its dictionary, quads and geometries, and what is derived from them
/// by id. Replaced as a whole by an online compaction (#760, decision record 0013 §3), which
/// renumbers the ids: a snapshot holds the data it was taken from, never the live one.
struct Data {
    dict: Padded<RwLock<Dictionary>>,
    /// The dictionary's number of keys as its last writer left it, set before that writer
    /// releases its lock ([`Data::dict_write`]), so a view reads it under the quads' lock
    /// without taking the dictionary's (#11).
    dict_len: std::sync::atomic::AtomicUsize,
    quads: Padded<RwLock<QuadIndex>>,
    /// Geometry literals parsed so far, by ordinal (`None`: not valid). Parsed on first use, so
    /// loads don't pay for geometries no query looks at.
    geometries: Padded<geoms::Geometries>,
    /// Built on first use (see [`Snapshot::string_ranks`]).
    ranks: Mutex<Option<Arc<StringRanks>>>,
    /// Whether [`Snapshot::string_ranks_in_background`] is building them now.
    ranks_building: std::sync::atomic::AtomicBool,
    /// The copies of triples held by several graphs, for the generation they were found at
    /// (see [`Snapshot::union_copies`]).
    /// Held while they are found or brought up to date, so queries that need them at once
    /// wait for that one scan.
    union_copies: Mutex<Option<(u64, Option<Arc<RowFilter>>)>>,
    /// The triple terms of the dictionary, found by scanning its keys up to the count kept
    /// here (see [`Snapshot::triple_terms`]): the dictionary only grows, and keeps its ordinals.
    triple_terms: Mutex<(usize, Arc<Vec<TripleTermIds>>)>,
    /// The store's [`Store::data_epoch`] this data is of.
    epoch: std::sync::atomic::AtomicU64,
}

impl Data {
    fn new(dict: Dictionary, quads: QuadIndex, saved: Option<geobin::Saved>) -> Self {
        Self {
            epoch: Default::default(),
            dict_len: std::sync::atomic::AtomicUsize::new(dict.len()),
            dict: Padded(RwLock::new(dict)),
            quads: Padded(RwLock::new(quads)),
            geometries: Padded(geoms::Geometries::with_saved(saved)),
            ranks: Default::default(),
            ranks_building: Default::default(),
            union_copies: Default::default(),
            triple_terms: Default::default(),
        }
    }
}

impl Inner {
    /// The data now. A caller that reads it more than once in a step holds on to one guard:
    /// a compaction may replace it in between (unless the writer lock is held). A plain load
    /// that writes no shared cache line (#874): parallel workers look up terms and geometries
    /// through it per row, and a lock and a reference count shared by all of them made spatial
    /// joins up to twice as slow. Use [`Inner::d_full`] for an `Arc` to keep.
    fn d(&self) -> arc_swap::Guard<Arc<Data>> {
        self.data.load()
    }

    /// The data now, as an `Arc` to keep (in a snapshot, say).
    fn d_full(&self) -> Arc<Data> {
        self.data.load_full()
    }
}

struct Inner {
    /// The data, replaced as a whole by an online compaction (see [`Data`]): read it through
    /// [`Inner::d`].
    data: Padded<arc_swap::ArcSwap<Data>>,
    /// Held by the one writer at a time; holds the write-ahead log of an on-disk store.
    writer: Mutex<Option<persist::Disk>>,
    /// What followers read of the write-ahead logs (#217), on a writable on-disk store.
    shipping: Option<persist::Shipping>,
    /// Opened with [`Store::open_read_only`]: every write fails.
    read_only: bool,
    /// Set by [`Store::refuse_own_writes`]: only [`Store::transaction_from_leader`] writes.
    own_writes_refused: std::sync::atomic::AtomicBool,
    /// The checkpoint files are memory-mapped rather than read.
    mapped: bool,
    /// Bumped by every change of the quads (see [`Store::generation`]).
    generation: std::sync::atomic::AtomicU64,
    /// Unique to this store in the process (see [`Snapshot::store_id`]).
    id: u64,
    /// What the last commits changed, by the generation each made (see
    /// [`Store::touched_between`]).
    touched: Mutex<std::collections::VecDeque<Touched>>,
    /// The shared lock of a store opened read-only (a writable store's is in its writer).
    _lock: Option<std::fs::File>,
    /// A merge of runs into the segments is running in the background (see
    /// [`Store::merge_in_background`]).
    merging: std::sync::atomic::AtomicBool,
    /// Off: runs are only folded in by compactions (for tests).
    background_merges: std::sync::atomic::AtomicBool,
    /// The graph kept holding the RDFS entailment of the others (#187), if any: every
    /// transaction and load brings it up to date (see [`Store::set_rdfs_entailment`]).
    rdfs_into: RwLock<Option<(NamedNode, entail::Regime)>>,
    /// The check every write passes before its commit, if any ([`Store::set_write_check`]).
    write_check: RwLock<Option<check::WriteCheck>>,
    /// The check of the checkpoint's files against their sums, run in the background after
    /// the store opens (#436).
    verification: Arc<VerifyState>,
    /// How far the bulk load under way has got (see [`Store::load_progress`]).
    load: LoadState,
    /// WKT literals that can be written back exactly are kept only in binary form by the
    /// next checkpoints (see [`Store::set_render_wkt`]).
    render_wkt: std::sync::atomic::AtomicBool,
    /// Every clone of the store was dropped (see [`Open`]): a merge running in the
    /// background stops.
    closed: Arc<std::sync::atomic::AtomicBool>,
    /// The threads of merges in the background, joined when the store closes.
    merge_threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// When the quads last changed, in milliseconds since [`epoch`].
    last_write: std::sync::atomic::AtomicU64,
    /// Transactions running now: the check of the files in the background waits while there
    /// are any (#437).
    writing: std::sync::atomic::AtomicUsize,
    /// The thread that merges the runs left once the store is idle runs (#442).
    idle_watch: std::sync::atomic::AtomicBool,
    /// Commits and checkpoints since the store opened (see [`Store::write_stats`]).
    write_counts: WriteCounts,
    /// Called after each checkpoint (see [`Store::on_checkpoint`]).
    checkpoint_hooks: Mutex<Vec<CheckpointHook>>,
    /// Reads that must not see the data replaced under them (see [`Store::reading`]).
    gate: compact::ReadGate,
    /// An online compaction is running (#760): regular checkpoints wait for it.
    compacting: std::sync::atomic::AtomicBool,
    /// How many times a compaction replaced the data (see [`Store::data_epoch`]).
    epoch: std::sync::atomic::AtomicU64,
}

/// See [`Store::on_checkpoint`].
pub type CheckpointHook = Arc<dyn Fn(&Store, &Path, [u64; 2]) + Send + Sync>;

/// See [`Store::write_stats`].
#[derive(Default)]
struct WriteCounts {
    commits: std::sync::atomic::AtomicU64,
    commit_nanos: std::sync::atomic::AtomicU64,
    slow_commits: std::sync::atomic::AtomicU64,
    checkpoints: std::sync::atomic::AtomicU64,
    checkpoint_nanos: std::sync::atomic::AtomicU64,
    last_checkpoint_nanos: std::sync::atomic::AtomicU64,
    /// Quads removed (see [`Store::removed_quads`]).
    removed: std::sync::atomic::AtomicU64,
}

/// What a store wrote since it opened (#220: for metrics): transactions that changed
/// something, with the time they took to commit (durable included); those of a second or
/// more; and checkpoints written, with their time and the last one's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WriteStats {
    pub commits: u64,
    pub commit_seconds: f64,
    pub slow_commits: u64,
    pub checkpoints: u64,
    pub checkpoint_seconds: f64,
    pub last_checkpoint_seconds: f64,
}

/// How long a store with runs must go without writes before they are merged into the
/// segments (#442), in milliseconds.
static IDLE_MERGE_AFTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(30_000);

/// Counts a transaction in [`Inner::writing`] while it lives.
struct Writing<'a>(&'a std::sync::atomic::AtomicUsize);

impl<'a> Writing<'a> {
    fn new(count: &'a std::sync::atomic::AtomicUsize) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// How long after a write the check of the files in the background stays paused, in
/// milliseconds (#437): commits come in bursts, and each pause ends at the first gap.
const VERIFY_PAUSE_AFTER_WRITE: u64 = 1000;

/// Milliseconds since the first call, for [`Inner::last_write`].
fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// Where the check of a store's files stands (see [`Store::verification`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    /// The files are being read and checked against their sums.
    Checking,
    /// Every file matches its sum (or there was nothing to check).
    Verified,
    /// A file does not match its sum: the store answers queries, but refuses writes.
    Damaged(String),
    /// Not finished: the store closed first.
    Stopped,
}

#[derive(Default)]
struct VerifyState {
    state: Mutex<Option<Verification>>,
    done: std::sync::Condvar,
}

impl VerifyState {
    fn set(&self, v: Verification) {
        *self.state.lock_unpoisoned() = Some(v);
        self.done.notify_all();
    }

    fn get(&self) -> Verification {
        self.state
            .lock_unpoisoned()
            .clone()
            .unwrap_or(Verification::Verified)
    }

    fn damaged(&self) -> Result<(), StoreError> {
        match &*self.state.lock_unpoisoned() {
            Some(Verification::Damaged(file)) => Err(StoreError::Corrupt(file.clone())),
            _ => Ok(()),
        }
    }
}

/// Memory use of a store, in bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryUse {
    pub dictionary: usize,
    pub quads: usize,
    pub terms: usize,
    /// Geometry literals parsed so far (they are parsed on first use).
    pub geometries: usize,
    /// Roughly the heap bytes of those parsed geometries (#225).
    pub geometry_bytes: usize,
    /// The copies of triples in several graphs found for the union default graph (see
    /// [`Snapshot::union_copies`]).
    pub union_copies: usize,
    /// The string ranks built (see [`Snapshot::string_ranks`], #392).
    pub string_ranks: usize,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// An empty in-memory store.
    pub fn new() -> Self {
        Self::from_parts(
            Dictionary::new(),
            QuadIndex::default(),
            None,
            None,
            false,
            false,
        )
    }

    fn from_parts(
        dict: Dictionary,
        quads: QuadIndex,
        disk: Option<persist::Disk>,
        saved: Option<geobin::Saved>,
        read_only: bool,
        mapped: bool,
    ) -> Self {
        Self::with_inner(Inner {
            data: Padded(arc_swap::ArcSwap::from_pointee(Data::new(
                dict, quads, saved,
            ))),
            shipping: disk.as_ref().map(persist::Disk::shipping),
            writer: Mutex::new(disk),
            read_only,
            mapped,
            generation: Default::default(),
            id: next_store_id(),
            touched: Default::default(),
            _lock: None,
            merging: Default::default(),
            background_merges: std::sync::atomic::AtomicBool::new(true),
            rdfs_into: Default::default(),
            write_check: Default::default(),
            render_wkt: Default::default(),
            verification: Default::default(),
            load: LoadState::default(),
            closed: Default::default(),
            merge_threads: Default::default(),
            last_write: Default::default(),
            writing: Default::default(),
            own_writes_refused: Default::default(),
            idle_watch: Default::default(),
            write_counts: Default::default(),
            checkpoint_hooks: Default::default(),
            gate: Default::default(),
            compacting: Default::default(),
            epoch: Default::default(),
        })
    }

    /// Opens the store kept in directory `path`, creating it if needed. Every committed
    /// transaction is in the write-ahead log before the commit returns; bulk loads write a
    /// new checkpoint instead. [`Store::checkpoint`] folds the log into a new checkpoint.
    ///
    /// A store this build would upgrade ([`Store::store_info`]) is opened as it is, upgraded
    /// first, or refused, as [`set_upgrade_policy`] says (#517).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        upgrade::before_open(path.as_ref())?;
        Self::open_as_is(path)
    }

    /// [`Store::open`] whatever the [`upgrade_policy`].
    pub(crate) fn open_as_is(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let (dict, quads, saved, disk, log) = persist::open(path.as_ref())?;
        let render_wkt = persist::render_wkt(path.as_ref());
        let checkpoint = disk.checkpoint_path();
        let store = Self::from_parts(dict, quads, Some(disk), saved, false, true);
        store
            .inner
            .render_wkt
            .store(render_wkt, std::sync::atomic::Ordering::Relaxed);
        // A store marked so before checkpoints said whether they hold compact keys.
        store.inner.d().dict_write().note_compact(render_wkt);
        {
            // Until the replay has finished, the store holds only part of the log: it must
            // never be checkpointed, which would retire the log with the rest of its changes.
            // A replay that fails or panics leaves the store without its disk, so that closing
            // it writes nothing and the next open replays the whole log again.
            let mut partial = Partial(Some(&store));
            store.replay(log)?;
            partial.0 = None;
        }
        // Opens the checkpoint's files first: a checkpoint below replaces its directory.
        store.verify_in_background(checkpoint);
        // A log past the size a commit checkpoints at, left by a crash or a kill: folded now,
        // so that the next open does not replay it again (#1562). Not while the files of a
        // large store are checked: the first commit or the close does it then.
        store.checkpoint_if_due(false);
        store.merge_in_background(&store.inner.writer.lock_unpoisoned());
        Ok(store)
    }

    /// Opens the store kept in directory `path` for reading only: nothing in the directory is
    /// changed (no log is opened, no stale file removed), the checkpoint files are
    /// memory-mapped rather than read (so several processes, or two versions of a dataset, share
    /// the page cache and the kernel can drop unused pages), and every write returns
    /// [`StoreError::ReadOnly`]. Transactions logged since the checkpoint are applied in
    /// memory.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        restore::check_no_rollback(path.as_ref())?;
        let (dict, quads, saved, log, lock) = persist::open_read_only(path.as_ref())?;
        let store = Self::from_parts(dict, quads, None, saved, false, true);
        let render_wkt = persist::render_wkt(path.as_ref());
        store
            .inner
            .render_wkt
            .store(render_wkt, std::sync::atomic::Ordering::Relaxed);
        // A store marked so before checkpoints said whether they hold compact keys.
        store.inner.d().dict_write().note_compact(render_wkt);
        store.replay(log)?;
        let Store { inner, _open } = store;
        // Its writer is none already.
        drop(_open);
        #[allow(
            clippy::expect_used,
            reason = "the store was opened here and is not shared yet"
        )]
        let inner = Arc::into_inner(inner).expect("a store nobody else holds yet");
        let store = Self::with_inner(Inner {
            read_only: true,
            mapped: true,
            shipping: None,
            generation: Default::default(),
            id: next_store_id(),
            touched: Default::default(),
            _lock: lock,
            closed: Default::default(),
            ..inner
        });
        store.verify_in_background(persist::current_checkpoint(path.as_ref()));
        Ok(store)
    }

    /// Keeps WKT literals only in binary form, or not (#370). On, each checkpoint from now on
    /// keeps a WKT literal it writes as its geometry only, without its text, when the text
    /// written back from that geometry is exactly the literal's text (most WKT written by
    /// software is); results show the same text either way. That saves about the size of the
    /// text, at some cost each time a result shows it (about half a microsecond per
    /// geometry). Literals already written stay as they are until a checkpoint rewrites them.
    ///
    /// Kept with an on-disk store (a `render-wkt` file in its directory), so it holds when the
    /// store is opened again; [`Store::save_to`], [`Store::save_base`], [`Store::copy_dir`] and
    /// [`Store::restore`] carry it. Fails on a read-only store.
    pub fn set_render_wkt(&self, on: bool) -> Result<(), StoreError> {
        if self.inner.read_only {
            return Err(StoreError::ReadOnly);
        }
        let writer = self.inner.writer.lock_unpoisoned();
        if let Some(disk) = writer.as_ref() {
            persist::mark_render_wkt(disk.dir(), on)?;
        }
        self.inner
            .render_wkt
            .store(on, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// Whether WKT literals are kept in binary form (see [`Store::set_render_wkt`]).
    pub fn render_wkt(&self) -> bool {
        self.inner
            .render_wkt
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Checks the files of the checkpoint `dir` against their sums in a thread of its own,
    /// so that opening a large store does not wait for its data to be read (#436). The files
    /// are opened here, before any write: the check reads them even after a checkpoint
    /// replaced the directory.
    fn verify_in_background(&self, dir: Option<PathBuf>) {
        let Some(dir) = dir.filter(|d| persist::checks_in_background(d)) else {
            return;
        };
        let state = Arc::clone(&self.inner.verification);
        let damaged = |e: StoreError| {
            tripletrail_geo::messages::error(format_args!(
                "tripletrail-store: {e}: the store refuses writes"
            ));
            Verification::Damaged(match e {
                StoreError::Corrupt(file) => file,
                e => e.to_string(),
            })
        };
        let files = match persist::files_to_check(&dir) {
            Ok(files) => files,
            Err(e) => return state.set(damaged(e)),
        };
        state.set(Verification::Checking);
        let closed = Arc::clone(&self.inner.closed);
        // Waits while the store is being written (#437): on a store larger than memory, the
        // check reads every file front to back, and the first commits after opening, whose
        // lookups read the disk, waited behind it.
        let inner = Arc::downgrade(&self.inner);
        let busy = move || {
            inner.upgrade().is_some_and(|inner| {
                use std::sync::atomic::Ordering::SeqCst;
                inner.writing.load(SeqCst) > 0
                    || now_ms().saturating_sub(inner.last_write.load(SeqCst))
                        < VERIFY_PAUSE_AFTER_WRITE
                        && inner.last_write.load(SeqCst) > 0
            })
        };
        let store = Arc::downgrade(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("tripletrail-verify".into())
            .spawn(move || {
                let v = match persist::verify_files(files, &closed, &busy) {
                    Ok(true) => Verification::Verified,
                    Ok(false) => Verification::Stopped,
                    Err(e) => damaged(e),
                };
                let verified = v == Verification::Verified;
                state.set(v);
                // The commits made during the check could not fold the log (#1560): the
                // first one now does, rather than wait for the next commit, which may never
                // come.
                if verified
                    && let Some(inner) = store.upgrade()
                    && !inner.closed.load(std::sync::atomic::Ordering::SeqCst)
                {
                    let store = Store::borrowing(inner);
                    if store.checkpoint_if_due(false) {
                        store.merge_in_background(&store.inner.writer.lock_unpoisoned());
                    }
                }
            });
        if spawned.is_err() {
            self.inner.verification.set(Verification::Stopped);
        }
    }

    /// Holds, for the whole process, every check of files in the background before it reads
    /// anything, while `on` (for tests of what happens during the check).
    #[doc(hidden)]
    pub fn hold_verification(on: bool) {
        persist::hold_checks(on);
    }

    /// Sets, for the calling thread, the checkpoint size (in bytes, 1 GiB by default) above
    /// which opening a store checks its files in the background (for tests).
    #[doc(hidden)]
    pub fn verify_in_background_above(bytes: u64) {
        persist::set_background_above(bytes);
    }

    /// Where the check of the store's files stands. Opening a store whose checkpoint is
    /// larger than 1 GiB maps it without reading it; its files are then read and checked
    /// against their sums in the background (#436), and a damaged file makes the store refuse
    /// writes. A smaller checkpoint is checked whole as it opens (a damaged file is an error
    /// then), and reads [`Verification::Verified`].
    pub fn verification(&self) -> Verification {
        self.inner.verification.get()
    }

    /// Waits until the check of the store's files is done (see [`Store::verification`]):
    /// an error names a damaged file.
    pub fn wait_verified(&self) -> Result<(), StoreError> {
        let state = &self.inner.verification;
        let mut v = state.state.lock_unpoisoned();
        while matches!(*v, Some(Verification::Checking)) {
            v = state.done.wait(v).unwrap_or_else(|e| e.into_inner());
        }
        drop(v);
        state.damaged()
    }

    /// Whether the store was opened with [`Store::open_read_only`].
    pub fn is_read_only(&self) -> bool {
        self.inner.read_only
    }

    /// What the dictionary's keys take by kind of term (#152), read from every key, so it
    /// takes about as long as reading `dict.bin` once.
    pub fn dictionary_usage(&self) -> Vec<KindUsage> {
        self.inner.d().dict.read_unpoisoned().usage()
    }

    /// The dictionary's dead terms (#758): those no quad uses any more as its subject,
    /// predicate, object or graph, which the dictionary keeps as it only grows. Read from every
    /// quad once (a bit per term) and then every key. Terms held in their id (numbers,
    /// booleans, dates) are never in the dictionary, so never dead. `None` once `cancelled`.
    /// Writes go on meanwhile: the terms they add after the count began are not in it.
    pub fn dead_terms(&self, cancelled: &dyn Fn() -> bool) -> Option<DeadTerms> {
        let snapshot = self.snapshot();
        // The snapshot's own data: its quads' ids are of its dictionary.
        let data = Arc::clone(&snapshot.data);
        // A copy, as a compaction takes: writers add terms under the dictionary's lock, so
        // it is not held while every quad is read.
        let dict = data.dict.read_unpoisoned().clone();
        // The terms the snapshot knows: a later write's would look dead, as its quads are
        // not read.
        let len = snapshot.stored.unwrap_or(dict.len());
        let mut used = vec![0u64; len / 64 + 1];
        for (i, q) in snapshot
            .quad_ids_for_pattern(None, None, None, GraphSelector::All)
            .enumerate()
        {
            if i % 1_000_000 == 0 && cancelled() {
                return None;
            }
            for id in q {
                if id.is_dictionary() {
                    let o = id.payload() as usize;
                    if o <= len {
                        used[o / 64] |= 1 << (o % 64);
                    }
                }
            }
        }
        let mut out = DeadTerms {
            terms: len as u64,
            ..DeadTerms::default()
        };
        for o in 1..=len {
            if used[o / 64] & 1 << (o % 64) != 0 {
                continue;
            }
            let key = dict.raw_key(o as u32);
            out.dead += 1;
            out.key_bytes += key.len() as u64;
            if key.first() == Some(&(Kind::Geometry as u8)) {
                out.geometry_bytes += data
                    .geometries
                    .saved_record(o as u32)
                    .map_or(0, |r| r.len() as u64);
            }
        }
        Some(out)
    }

    /// Bytes of checkpoint files this store maps instead of holding on the heap.
    pub fn mapped_size(&self) -> usize {
        if !self.inner.mapped {
            return 0;
        }
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned();
        dict.mapped_size() + self.inner.d().quads.read_unpoisoned().mapped_size()
    }

    /// The writer lock, or [`StoreError::ReadOnly`] (also while the store refuses writes of
    /// its own, [`Store::refuse_own_writes`]).
    fn lock_writer(&self) -> Result<std::sync::MutexGuard<'_, Option<persist::Disk>>, StoreError> {
        self.lock_writer_as(false)
    }

    /// Refuses to wait for the writer lock that this very thread holds, for ever (#2236).
    fn not_in_transaction(&self) -> Result<(), StoreError> {
        if self.inner.gate.in_transaction() {
            return Err(StoreError::InTransaction);
        }
        Ok(())
    }

    /// [`Store::lock_writer`], waiting until `deadline` at most: None past it.
    fn lock_writer_until(
        &self,
        deadline: std::time::Instant,
    ) -> Result<Option<std::sync::MutexGuard<'_, Option<persist::Disk>>>, StoreError> {
        if self.inner.read_only {
            return Err(StoreError::ReadOnly);
        }
        self.inner.verification.damaged()?;
        self.not_in_transaction()?;
        let writer = loop {
            match self.inner.writer.try_lock() {
                Ok(writer) => break writer,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        };
        if self
            .inner
            .own_writes_refused
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(StoreError::ReadOnly);
        }
        Ok(Some(writer))
    }

    /// [`Store::lock_writer`]; `from_leader` for a follower applying its leader's log.
    fn lock_writer_as(
        &self,
        from_leader: bool,
    ) -> Result<std::sync::MutexGuard<'_, Option<persist::Disk>>, StoreError> {
        if self.inner.read_only {
            return Err(StoreError::ReadOnly);
        }
        self.inner.verification.damaged()?;
        self.not_in_transaction()?;
        let writer = self.inner.writer.lock_unpoisoned();
        // Checked under the lock: a write that took it before the store began refusing has
        // committed by the time `refuse_own_writes` returns.
        if !from_leader
            && self
                .inner
                .own_writes_refused
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(StoreError::ReadOnly);
        }
        Ok(writer)
    }

    /// Refuses (`true`) every write but [`Store::transaction_from_leader`], or takes writes
    /// again (`false`): for a leader that becomes a follower (#781). Once it has refused them, the
    /// writes that were running have committed and are on disk, so that [`Store::log_position`]
    /// counts all that the store holds (#1145). An error when they cannot get there: the store
    /// then holds writes that its log does not.
    pub fn refuse_own_writes(&self, refuse: bool) -> Result<(), StoreError> {
        let writer = self.inner.writer.lock_unpoisoned();
        self.inner
            .own_writes_refused
            .store(refuse, std::sync::atomic::Ordering::SeqCst);
        drop(writer);
        match &self.inner.shipping {
            // A commit lets go of the writer lock before its sync (#709).
            Some(shipping) if refuse => shipping.wait_synced().map_err(StoreError::from),
            _ => Ok(()),
        }
    }

    /// Applies logged transactions read at open.
    /// Applies the changes of the write-ahead log `log` (as it opens), read from the file in
    /// batches of [`REPLAY_BATCH`] changes, each committed (in memory only) before the next is
    /// read (#1562). The log's changes in order give the same quads in any batches. A log of
    /// one large write held as decoded quads all at once took about ten times its size in
    /// memory. Nothing on disk changes, so an open that stops part way replays the whole log
    /// again next time.
    fn replay(&self, log: persist::LogTail) -> Result<(), StoreError> {
        self.apply_in_batches(|f| persist::replay_log(&log, f))
    }

    /// Applies logged `changes`, read from a log as they are taken (an online compaction's
    /// catch-up), as [`Store::replay`] does.
    pub(crate) fn replay_changes(
        &self,
        changes: impl Iterator<Item = Result<(bool, Quad), StoreError>>,
    ) -> Result<(), StoreError> {
        self.apply_in_batches(|f| {
            for change in changes {
                let (insert, quad) = change?;
                f(insert, quad)?;
            }
            Ok(())
        })
    }

    /// Applies the changes that `feed` gives its argument, in order, committed in batches.
    fn apply_in_batches(
        &self,
        feed: impl FnOnce(
            &mut dyn FnMut(bool, Quad) -> Result<(), StoreError>,
        ) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let batch = REPLAY_BATCH.get().max(1);
        let fail_after = REPLAY_FAIL_AFTER.get();
        let mut writer = self.inner.writer.lock_unpoisoned();
        let mut txn = Some(Transaction::new(self));
        let (mut changes, mut batches) = (0usize, 0usize);
        let mut commit = |txn: Transaction<'_>, writer: &mut Option<persist::Disk>| {
            let mut pending = txn.finish();
            self.commit(&mut pending, false, false, writer)?;
            batches += 1;
            if fail_after.is_some_and(|n| batches >= n) {
                if REPLAY_PANICS.get() {
                    #[allow(clippy::panic, reason = "a test's stop, set by replay_stop_panics")]
                    {
                        panic!("replay stopped (test)");
                    }
                }
                return Err(StoreError::Io(std::io::Error::other(
                    "replay stopped (test)",
                )));
            }
            Ok::<_, StoreError>(())
        };
        feed(&mut |insert, quad| {
            let t = txn.get_or_insert_with(|| Transaction::new(self));
            if insert {
                t.insert(quad.as_ref());
            } else {
                t.remove(quad.as_ref());
            }
            changes += 1;
            if changes % batch == 0 {
                // Committed before the next batch starts: that one reads the quads this one
                // leaves (a transaction removes only what is there when it starts).
                if let Some(done) = txn.take() {
                    commit(done, &mut writer)?;
                }
            }
            Ok(())
        })?;
        match txn {
            Some(t) => commit(t, &mut writer),
            None => Ok(()),
        }
    }

    /// Sets, for the calling thread, how many changes of the write-ahead log an open replays
    /// at a time, and after how many batches it stops with an error, as a crash would (for
    /// tests).
    #[doc(hidden)]
    pub fn replay_in_batches(changes: usize, fail_after: Option<usize>) {
        REPLAY_BATCH.set(changes);
        REPLAY_FAIL_AFTER.set(fail_after);
        REPLAY_PANICS.set(false);
    }

    /// Makes the stop that [`Store::replay_in_batches`] sets a panic (for tests).
    #[doc(hidden)]
    pub fn replay_stop_panics() {
        REPLAY_PANICS.set(true);
    }

    /// Sets, for the calling thread, the log size (in bytes) that the stores it opens start
    /// with as [`Store::set_checkpoint_log_size`] (256 MB by default), which also decides
    /// whether an open folds the log it replayed into a checkpoint (for tests).
    #[doc(hidden)]
    pub fn checkpoint_log_size_at_open(bytes: u64) {
        persist::set_open_checkpoint_at(bytes);
    }

    /// Whether the store is kept on disk.
    pub fn is_persistent(&self) -> bool {
        self.inner.writer.lock_unpoisoned().is_some()
    }

    /// An in-memory copy of the store that changes apart from it, made without decoding a
    /// quad: the quad index is shared until either side writes (its versions are immutable),
    /// and the dictionary is copied, so term ids mean the same in both until either adds
    /// terms. Geometries are parsed again on first use. For [`Store::changes_from`].
    pub fn fork(&self) -> Self {
        // Both from one data, which a compaction may replace in between otherwise.
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned().clone();
        let mut quads = data.quads.read_unpoisoned().clone();
        // Folds of the copy build their segments in memory, not in this store's directory.
        quads.spill = None;
        let pinned = quads.pinned;
        let store = Self::from_parts(dict, quads, None, None, false, false);
        // A fork of an overlay is one too: no merge copies the base it shares.
        if pinned {
            store
                .inner
                .background_merges
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        store
    }

    /// Adds the triples of every named graph but `except` to the default graph, by id, without
    /// decoding a term: the default graph then holds what a union default graph reads, as a
    /// graph of its own. For a [`Store::fork`] that SHACL rules run on (#520). Returns the
    /// quads read.
    pub fn union_into_default_graph(&self, except: Option<TermId>) -> Result<usize, StoreError> {
        let mut writer = self.lock_writer()?;
        let mut sorter = Sorter::new(writer.as_ref().map(|d| Arc::clone(&d.spill)));
        let snapshot = self.snapshot();
        for [s, p, o, g] in snapshot.quad_ids_for_pattern(None, None, None, GraphSelector::AnyNamed)
        {
            if Some(g) != except {
                sorter.push([s.0, p.0, o.0, 0]);
            }
        }
        drop(snapshot);
        self.bulk_finish(sorter, &mut writer)
    }

    /// Adds the triples of the named graphs `graphs` to the default graph, by id, as
    /// [`Store::union_into_default_graph`] does for every named graph: for a [`Store::fork`]
    /// that validates a chosen union of graphs (#1165). Returns the quads read.
    pub fn union_graphs_into_default_graph(&self, graphs: &[TermId]) -> Result<usize, StoreError> {
        let mut writer = self.lock_writer()?;
        let mut sorter = Sorter::new(writer.as_ref().map(|d| Arc::clone(&d.spill)));
        let snapshot = self.snapshot();
        for g in graphs {
            for [s, p, o, _] in
                snapshot.quad_ids_for_pattern(None, None, None, GraphSelector::Graph(*g))
            {
                sorter.push([s.0, p.0, o.0, 0]);
            }
        }
        drop(snapshot);
        self.bulk_finish(sorter, &mut writer)
    }

    /// An overlay of the store (#406): a [`Store::fork`] that never copies the store's quads.
    /// Its writes stay in runs beside the shared segments, never folded into them (in the
    /// background or otherwise), so it takes memory in proportion to its changes. Reads see
    /// the store as it was when the overlay was made, with the overlay's changes; the store
    /// itself goes on changing apart from it. [`Store::changes_from`] gives the changes. A
    /// fork of an overlay is an overlay of the same base.
    pub fn overlay(&self) -> Self {
        let store = self.fork();
        store.inner.d().quads.write_unpoisoned().pinned = true;
        store
            .inner
            .background_merges
            .store(false, std::sync::atomic::Ordering::SeqCst);
        store
    }

    /// The quads kept apart from the segments, added and removed, counted once: an upper
    /// bound of an [`Store::overlay`]'s changes beyond those its base had in runs, cheap to
    /// read.
    pub fn unmerged_len(&self) -> usize {
        self.inner.d().quads.read_unpoisoned().unmerged_len()
    }

    /// The quads of this store that `before` lacks and those of `before` that it lacks, by id
    /// (`[s, p, o, g]`, `g` 0 for the default graph), in SPOG order. Ids are this store's, so
    /// it must be [`Store::fork`]ed from `before` (or `before` from it) and the terms of the
    /// removed quads are found with this store's [`Snapshot::term`].
    #[allow(clippy::type_complexity)]
    pub fn changes_from(&self, before: &Store) -> (Vec<[TermId; 4]>, Vec<[TermId; 4]>) {
        let data = self.inner.d();
        let after = data.quads.read_unpoisoned().clone();
        let before = before.inner.d().quads.read_unpoisoned().clone();
        let (added, removed) = after.difference(&before);
        let ids = |v: Vec<[u64; 4]>| {
            v.into_iter()
                .map(|q| [TermId(q[0]), TermId(q[1]), TermId(q[2]), TermId(q[3])])
                .collect()
        };
        (ids(added), ids(removed))
    }

    /// Replaces the quads, with a new [`Store::generation`] under the same lock; returns it.
    fn set_quads(&self, quads: QuadIndex) -> u64 {
        let data = self.inner.d();
        let mut guard = data.quads.write_unpoisoned();
        *guard = quads;
        self.inner
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    /// Keeps what a commit that made `generation` changed, for [`Store::touched_between`]. A
    /// large commit is not kept: it leaves a gap, and whoever asks across it gets `None`.
    fn note_touched(&self, generation: u64, pending: &NetChanges) {
        let mut touched = self.inner.touched.lock_unpoisoned();
        if pending.len() <= TOUCHED_QUADS {
            let mut triples: Vec<[u64; 3]> =
                pending.iter().map(|(q, _)| [q[0], q[1], q[2]]).collect();
            triples.sort_unstable();
            triples.dedup();
            touched.push_back(Touched {
                generation,
                triples,
            });
        }
        if touched.len() > TOUCHED_COMMITS {
            let mut kept: usize = touched.iter().map(|t| t.triples.len()).sum();
            while touched.len() > TOUCHED_COMMITS
                && (touched.len() > TOUCHED_SMALL_COMMITS || kept > TOUCHED_QUADS)
            {
                kept -= touched.pop_front().map_or(0, |t| t.triples.len());
            }
        }
    }

    /// The subjects and objects (`resources`) and the predicates of the quads that the commits
    /// after generation `from`, up to and with `to`, added or removed: `None` when that is not
    /// known for every one of them (another kind of change, a large commit, or one too long
    /// ago). For work derived from the data that can be brought up to date from what changed,
    /// such as the row filters of #202.
    pub fn touched_between(&self, from: u64, to: u64) -> Option<(Vec<u64>, Vec<u64>)> {
        Self::touched_between_inner(&self.inner, from, to)
    }

    fn touched_between_inner(inner: &Inner, from: u64, to: u64) -> Option<(Vec<u64>, Vec<u64>)> {
        let triples = Self::changed_between_inner(inner, from, to)?;
        let mut resources: Vec<u64> = triples.iter().flat_map(|t| [t[0], t[2]]).collect();
        resources.sort_unstable();
        resources.dedup();
        let mut predicates: Vec<u64> = triples.iter().map(|t| t[1]).collect();
        predicates.sort_unstable();
        predicates.dedup();
        Some((resources, predicates))
    }

    /// The subject, predicate and object of each quad that the commits after generation
    /// `from`, up to and with `to`, added or removed, sorted and once each, whatever its
    /// graph: `None` when that is not known (see [`Store::touched_between`]). It tells which
    /// quads changed where `touched_between` tells only which terms, so that work derived
    /// from the data can follow a changed quad from the node it hangs off (#508).
    pub fn changed_between(&self, from: u64, to: u64) -> Option<Vec<[u64; 3]>> {
        Self::changed_between_inner(&self.inner, from, to)
    }

    fn changed_between_inner(inner: &Inner, from: u64, to: u64) -> Option<Vec<[u64; 3]>> {
        if to <= from {
            return (to == from).then(Default::default);
        }
        let touched = inner.touched.lock_unpoisoned();
        let mut next = from + 1;
        let mut triples = Vec::new();
        for t in touched.iter() {
            if t.generation < next {
                continue;
            }
            if t.generation != next {
                return None;
            }
            triples.extend_from_slice(&t.triples);
            if next == to {
                if from + 1 < to {
                    triples.sort_unstable();
                    triples.dedup();
                }
                return Some(triples);
            }
            next += 1;
        }
        None
    }

    /// A consistent read-only view; later writes don't change it.
    pub fn snapshot(&self) -> Snapshot {
        use std::sync::atomic::Ordering;
        loop {
            let data = self.inner.d_full();
            let quads = data.quads.read_unpoisoned();
            // Read under the quads' lock, which every change of the generation holds.
            let generation = self.inner.generation.load(Ordering::SeqCst);
            // A compaction replaces the data, then bumps the generation, both under the old
            // data's quads lock: a generation read under it is that data's only if the data
            // is still the store's.
            if !Arc::ptr_eq(&data, &self.inner.data.load()) {
                continue;
            }
            // Read under the quads' lock too: a writer adds its terms (and publishes the
            // count) before its quads, so every id of these quads is below it.
            let stored = data.dict_len.load(Ordering::Acquire);
            let quads_now = quads.clone();
            drop(quads);
            return Snapshot {
                inner: Arc::clone(&self.inner),
                generation: Some(generation),
                stored: Some(stored),
                stop: None,
                quads: quads_now,
                data,
                ephemeral: Arc::default(),
                stored_default: Arc::default(),
                all_graphs: false,
                merged_default: MergedDefault::Plain,
                tables: table::pending(),
                rows: None,
            };
        }
    }

    pub fn len(&self) -> usize {
        self.inner.d().quads.read_unpoisoned().len()
    }

    /// A number unique to this store among the stores of this process, as
    /// [`Snapshot::store_id`] of its snapshots.
    pub fn store_id(&self) -> u64 {
        self.inner.id
    }

    /// A number that changes whenever the quads change (each commit and bulk load), for
    /// caches of what is derived from them: equal generations mean the same data.
    pub fn generation(&self) -> u64 {
        self.inner
            .generation
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Commits and checkpoints since the store opened (see [`WriteStats`]).
    pub fn write_stats(&self) -> WriteStats {
        use std::sync::atomic::Ordering::Relaxed;
        let c = &self.inner.write_counts;
        let seconds = |n: &std::sync::atomic::AtomicU64| n.load(Relaxed) as f64 / 1e9;
        WriteStats {
            commits: c.commits.load(Relaxed),
            commit_seconds: seconds(&c.commit_nanos),
            slow_commits: c.slow_commits.load(Relaxed),
            checkpoints: c.checkpoints.load(Relaxed),
            checkpoint_seconds: seconds(&c.checkpoint_nanos),
            last_checkpoint_seconds: seconds(&c.last_checkpoint_nanos),
        }
    }

    pub fn memory_use(&self) -> MemoryUse {
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned();
        MemoryUse {
            dictionary: dict.heap_size(),
            quads: self.inner.d().quads.read_unpoisoned().heap_size(),
            terms: dict.len(),
            geometries: self.inner.d().geometries.parsed(),
            geometry_bytes: self.inner.d().geometries.heap_size(),
            // Not waited for: a scan that is finding them holds the lock.
            union_copies: match self.inner.d().union_copies.try_lock() {
                Ok(c) => c
                    .as_ref()
                    .and_then(|(_, f)| f.as_ref())
                    .map_or(0, |f| f.quads_heap_size()),
                Err(_) => 0,
            },
            // Not waited for either: a build holds the lock.
            string_ranks: match self.inner.d().ranks.try_lock() {
                Ok(r) => r.as_ref().map_or(0, |r| r.heap_size()),
                Err(_) => 0,
            },
        }
    }

    pub fn contains<'a>(&self, quad: impl Into<QuadRef<'a>>) -> bool {
        self.snapshot().contains(quad)
    }

    pub fn quads_for_pattern(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
        graph_name: Option<GraphNameRef<'_>>,
    ) -> impl Iterator<Item = Quad> + use<> {
        self.snapshot()
            .quads_for_pattern(subject, predicate, object, graph_name)
    }

    /// How many quads match a pattern, without reading them; see [`Snapshot::estimate_len`].
    pub fn estimate_len(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
        graph_name: Option<GraphNameRef<'_>>,
    ) -> usize {
        self.snapshot()
            .estimate_len(subject, predicate, object, graph_name)
    }

    /// Every quad.
    pub fn iter(&self) -> impl Iterator<Item = Quad> + use<> {
        self.quads_for_pattern(None, None, None, None)
    }

    /// Runs `f` as one transaction: it sees its own writes, and its writes become visible
    /// (and durable, for an on-disk store) together when it returns `Ok`.
    ///
    /// Write through the [`Transaction`] that `f` gets. Any other write to the same store from
    /// inside `f` (an engine's `insert`, `update` or `load`, or another transaction) fails with
    /// [`StoreError::InTransaction`], as it would wait for this transaction to end. Another
    /// thread that writes waits, so don't wait for one in `f`. Reads of the store inside `f`, an
    /// engine's queries too, see the data from before the transaction, not its writes. Writing
    /// to another store is fine.
    pub fn transaction<T, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        Ok(self.transaction_with_changes(f)?.0)
    }

    /// [`Store::transaction`], also returning what the transaction changed.
    pub fn transaction_with_changes<T, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, E>,
    ) -> Result<(T, Changes), E> {
        self.transaction_as(false, f)
    }

    /// [`Store::transaction_with_changes`] for a follower applying its leader's log: it writes
    /// also while the store refuses writes of its own ([`Store::refuse_own_writes`]).
    pub fn transaction_from_leader<T, E: From<StoreError>>(
        &self,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, E>,
    ) -> Result<(T, Changes), E> {
        self.transaction_as(true, f)
    }

    fn transaction_as<T, E: From<StoreError>>(
        &self,
        from_leader: bool,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, E>,
    ) -> Result<(T, Changes), E> {
        let start = std::time::Instant::now();
        let _writing = Writing::new(&self.inner.writing);
        let mut writer = self.lock_writer_as(from_leader)?;
        let locked = start.elapsed();
        let mut txn = Transaction::new(self);
        let result = {
            let _in = compact::InTransaction::new(&self.inner.gate);
            f(&mut txn)?
        };
        // What the caller changed, before the store keeps its entailment up to date.
        self.check_grant(txn.pending.iter())?;
        // A follower takes what its leader took.
        self.keep_entailed(&mut txn, !from_leader)?;
        if !from_leader {
            self.check_write(&txn, true)?;
        }
        // One list from here on: it is the log, the commit and the changes returned (#1563).
        let fold = txn.fold;
        let mut pending = txn.finish();
        if pending.len() >= SORT_CHANGES_FROM {
            use rayon::prelude::*;
            pending
                .signed_mut()
                .par_sort_unstable_by_key(|(q, _)| (q[2], q[0]));
        }
        let changed = start.elapsed();
        // Group commit (#709): the log is synced after the writer lock is let go, so that
        // the transactions queued behind this one share the sync. The transaction is applied
        // first, and becomes visible to readers up to one sync before it is durable; its
        // caller hears back only once it is.
        let mut durable = None;
        if let Some(disk) = writer.as_mut()
            && !pending.is_empty()
        {
            let data = self.inner.d();
            let dict = data.dict.read_unpoisoned();
            let ticket = disk
                .append_unsynced(&pending, |q| decode_quad(&dict, q))
                .map_err(StoreError::from)?;
            durable = Some((Arc::clone(&disk.durable), ticket));
        }
        let logged = start.elapsed();
        let applied = self.commit(&mut pending, true, fold, &mut writer)?;
        let generation = applied.generation;
        drop(writer);
        let applied_at = start.elapsed();
        if let Some((durable, ticket)) = durable {
            durable.wait(ticket).map_err(StoreError::from)?;
        }
        let total = start.elapsed();
        if !pending.is_empty() {
            use std::sync::atomic::Ordering::Relaxed;
            let c = &self.inner.write_counts;
            c.commits.fetch_add(1, Relaxed);
            let removed = pending.len() - pending.count_added();
            c.removed.fetch_add(removed as u64, Relaxed);
            c.commit_nanos
                .fetch_add(u64::try_from(total.as_nanos()).unwrap_or(u64::MAX), Relaxed);
            if total >= SLOW_COMMIT {
                c.slow_commits.fetch_add(1, Relaxed);
            }
        }
        if total >= SLOW_COMMIT {
            // Where the time of a slow commit went, for #437.
            tripletrail_geo::messages::warning(format_args!(
                "tripletrail-store: slow commit of {} changes: {} ms (waiting for the writer lock {} ms, \
                 changes and term lookups {} ms, write-ahead log {} ms, applying {} ms, \
                 syncing the log {} ms{}{}{})",
                pending.len(),
                total.as_millis(),
                locked.as_millis(),
                (changed - locked).as_millis(),
                (logged - changed).as_millis(),
                (applied_at - logged - applied.checkpoint).as_millis(),
                (total - applied_at).as_millis(),
                match applied.folded {
                    Some(folded) => format!(" {folded}"),
                    None => String::new(),
                },
                if applied.checkpoint.is_zero() {
                    String::new()
                } else {
                    format!(", checkpoint {} ms", applied.checkpoint.as_millis())
                },
                if self.is_merging() {
                    ", a merge runs in the background"
                } else {
                    ""
                },
            ));
        }
        Ok((
            result,
            Changes {
                quads: pending,
                inner: Some(Arc::clone(&self.inner)),
                generation,
            },
        ))
    }

    /// Brings the entailment the store keeps, if any, up to date in `txn`. With `limited`,
    /// the write is refused when that takes too long or gives too much.
    fn keep_entailed(&self, txn: &mut Transaction<'_>, limited: bool) -> Result<(), StoreError> {
        if !txn.entailed
            && let Some((into, regime)) = self.kept_entailment()
        {
            // On half the cores (#1036): reads answer meanwhile, from the last commit, and an
            // OWL 2 RL removal entails the whole store again.
            let cancelled = entail::write_cancelled();
            let deadline = entail::write_deadline().filter(|_| txn.pending.len() <= SMALL_LOAD);
            let stop = || {
                limited && (cancelled() || deadline.is_some_and(|d| std::time::Instant::now() >= d))
            };
            let mut bounds = entail::Bounds::new(&stop);
            if limited {
                let written = txn.pending.iter().filter(|(_, added)| *added).count();
                bounds = bounds.at_most(entail::most_inferred(txn.base.len(), written));
            }
            maintain_pool().install(|| txn.maintain(into.as_ref(), regime, &bounds))?;
        }
        Ok(())
    }

    /// Refuses a transaction's changes past the write grant of this thread ([`grant`]): an
    /// added quad in a graph the caller may not add to, or a removed one in a graph it may
    /// not remove from. Without a grant for this store, nothing is looked at.
    fn check_grant(
        &self,
        pending: impl IntoIterator<Item = ([u64; 4], bool)>,
    ) -> Result<(), StoreError> {
        let Some(grant) = grant::active(self.store_id()) else {
            return Ok(());
        };
        let ids = |set: &grant::GraphSet| -> rustc_hash::FxHashSet<u64> {
            let mut ids: rustc_hash::FxHashSet<u64> = set
                .named
                .iter()
                .filter_map(|n| self.term_id(n.as_ref().into()))
                .map(|id| id.0)
                .collect();
            if set.default_graph {
                ids.insert(0);
            }
            ids
        };
        let insert = grant.insert.as_ref().map(ids);
        let remove = grant.remove.as_ref().map(ids);
        for (q, added) in pending {
            let allowed = if added { &insert } else { &remove };
            if allowed.as_ref().is_none_or(|a| a.contains(&q[3])) {
                continue;
            }
            let graph = match q[3] {
                0 => "the default graph".to_owned(),
                g => format!(
                    "the graph {}",
                    decode_term(&self.inner.d().dict.read_unpoisoned(), g)
                ),
            };
            let message = if added {
                format!("The write adds to {graph}, to which you may not add")
            } else {
                format!("The write removes from {graph}, from which you may not remove")
            };
            // A route checks its writes before they run: one that did not is a bug, which
            // shows in the server's tests (here only refused).
            #[cfg(not(test))]
            debug_assert!(
                !grant.strict,
                "{message}: a write path did not check the caller's grants"
            );
            return Err(StoreError::Forbidden(message));
        }
        Ok(())
    }

    /// Applies a transaction's writes. The caller holds the writer lock. `fold`: into the
    /// segments, however small the delta (see [`FOLD_ENTAILED`]).
    fn commit(
        &self,
        pending: &mut NetChanges,
        may_checkpoint: bool,
        fold: bool,
        writer: &mut Option<persist::Disk>,
    ) -> Result<Applied, StoreError> {
        let mut applied = Applied::default();
        if pending.is_empty() {
            return Ok(applied);
        }
        self.note_write();
        if fold || self.inner.d().quads.read_unpoisoned().delta_len() + pending.len() >= COMPACT_AT
        {
            // A write that fills the delta is folded into the segments with it in one pass,
            // outside the lock so readers aren't held up; only this writer changes quads.
            let data = self.inner.d();
            let mut quads = data.quads.read_unpoisoned().clone();
            quads.spill = writer.as_ref().map(|d| Arc::clone(&d.spill));
            applied.folded = Some(quads.fold_in(pending));
            let generation = self.set_quads(quads);
            self.note_touched(generation, pending);
            applied.generation = Some(generation);
        } else {
            // In place: the deltas are only copied if a snapshot still holds them.
            let data = self.inner.d();
            let mut quads = data.quads.write_unpoisoned();
            for (q, present) in pending.iter() {
                if present {
                    quads.insert(q);
                } else {
                    quads.remove(q);
                }
            }
            // Under the lock, so a snapshot's generation is that of its quads.
            let generation = self
                .inner
                .generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1;
            drop(quads);
            self.note_touched(generation, pending);
            applied.generation = Some(generation);
        }
        // The transaction is durable once it is in the log: a checkpoint that fails now is
        // not its failure. The log stays as it is and the next commit tries again.
        if may_checkpoint
            && let Some(disk) = writer.as_mut()
            && self.checkpoint_due(disk)
        {
            let start = std::time::Instant::now();
            if let Err(e) = self.checkpoint_with(disk, false) {
                tripletrail_geo::messages::warning(format_args!(
                    "tripletrail-store: checkpoint failed, keeping the write-ahead log: {e}"
                ));
            }
            applied.checkpoint = start.elapsed();
        }
        if may_checkpoint {
            self.merge_in_background(writer);
        }
        Ok(applied)
    }

    /// Starts folding the runs that compactions wrote into the segments, on a thread of its
    /// own (#218), unless one is running: reads merge every run in, so the fewer the better.
    /// The thread builds the new segments one permutation after another, then puts them in
    /// place under the writer lock; runs written meanwhile stay, and another merge starts
    /// for them. The caller holds the writer lock.
    fn merge_in_background(&self, writer: &Option<persist::Disk>) {
        use std::sync::atomic::Ordering::SeqCst;
        merge_in_background(&self.inner, writer, false);
        if writer.is_some()
            && !self.inner.read_only
            && self.inner.d().quads.read_unpoisoned().has_idle_runs()
            && !self.inner.idle_watch.swap(true, SeqCst)
        {
            watch_idle(&self.inner);
        }
    }

    /// Notes a write, which restarts the wait for idleness (#442). A merge started because
    /// the store was idle goes on: stopping it at every write made a store written once a
    /// minute start its rewrite over and over, without end. It is limited to segments of
    /// [`index::IDLE_MERGE_MAX`] quads, whose merge is short, and only its last moment, under
    /// the writer lock, holds up writes.
    fn note_write(&self) {
        self.inner
            .last_write
            .store(now_ms(), std::sync::atomic::Ordering::SeqCst);
    }

    /// Runs of every permutation, for tests.
    #[doc(hidden)]
    pub fn run_count(&self) -> usize {
        self.inner.d().quads.read_unpoisoned().run_count()
    }

    /// Sets, for the whole process, how long a store with runs goes without writes before
    /// they are merged (30 s by default). For tests.
    #[doc(hidden)]
    pub fn set_idle_merge_after(after: std::time::Duration) {
        IDLE_MERGE_AFTER.store(
            after.as_millis() as u64,
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    /// Turns merging runs into the segments in the background on or off, waiting for a
    /// merge that is running. For tests that look at the files of a checkpoint.
    #[doc(hidden)]
    pub fn set_background_merges(&self, on: bool) {
        self.inner
            .background_merges
            .store(on, std::sync::atomic::Ordering::SeqCst);
        self.wait_for_merges();
    }

    /// Sets, for the whole process, how much memory a bulk load into a store on disk may use
    /// to sort its quads, in bytes. A load of more quads than fit sorts them on disk (an
    /// external sort) and writes the indexes straight to files, so its memory stays within
    /// the limit apart from the dictionary. No limit by default: every quad is sorted in
    /// memory, which is fastest when they fit.
    pub fn set_memory_limit(bytes: usize) {
        index::set_memory_limit(bytes);
    }

    /// The limit [`Store::set_memory_limit`] set, if any (`--memory-limit`): the server also
    /// sizes the map's facet indexes from it (#809).
    pub fn memory_limit() -> Option<usize> {
        index::memory_limit()
    }

    /// Sets, for the whole process, the number of quads from which a compaction writes runs
    /// rather than rewriting the permutations. For tests of runs on small stores.
    #[doc(hidden)]
    pub fn set_runs_from(quads: usize) {
        index::set_runs_from(quads);
    }

    /// Whether a merge of runs into the segments runs in the background.
    #[doc(hidden)]
    pub fn is_merging(&self) -> bool {
        self.inner.merging.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until no merge runs in the background.
    #[doc(hidden)]
    pub fn wait_for_merges(&self) {
        while self.inner.merging.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Sets the size of the write-ahead log (in bytes) beyond which a commit folds it into a
    /// new checkpoint; 256 MB by default. Does nothing on an in-memory store.
    pub fn set_checkpoint_log_size(&self, bytes: u64) {
        if let Some(disk) = self.inner.writer.lock_unpoisoned().as_mut() {
            disk.checkpoint_at = bytes;
        }
    }

    pub fn insert<'a>(&self, quad: impl Into<QuadRef<'a>>) -> Result<bool, StoreError> {
        let quad = quad.into();
        self.transaction(|t| Ok(t.insert(quad)))
    }

    pub fn remove<'a>(&self, quad: impl Into<QuadRef<'a>>) -> Result<bool, StoreError> {
        let quad = quad.into();
        self.transaction(|t| Ok(t.remove(quad)))
    }

    /// Adds quads in one transaction.
    pub fn extend(&self, quads: impl IntoIterator<Item = Quad>) -> Result<(), StoreError> {
        self.transaction(|t| {
            for q in quads {
                t.insert(q.as_ref());
            }
            Ok(())
        })
    }

    /// Keeps graph `into` holding the RDFS entailment of the other graphs (#187), or stops
    /// (`None`). From then on every transaction brings it up to date before it commits, in
    /// the same commit: added data by deriving from the added triples only, while the schema
    /// (`rdfs:subClassOf`, `rdfs:subPropertyOf`, `rdfs:domain`, `rdfs:range`) stays as it
    /// was; anything else (a removal, a schema change) by entailing again
    /// ([`Transaction::entail_rdfs`]), which writes only the difference. A bulk load entails
    /// before it is put in place. A write that leads to too many triples
    /// ([`entail::most_inferred`]), or takes too long ([`entail::limit_writes`]), is refused
    /// and leaves the store as it is. Writes into `into` itself are not kept: it is the reasoner's. Setting it
    /// does not entail; run [`Transaction::entail_rdfs`] once.
    pub fn set_rdfs_entailment(&self, into: Option<NamedNode>) {
        self.set_entailment(into, entail::Regime::Rdfs);
    }

    /// [`Store::set_rdfs_entailment`] under a regime. Under OWL 2 RL, a transaction that only
    /// adds triples is entailed from them; one that removes any, or adds schema (a triple
    /// with an RDFS or OWL term as predicate, or as the object of `rdf:type`), or adds
    /// `owl:sameAs` or a value of a functional or key property, entails again.
    pub fn set_entailment(&self, into: Option<NamedNode>, regime: entail::Regime) {
        *self.inner.rdfs_into.write_unpoisoned() = into.map(|g| (g, regime));
    }

    /// The graph the store keeps its entailment in, if any (see
    /// [`Store::set_rdfs_entailment`] and [`Store::set_entailment`]).
    pub fn rdfs_entailment(&self) -> Option<NamedNode> {
        self.kept_entailment().map(|(g, _)| g)
    }

    /// The graph the store keeps its entailment in and the rules, if any.
    pub fn kept_entailment(&self) -> Option<(NamedNode, entail::Regime)> {
        self.inner.rdfs_into.read_unpoisoned().clone()
    }

    /// What the entailment the store keeps, if any, changes by once `index`, with `added`
    /// quads more than the store, is put in place: made before that, so that a load that leads
    /// to too much leaves the store as it is. The caller holds the writer lock.
    fn entail_load(
        &self,
        index: &QuadIndex,
        added: usize,
    ) -> Result<Option<QuadChanges>, StoreError> {
        let Some((into, regime)) = self.kept_entailment() else {
            return Ok(None);
        };
        self.inner.load.set(LoadPhase::Entailing);
        let started = std::time::Instant::now();
        let mut txn = Transaction::new(self);
        let held = std::mem::replace(&mut txn.base, index.clone()).len();
        let g = txn.entailed_graph(into.as_ref());
        let cancelled = entail::write_cancelled();
        let bounds = entail::Bounds::new(&*cancelled).at_most(entail::most_inferred(held, added));
        let changes = entailed_changes(&txn.view(), g, regime, &bounds);
        self.inner.load.steps.since("entail", started);
        match changes {
            Some((changes, _)) => Ok(Some(changes)),
            None => Err(stopped(&bounds)),
        }
    }

    /// Puts `index`, the quads after a bulk load of `added`, in place, with what follows from
    /// it by the entailment the store keeps.
    fn write_entailed_load(
        &self,
        index: QuadIndex,
        added: usize,
        writer: &mut Option<persist::Disk>,
        steps: &Arc<steps::Steps>,
        sorting: std::time::Instant,
    ) -> Result<(), StoreError> {
        let entailed = self.entail_load(&index, added)?;
        self.write_load(index, writer, steps, sorting)?;
        if let Some(changes) = entailed {
            let mut txn = Transaction::new(self);
            txn.take_entailed(changes);
            self.log_and_commit(txn, writer)?;
        }
        Ok(())
    }

    /// Logs `txn` and applies it. The caller holds the writer lock.
    fn log_and_commit(
        &self,
        txn: Transaction<'_>,
        writer: &mut Option<persist::Disk>,
    ) -> Result<(), StoreError> {
        let fold = txn.fold;
        let mut pending = txn.finish();
        if let Some(disk) = writer.as_mut()
            && !pending.is_empty()
        {
            let data = self.inner.d();
            let dict = data.dict.read_unpoisoned();
            disk.append(&pending, |q| decode_quad(&dict, q))?;
        }
        self.commit(&mut pending, true, fold, writer)?;
        Ok(())
    }

    /// Removes every quad.
    pub fn clear(&self) -> Result<(), StoreError> {
        let quads: Vec<Quad> = self.iter().collect();
        self.transaction(|t| {
            for q in &quads {
                t.remove(q.as_ref());
            }
            Ok(())
        })
    }

    /// Removes the quads of one graph.
    pub fn clear_graph<'a>(&self, graph: impl Into<GraphNameRef<'a>>) -> Result<(), StoreError> {
        let quads: Vec<Quad> = self
            .quads_for_pattern(None, None, None, Some(graph.into()))
            .collect();
        self.transaction(|t| {
            for q in &quads {
                t.remove(q.as_ref());
            }
            Ok(())
        })
    }

    pub fn named_graphs(&self) -> Vec<NamedOrBlankNode> {
        let snapshot = self.snapshot();
        snapshot
            .quads
            .graph_ids()
            .into_iter()
            .filter_map(|g| match snapshot.term(TermId(g)) {
                Ok(Term::NamedNode(n)) => Some(n.into()),
                Ok(Term::BlankNode(b)) => Some(b.into()),
                _ => None,
            })
            .collect()
    }

    /// How far the bulk load under way has got: its step, and the quads it has read so far
    /// (#232). Read from another thread, for a progress line of a long load;
    /// [`LoadPhase::Idle`] when no load is running.
    pub fn load_progress(&self) -> LoadProgress {
        self.inner.load.progress()
    }

    /// The steps of the last bulk load, or of the one under way so far, in the order they
    /// ended: wall time and peak memory of each step, and the busy time of the parts that
    /// run side by side within one (#730). The command line's `load` prints them.
    pub fn load_steps(&self) -> Vec<LoadStep> {
        self.inner.load.steps.all()
    }

    /// Loads an RDF document. N-Triples and N-Quads are read in blocks of 64 MB, each parsed on
    /// every core. The data is
    /// added in bulk: one rebuild of the indexes, not one write per quad, and on disk a new
    /// checkpoint rather than a log entry. Not atomic: on a parse error, nothing is added.
    /// A load of at most 100,000 quads into a store that already holds data is applied like a
    /// transaction instead (one log entry on disk), which is much cheaper than a rebuild then.
    pub fn bulk_load(&self, format: RdfFormat, reader: impl Read) -> Result<usize, StoreError> {
        self.bulk_load_with(RdfParser::from_format(format), reader)
    }

    /// [`Store::bulk_load`] with a configured parser (base IRI, default graph...). Blank node
    /// labels are kept as written: see [`Store::bulk_load_with_blank_nodes`].
    pub fn bulk_load_with(
        &self,
        parser: RdfParser,
        reader: impl Read,
    ) -> Result<usize, StoreError> {
        self.bulk_load_with_blank_nodes(parser, reader, BlankNodes::Keep)
    }

    /// [`Store::bulk_load_with`], with the document's blank nodes its own or not (#840).
    /// Scoping is done here and not with [`RdfParser::rename_blank_nodes`]: N-Triples and
    /// N-Quads are parsed in parts, and each part would rename on its own.
    pub fn bulk_load_with_blank_nodes(
        &self,
        parser: RdfParser,
        mut reader: impl Read,
        blank_nodes: BlankNodes,
    ) -> Result<usize, StoreError> {
        let scope = match blank_nodes {
            BlankNodes::PerLoad => Some(labels::Scope::new()),
            BlankNodes::Keep => None,
        };
        let scope = scope.as_ref();
        let mut writer = self.lock_writer()?;
        let _load = self.inner.load.start();
        let format = parser.format();
        let threads = rayon::current_num_threads();
        let sorter = Sorter::new(writer.as_ref().map(|d| Arc::clone(&d.spill)));
        let started = std::time::Instant::now();
        // The time the parsing thread spends reading the input and waiting for the
        // dictionary to take its batches; the rest of its time is parsing.
        let (mut input, mut handing) = (steps::Busy::default(), steps::Busy::default());
        // The parsing of N-Triples and N-Quads blocks, on their own threads (#775).
        let mut parse = steps::Busy::default();
        let ids = if matches!(format, RdfFormat::NTriples | RdfFormat::NQuads) && threads > 1 {
            // Read a block at a time, so the text and the parsed terms of only a few blocks
            // are in memory at once. The parts of a block are parsed on every core, each into
            // a batch of dictionary keys, while another thread adds the keys of the blocks
            // parsed so far to the dictionary.
            self.intern_pipelined(sorter, |tx| {
                // The block grows as text comes in: a body of a few hundred bytes made a
                // zero-filled block of 64 MB, 40 ms under the writer lock (#702).
                // `block[..filled]` holds the text read so far; the rest is zeroed room,
                // kept from block to block.
                let (mut block, mut filled) = (Vec::new(), 0);
                // Each block is parsed on its own thread while this one reads the next: a
                // pipe holds only 64 KB, so its writer would wait for the whole parse (#775).
                let mut spare = Vec::new();
                std::thread::scope(|threads_scope| -> Result<(), StoreError> {
                    // With where the text it parses ends.
                    let mut parsing: Option<(std::thread::ScopedJoinHandle<'_, _>, usize)> = None;
                    // Takes a parsed block's times, and its text back to read into again, and
                    // whether the dictionary's thread took its batches.
                    let mut lines = 0;
                    let whole = parser.clone();
                    let mut finish_parsed =
                        |parsed: Parsed, end: usize| -> Result<(Vec<u8>, bool), StoreError> {
                            parse.0 += parsed.parse;
                            handing.0 += parsed.handing;
                            lines += parsed.result.map_err(|e| {
                                error_with_line(whole.clone(), &parsed.text[..end], lines)
                                    .unwrap_or(e)
                            })?;
                            Ok((parsed.text, parsed.sent))
                        };
                    loop {
                        let size = PARSE_BLOCK.max(filled * 2);
                        input.time(|| fill_block(&mut reader, &mut block, &mut filled, size))?;
                        let done = filled < size;
                        // Parse up to the last line end; the rest starts the next block.
                        let end = if done {
                            filled
                        } else {
                            match block[..filled].iter().rposition(|&b| b == b'\n') {
                                Some(i) => i + 1,
                                None => continue, // one line longer than the block: read more
                            }
                        };
                        // Waits for the block before, so the batches stay in order.
                        if let Some((before, end)) = parsing.take() {
                            let parsed = before
                                .join()
                                .unwrap_or_else(|e| std::panic::resume_unwind(e));
                            let sent;
                            (spare, sent) = finish_parsed(parsed, end)?;
                            if !sent {
                                return Ok(());
                            }
                        }
                        // The rest moves to the start of the other block, which is read next.
                        let rest = filled - end;
                        if spare.len() < rest {
                            spare.resize(rest, 0);
                        }
                        spare[..rest].copy_from_slice(&block[end..filled]);
                        let text = std::mem::replace(&mut block, std::mem::take(&mut spare));
                        filled = rest;
                        if done {
                            // The last block (and a small body's only one, #702) is parsed on
                            // this thread: there is nothing left to read meanwhile.
                            let parsed = parse_block(parser.clone(), text, end, threads, scope, tx);
                            finish_parsed(parsed, end)?;
                            return Ok(());
                        }
                        let parser = parser.clone();
                        parsing = Some((
                            threads_scope
                                .spawn(move || parse_block(parser, text, end, threads, scope, tx)),
                            end,
                        ));
                    }
                })
            })?
        } else {
            // Turtle, RDF/XML...: this thread parses and writes each term's dictionary key,
            // while another adds the keys of the quads parsed so far to the dictionary. (The
            // quads are dropped on the thread that made them: freeing them on the other one is
            // slower than the whole hand-over gains.)
            self.intern_pipelined(sorter, |tx| {
                let mut batch = KeyBatch::default();
                let mut key = Vec::new();
                for q in parser
                    .for_reader(reader)
                    .with_document_loader(no_remote_context)
                {
                    batch.push(q?.as_ref(), scope, &mut key);
                    if (batch.terms.len() >= 4 * PARSE_BATCH || batch.bytes.len() >= PARSE_BLOCK)
                        && handing
                            .time(|| tx.send(vec![std::mem::take(&mut batch).complete()]))
                            .is_err()
                    {
                        return Ok(());
                    }
                }
                if !batch.terms.is_empty() {
                    let _ = handing.time(|| tx.send(vec![batch.complete()]));
                }
                Ok(())
            })?
        };
        let read = started.elapsed();
        let steps = &self.inner.load.steps;
        steps.record("read", read);
        steps.record("read/input", input.0);
        // N-Triples and N-Quads blocks are parsed while the next is read; other formats are
        // parsed on this thread, between its reads.
        if parse.0.is_zero() {
            steps.record("read/parse", read.saturating_sub(input.0 + handing.0));
        } else {
            steps.record("read/parse", parse.0);
        }
        let added = self.bulk_finish(ids, &mut writer)?;
        drop(writer);
        Ok(added)
    }

    /// Runs `produce`, which sends batches of parsed terms (a few at a time), while another thread adds their
    /// keys to the dictionary; returns the ids of the quads, in order.
    fn intern_pipelined(
        &self,
        mut ids: Sorter,
        produce: impl FnOnce(&std::sync::mpsc::SyncSender<Vec<KeyBatch>>) -> Result<(), StoreError>,
    ) -> Result<Sorter, StoreError> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<KeyBatch>>(2);
        let (produced, ids) = std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let mut ordinals = Vec::new();
                let [mut lookup, mut add, mut sort, mut spill] = [steps::Busy::default(); 4];
                for batch in rx.into_iter().flatten() {
                    let found = steps::Busy::time(&mut lookup, || self.find_keys(&batch));
                    let started = std::time::Instant::now();
                    let data = self.inner.d();
                    let mut dict = data.dict_write();
                    // In the order the batch first has them, so the ordinals are those of
                    // adding the terms one by one.
                    ordinals.clear();
                    ordinals.extend(batch.keys().enumerate().map(
                        |(k, (key, h))| match found.get(k) {
                            Some(&Some(o)) => o,
                            _ => dict.get_or_insert_hashed(key, h).0,
                        },
                    ));
                    let id = |t: &BatchTerm| match *t {
                        BatchTerm::Id(id) => id,
                        BatchTerm::Key(kind, k) => {
                            TermId::new(kind, u64::from(ordinals[k as usize])).0
                        }
                    };
                    add.0 += started.elapsed();
                    self.inner.load.add(batch.terms.len() as u64 / 4);
                    steps::Busy::time(&mut sort, || {
                        for q in batch.terms.chunks_exact(4) {
                            ids.push([id(&q[0]), id(&q[1]), id(&q[2]), id(&q[3])]);
                        }
                    });
                    steps::Busy::time(&mut spill, || map_dict_tail(&mut dict, ids.spill()));
                }
                let steps = &self.inner.load.steps;
                let parts: [(&str, steps::Busy); 4] = [
                    ("read/look up", lookup),
                    ("read/add terms", add),
                    ("read/ids and sorted runs", sort),
                    ("read/dictionary to disk", spill),
                ];
                for (name, busy) in parts {
                    steps.record(name, busy.0);
                }
                ids
            });
            let produced = produce(&tx);
            drop(tx);
            (
                produced,
                // Its panic, if it had one, goes on here.
                worker
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e)),
            )
        });
        produced?;
        Ok(ids)
    }

    /// The ordinals of the keys of `batch` already in the dictionary, in order (`None` for a
    /// new key), looked up on [`lookup_pool`]; empty while the dictionary is all on the heap.
    /// Once a load's keys are in mapped files, a key seen before is read back from its file,
    /// at random: one at a time, on the thread that adds the keys, each read waited alone, and
    /// on a network volume that thread did about 560 reads a second (#232: a load of 5B
    /// triples read 7.8 TB in 39 hours with a third of a core busy). Here they wait side by
    /// side, and the adding thread then finds them without reading again.
    fn find_keys(&self, batch: &KeyBatch) -> Vec<Option<u32>> {
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned();
        if dict.mapped_size() == 0 {
            return Vec::new();
        }
        let keys: Vec<(&[u8], u64)> = batch.keys().collect();
        lookup_pool().install(|| {
            keys.par_chunks(LOOKUP_CHUNK)
                .flat_map_iter(|chunk| chunk.iter().map(|&(key, h)| dict.get_hashed(key, h)))
                .collect()
        })
    }

    /// The ids of the quads of `batches`, adding their new terms to the dictionary: the terms
    /// of a batch are looked up on every core, then the new ones added in order.
    fn intern_batches(
        &self,
        batches: impl IntoIterator<Item = Vec<Quad>>,
        mut sorter: Sorter,
    ) -> Sorter {
        let mut ids: Vec<[u64; 4]> = Vec::new();
        for batch in batches {
            ids.clear();
            self.intern_into(&batch, &mut ids);
            self.inner.load.add(batch.len() as u64);
            for &q in &ids {
                sorter.push(q);
            }
            map_dict_tail(&mut self.inner.d().dict_write(), sorter.spill());
        }
        sorter
    }

    /// Runs `f`, whose parallel iterators do lookups, on [`lookup_pool`] when the store maps
    /// checkpoint files, so that the cold reads of a store just opened wait side by side
    /// (#437); otherwise here.
    fn on_lookup_threads<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        if self.mapped_size() > 0 {
            lookup_pool().install(f)
        } else {
            f()
        }
    }

    /// Appends the ids of `batch` to `ids`, adding new terms to the dictionary: the terms are
    /// looked up in parallel (see [`Store::on_lookup_threads`]), then the new ones added in
    /// order.
    fn intern_into(&self, batch: &[Quad], ids: &mut Vec<[u64; 4]>) {
        let slotted: Vec<Vec<[Slot; 4]>> = self.on_lookup_threads(|| {
            let data = self.inner.d();
            let dict = data.dict.read_unpoisoned();
            batch
                .par_chunks(LOOKUP_CHUNK)
                .map(|chunk| {
                    let mut key = Vec::new();
                    chunk
                        .iter()
                        .map(|q| slots(&dict, q.as_ref(), &mut key))
                        .collect()
                })
                .collect()
        });
        let data = self.inner.d();
        let mut dict = data.dict_write();
        for quad in slotted.into_iter().flatten() {
            ids.push(quad.map(|slot| match slot {
                Slot::Id(id) => id,
                Slot::New(kind, key) => TermId::new(kind, u64::from(dict.get_or_insert(&key).0)).0,
            }));
        }
    }

    /// Adds quads in bulk, like [`Store::bulk_load`].
    pub fn bulk_load_quads(&self, quads: impl IntoIterator<Item = Quad>) -> Result<(), StoreError> {
        let mut writer = self.lock_writer()?;
        let _load = self.inner.load.start();
        let mut sorter = Sorter::new(writer.as_ref().map(|d| Arc::clone(&d.spill)));
        let started = std::time::Instant::now();
        let mut interner = Interner::new(self);
        for q in quads {
            sorter.push(interner.quad(q.as_ref()));
            self.inner.load.add(1);
        }
        drop(interner);
        self.inner.load.steps.since("read", started);
        self.bulk_finish(sorter, &mut writer)?;
        drop(writer);
        Ok(())
    }

    /// Adds quads in bulk, a batch at a time: the terms of a batch are looked up in the
    /// dictionary in parallel, as N-Triples are by [`Store::bulk_load_with`].
    pub fn bulk_load_quad_batches(
        &self,
        batches: impl IntoIterator<Item = Vec<Quad>>,
    ) -> Result<usize, StoreError> {
        let mut writer = self.lock_writer()?;
        let _load = self.inner.load.start();
        let sorter = Sorter::new(writer.as_ref().map(|d| Arc::clone(&d.spill)));
        let started = std::time::Instant::now();
        let ids = self.intern_batches(batches, sorter);
        self.inner.load.steps.since("read", started);
        let added = self.bulk_finish(ids, &mut writer)?;
        drop(writer);
        Ok(added)
    }

    /// Rebuilds the indexes with `ids` added. The caller holds the writer lock.
    ///
    /// A small load into a store that holds data is applied like a transaction instead: the
    /// quads go to the deltas and, on disk, to the write-ahead log, rather than rebuilding
    /// every permutation and writing a whole checkpoint for a few triples.
    fn bulk_finish(
        &self,
        sorter: Sorter,
        writer: &mut Option<persist::Disk>,
    ) -> Result<usize, StoreError> {
        // A bulk load is not checked quad by quad: under a write grant that limits adding
        // ([`grant`]) it is refused whole. No route bulk-loads for such a caller.
        if let Some(grant) = grant::active(self.store_id())
            && grant.insert.is_some()
        {
            #[cfg(not(test))]
            debug_assert!(!grant.strict, "a bulk load under a limited write grant");
            return Err(StoreError::Forbidden(
                "A bulk load needs the right to write every graph".to_owned(),
            ));
        }
        let added = sorter.len();
        if self.checks_writes() {
            if sorter.spilled() || added > SMALL_LOAD {
                return Err(StoreError::LoadNotChecked(added));
            }
            return self.load_as_transaction(sorter, writer);
        }
        // What follows from the added triples, rather than from the whole store again.
        if self.kept_entailment().is_some() && !sorter.spilled() && added <= SMALL_LOAD {
            return self.load_as_transaction(sorter, writer);
        }
        self.inner.load.set(LoadPhase::Sorting);
        let steps = Arc::clone(&self.inner.load.steps);
        let sorting = std::time::Instant::now();
        // A load that goes into a checkpoint rather than the log waits for the check of a
        // large store's files (#436) before it changes anything, so that a load refused for
        // damage leaves the store as it was.
        if writer.is_some() && (sorter.spilled() || added > SMALL_LOAD || self.is_empty()) {
            self.wait_verified()?;
        }
        self.note_write();
        if sorter.spilled() {
            // More quads than the memory limit lets us sort at once: every permutation is
            // rebuilt by an external sort, with the store's quads merged in.
            let data = self.inner.d();
            let mut current = data.quads.read_unpoisoned().clone();
            current.spill = writer.as_ref().map(|d| Arc::clone(&d.spill));
            current.compact();
            let index = QuadIndex::from_sorter(sorter, Some(&current), Some(&steps));
            drop(current);
            self.write_entailed_load(index, added, writer, &steps, sorting)?;
            return Ok(added);
        }
        let mut ids = sorter.into_vec();
        if added <= SMALL_LOAD && !self.is_empty() {
            ids.sort_unstable();
            ids.dedup();
            let snapshot = self.snapshot();
            ids.retain(|q| !snapshot.quads.contains(q));
            drop(snapshot);
            let mut pending = NetChanges::added(ids);
            steps.since("sort", sorting);
            self.inner.load.set(LoadPhase::Writing);
            let writing = std::time::Instant::now();
            if let Some(disk) = writer.as_mut()
                && !pending.is_empty()
            {
                let data = self.inner.d();
                let dict = data.dict.read_unpoisoned();
                disk.append(&pending, |q| decode_quad(&dict, q))?;
            }
            self.commit(&mut pending, true, false, writer)?;
            steps.since("write", writing);
            return Ok(added);
        }
        let data = self.inner.d();
        let mut current = data.quads.read_unpoisoned().clone();
        current.spill = writer.as_ref().map(|d| Arc::clone(&d.spill));
        current.compact();
        // A load small next to the store goes into a run of each permutation (#218).
        if current.merges_in(added) {
            ids.par_sort_unstable();
            ids.dedup();
            ids.retain(|q| !current.contains(q));
            current.merge_in(&ids);
            self.write_entailed_load(current, added, writer, &steps, sorting)?;
            self.merge_in_background(writer);
            return Ok(added);
        }
        if current.len() > 0 {
            ids.extend(current.iter());
        }
        let index = QuadIndex::from_quads(ids);
        self.write_entailed_load(index, added, writer, &steps, sorting)?;
        Ok(added)
    }

    /// [`Store::bulk_finish`] as a transaction, also into an empty store: checked, and
    /// refused whole.
    fn load_as_transaction(
        &self,
        sorter: Sorter,
        writer: &mut Option<persist::Disk>,
    ) -> Result<usize, StoreError> {
        let added = sorter.len();
        self.note_write();
        self.inner.load.set(LoadPhase::Writing);
        let mut txn = Transaction::new(self);
        for ids in sorter.into_vec() {
            txn.insert_ids(ids);
        }
        self.keep_entailed(&mut txn, true)?;
        self.check_write(&txn, true)?;
        self.log_and_commit(txn, writer)?;
        Ok(added)
    }

    /// Puts `index`, the quads after a bulk load, in place, and writes its checkpoint if the
    /// store is on disk, timing its files. When that fails the store has the quads of before:
    /// the load is refused, and the next checkpoint must not hold it.
    fn write_load(
        &self,
        index: QuadIndex,
        writer: &mut Option<persist::Disk>,
        steps: &Arc<steps::Steps>,
        sorting: std::time::Instant,
    ) -> Result<(), StoreError> {
        let Some(disk) = writer.as_mut() else {
            self.set_quads(index);
            steps.since("sort", sorting);
            return Ok(());
        };
        let before = self.inner.d().quads.read_unpoisoned().clone();
        self.set_quads(index);
        steps.since("sort", sorting);
        self.inner.load.set(LoadPhase::Writing);
        let writing = std::time::Instant::now();
        let written = disk.mark_load().map_err(StoreError::from).and_then(|()| {
            disk.steps = Some(Arc::clone(steps));
            let written = self.checkpoint_with(disk, true);
            disk.steps = None;
            written
        });
        if let Err(e) = written {
            self.set_quads(before);
            return Err(e);
        }
        steps.since("write", writing);
        Ok(())
    }

    /// The parsed geometry of a geometry literal in the store, parsed on first use.
    pub fn geometry(&self, term: TermRef<'_>) -> Option<Arc<Geom>> {
        let data = self.inner.d();
        let id = match term {
            // The usual case, without copying the text into a key.
            TermRef::Literal(l)
                if l.language().is_none() && dict::is_geometry_datatype(l.datatype().as_str()) =>
            {
                let mut prefix = Vec::with_capacity(l.datatype().as_str().len() + 2);
                prefix.push(Kind::Geometry as u8);
                prefix.extend_from_slice(l.datatype().as_str().as_bytes());
                prefix.push(0);
                let o = data
                    .dict
                    .read_unpoisoned()
                    .get_split(&prefix, l.value().as_bytes())?;
                TermId::new(Kind::Geometry, u64::from(o))
            }
            _ => term_id(&data.dict.read_unpoisoned(), term)?,
        };
        data.geometry(id)
    }

    /// The parsed geometry of the geometry literal with id `id`, parsed (or decoded from the
    /// checkpoint) on first use.
    pub fn geometry_of(&self, id: TermId) -> Option<Arc<Geom>> {
        self.inner.d().geometry(id)
    }

    /// The id of a term in the store, if it is stored (or inline), without a snapshot.
    pub fn term_id(&self, term: TermRef<'_>) -> Option<TermId> {
        term_id(&self.inner.d().dict.read_unpoisoned(), term)
    }

    /// The literal of a dictionary id (a geometry literal, say), without a snapshot.
    pub fn dictionary_term(&self, id: TermId) -> Option<Term> {
        if !id.is_dictionary() {
            return dict::inline_term(id);
        }
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned();
        let o = id.payload();
        (o != 0 && o as usize <= dict.len()).then(|| dict.term(o as u32))
    }

    /// The CRS and bounding box (`[min x, min y, max x, max y]`) of the geometry literal with
    /// id `id`; `Some((crs, None))` for an empty geometry, `None` for one that is not valid.
    /// Read from the box the checkpoint saved for a larger geometry, or from its saved record,
    /// when the geometry was not used yet, so nothing is decoded; otherwise from the parsed
    /// geometry, which is parsed if need be.
    pub fn geometry_bbox(&self, id: TermId) -> Option<(tripletrail_geo::Crs, Option<[f64; 4]>)> {
        use geo::BoundingRect;
        if id.kind() != Kind::Geometry {
            return None;
        }
        let o = id.payload() as u32;
        let parsed = match self.inner.d().geometries.peek(o) {
            Some(g) => g,
            // The box saved with the checkpoint: no record read (#754).
            None if let Some(b) = self.inner.d().geometries.saved_bbox(o) => return Some(b),
            None => match self
                .inner
                .d()
                .geometries
                .saved_record(o)
                .and_then(geobin::bbox)
            {
                Some(b) => return Some(b),
                None if let Some(b) = self
                    .inner
                    .d()
                    .dict
                    .read_unpoisoned()
                    .geometry_record(o)
                    .and_then(geobin::bbox) =>
                {
                    return Some(b);
                }
                // Not saved (a 3D geometry, say): parsed for its box only, and not kept, so
                // building a spatial index does not fill the cache with every geometry.
                None => {
                    let data = self.inner.d();
                    let term = data.dict.read_unpoisoned().term(o);
                    parse_wkt_literal_uncached(&term)
                }
            },
        }?;
        let b = parsed
            .geometry
            .bounding_rect()
            .map(|r| [r.min().x, r.min().y, r.max().x, r.max().y]);
        Some((parsed.crs.clone(), b))
    }

    /// See [`Snapshot::geometry_frame_box`].
    pub fn geometry_frame_box(&self, id: TermId) -> Option<[f32; 4]> {
        self.inner.d().geometry_frame_box(id)
    }

    /// The frame box ([`Store::geometry_frame_box`]) of a projected geometry as the checkpoint
    /// saved it, without computing one: `None` for a geographic geometry and for one written
    /// since the last checkpoint (or by a build with another transform stamp). A read of its
    /// saved record, as [`Store::geometry_bbox`] is.
    pub fn geometry_saved_frame_box(&self, id: TermId) -> Option<[f32; 4]> {
        self.inner.d().geometry_saved_frame_box(id)
    }

    /// Writes a new checkpoint and empties the write-ahead log. No-op for in-memory stores,
    /// and while a large store still checks its files after it opened (see
    /// [`Store::verification`]): the log is kept then. Fails on a damaged store.
    pub fn checkpoint(&self) -> Result<(), StoreError> {
        self.not_in_transaction()?;
        let mut writer = self.inner.writer.lock_unpoisoned();
        if let Some(disk) = writer.as_mut() {
            self.checkpoint_with(disk, false)?;
            self.merge_in_background(&writer);
        }
        Ok(())
    }

    /// [`Store::checkpoint`], only when a transaction was committed to the log since the last
    /// checkpoint: a server that stops without having written anything leaves its
    /// checkpoint as it is (#440). While the files of a large store are still checked after
    /// it opened, waits for the check rather than keep the log (#1560): a server that stops
    /// then would leave every later start to replay it.
    pub fn checkpoint_if_changed(&self) -> Result<(), StoreError> {
        self.not_in_transaction()?;
        let changed =
            |writer: &Option<persist::Disk>| writer.as_ref().is_some_and(|d| d.transactions > 0);
        if !changed(&self.inner.writer.lock_unpoisoned()) {
            return Ok(());
        }
        // Without the writer lock: the check pauses while a write waits for it.
        self.wait_verified()?;
        let mut writer = self.inner.writer.lock_unpoisoned();
        if changed(&writer)
            && let Some(disk) = writer.as_mut()
        {
            self.checkpoint_with(disk, false)?;
            self.merge_in_background(&writer);
        }
        Ok(())
    }

    /// Whether the log has grown past the size at which a commit folds it into a checkpoint.
    /// An online compaction catches up from this log: the checkpoint waits for it, unless
    /// the log grows past four times its size (the compaction then gives up).
    fn checkpoint_due(&self, disk: &persist::Disk) -> bool {
        disk.log_size() > disk.checkpoint_at
            && (!self
                .inner
                .compacting
                .load(std::sync::atomic::Ordering::SeqCst)
                || disk.log_size() > 4 * disk.checkpoint_at)
    }

    /// Folds a log grown past its size into a checkpoint, for when the commit that filled it
    /// could not (#1560): while the files of a large store are checked after it opened, no
    /// checkpoint is written (see [`Store::checkpoint_with`]). With `wait` (the store is
    /// closing), waits for that check first; without, does nothing while it runs. Whether a
    /// checkpoint was written; a failure keeps the log, which the next open replays.
    fn checkpoint_if_due(&self, wait: bool) -> bool {
        let due =
            |disk: &Option<persist::Disk>| disk.as_ref().is_some_and(|d| self.checkpoint_due(d));
        if self.inner.read_only || !due(&self.inner.writer.lock_unpoisoned()) {
            return false;
        }
        if wait && self.wait_verified().is_err() {
            return false;
        }
        let mut writer = self.inner.writer.lock_unpoisoned();
        if !due(&writer) || self.verification() == Verification::Checking {
            return false;
        }
        let Some(disk) = writer.as_mut() else {
            return false;
        };
        match self.checkpoint_with(disk, false) {
            Ok(()) => true,
            Err(e) => {
                tripletrail_geo::messages::warning(format_args!(
                    "tripletrail-store: checkpoint failed, keeping the write-ahead log: {e}"
                ));
                false
            }
        }
    }

    /// Archives each write-ahead log into `dir` when a checkpoint retires it (#222), so that
    /// [`Store::restore`] can replay them onto a base backup ([`Store::save_base`]). `None`
    /// stops archiving. No-op for in-memory and read-only stores.
    pub fn set_wal_archive(&self, dir: Option<PathBuf>) -> Result<(), StoreError> {
        if let Some(dir) = &dir {
            std::fs::create_dir_all(dir)?;
        }
        if let Some(disk) = self.inner.writer.lock_unpoisoned().as_mut() {
            // Each timeline has its own directory: the logs of an earlier incarnation of the
            // dataset (deleted and created again, or restored) are never overwritten.
            disk.archive = match dir {
                Some(dir) => {
                    let dir = dir.join(&disk.timeline);
                    std::fs::create_dir_all(&dir)?;
                    Some(dir)
                }
                None => None,
            };
            if let Some(shipping) = &self.inner.shipping {
                *shipping.archive.lock_unpoisoned() = disk.archive.clone();
            }
        }
        Ok(())
    }

    /// Where the write-ahead log stands (#217): the store's timeline, the generation of the
    /// log being written, and its length known to be on disk. `None` for in-memory and
    /// read-only stores. A follower that has applied a log up to this length holds every
    /// durable commit.
    pub fn log_position(&self) -> Option<LogPosition> {
        let shipping = self.inner.shipping.as_ref()?;
        let (generation, length) = shipping.position();
        Some(LogPosition {
            timeline: shipping.timeline.clone(),
            generation,
            length,
        })
    }

    /// Up to `max` bytes of the write-ahead log of `generation` from `offset` (#217), for a
    /// follower to apply with [`LogScan`] and [`log_changes`]: the log being written only as far as it is on
    /// disk, a retired one (left in the store directory by [`Store::set_log_retention`], or
    /// archived by [`Store::set_wal_archive`]) whole. The bytes may end inside an entry when
    /// cut by `max`.
    pub fn read_log(
        &self,
        generation: u64,
        offset: u64,
        max: usize,
    ) -> Result<LogRead, StoreError> {
        let Some(shipping) = &self.inner.shipping else {
            return Err(StoreError::Unsupported(
                "only a writable on-disk store has a write-ahead log".to_owned(),
            ));
        };
        Ok(match shipping.read(generation, offset, max)? {
            persist::Shipped::Gone => LogRead::Gone,
            persist::Shipped::Read(bytes, end, retired) => LogRead::Bytes {
                bytes,
                end,
                retired,
            },
        })
    }

    /// Where a base backup ([`Store::save_base`]) starts in the chain of write-ahead logs:
    /// the timeline of the store it was taken of, the generation whose log continues it, and
    /// how many transactions of that log it holds already. `None` without a `BASE` file.
    pub fn base_position(path: impl AsRef<Path>) -> Result<Option<(String, u64, u64)>, StoreError> {
        Ok(persist::read_base(path.as_ref())?.map(|b| (b.timeline, b.generation, b.transactions)))
    }

    /// How many retired write-ahead logs a checkpoint leaves in the store directory (#217),
    /// newest first, for followers to read to their end; none by default. No-op for in-memory
    /// and read-only stores.
    pub fn set_log_retention(&self, logs: u64) {
        if let Some(disk) = self.inner.writer.lock_unpoisoned().as_mut() {
            disk.keep_logs = logs;
        }
    }

    /// Deletes the archived logs (in `archive`, as [`Store::set_wal_archive`] keeps them, a
    /// directory per timeline) that no base backup in `bases` needs: in each timeline, the
    /// logs older than the oldest base of that timeline, and every log of a timeline with no
    /// base. Directories in `bases` without a `BASE` file are ignored. Returns how many logs
    /// were deleted.
    pub fn prune_wal_archive(
        archive: impl AsRef<Path>,
        bases: &[PathBuf],
    ) -> Result<usize, StoreError> {
        let mut oldest: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        for base in bases {
            if let Some(b) = persist::read_base(base)? {
                let g = oldest.entry(b.timeline).or_insert(b.generation);
                *g = (*g).min(b.generation);
            }
        }
        let entries = match std::fs::read_dir(archive.as_ref()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let mut removed = 0;
        for timeline in entries.flatten() {
            if !timeline.file_type()?.is_dir() {
                continue;
            }
            let keep_from = timeline
                .file_name()
                .to_str()
                .and_then(|t| oldest.get(t).copied())
                .unwrap_or(u64::MAX);
            for log in std::fs::read_dir(timeline.path())?.flatten() {
                let generation = log.file_name().to_str().and_then(|n| {
                    n.strip_prefix("wal-")?
                        .strip_suffix(".log")?
                        .parse::<u64>()
                        .ok()
                });
                if generation.is_some_and(|g| g < keep_from) {
                    std::fs::remove_file(log.path())?;
                    removed += 1;
                }
            }
            if keep_from == u64::MAX {
                // Empty now, unless something else was put there.
                let _ = std::fs::remove_dir(timeline.path());
            }
        }
        Ok(removed)
    }

    /// Copies the store directory `from` (a closed store, such as a store backup) to the new
    /// directory `to`: every file copied and synced, under a temporary name renamed at the
    /// end. The copy leaves out the lock and backup files, and starts a timeline of its own.
    pub fn copy_dir(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<(), StoreError> {
        // A newer TripleTrail's backup is refused before it is copied (#221).
        persist::check_format(from.as_ref(), false)?;
        persist::copy_store_dir(from.as_ref(), to.as_ref())
    }

    /// [`Store::save_to`], also recording where the copy starts in the chain of write-ahead
    /// logs (a `BASE` file: the generation and the transactions of its log already in the
    /// copy), so that [`Store::restore`] can replay the logs written since onto it. On an
    /// in-memory store it is a plain [`Store::save_to`].
    pub fn save_base(&self, path: impl AsRef<Path>) -> Result<(), StoreError> {
        // A backup of data not checked yet would sum it anew (#436).
        self.wait_verified()?;
        let writer = self.inner.writer.lock_unpoisoned();
        let position = writer.as_ref().map(persist::Disk::position);
        self.save_locked(path.as_ref())?;
        if let Some(position) = position {
            persist::write_base(path.as_ref(), &position)?;
        }
        Ok(())
    }

    /// Builds a new store at `target` from a base backup (a directory [`Store::save_base`]
    /// wrote) and the write-ahead logs written since, found in `logs` (archive directories,
    /// or the live store's own directory for its current log), in order. Transactions
    /// committed after `until` are left out; without it, every logged transaction is
    /// replayed; the replay stops at the first transaction committed after `until`, so if the
    /// clock stepped back, later commits with earlier times are left out too. `target` must
    /// not exist. Fails where a bulk load (which goes into a checkpoint, not the log) lies
    /// before the cut-off, as the logs cannot replay it, and where a log is missing from the
    /// chain while a later one exists.
    pub fn restore(
        base: impl AsRef<Path>,
        logs: &[PathBuf],
        until: Option<std::time::SystemTime>,
        target: impl AsRef<Path>,
    ) -> Result<Restored, StoreError> {
        let (base, target) = (base.as_ref(), target.as_ref());
        // Before its logs are scanned: a newer TripleTrail's entries would read as a torn end.
        persist::check_format(base, false)?;
        let Some(persist::Base {
            timeline,
            mut generation,
            transactions: skip,
            time: base_time,
        }) = persist::read_base(base)?
        else {
            return Err(StoreError::Unsupported(format!(
                "{} is not a base backup (no BASE file): take one with a store backup of an on-disk dataset",
                base.display()
            )));
        };
        if target.exists() {
            return Err(StoreError::Unsupported(format!(
                "{} exists already",
                target.display()
            )));
        }
        let until = until.map(|t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64)
        });
        if until.is_some_and(|u| u < base_time) {
            return Err(StoreError::Unsupported(format!(
                "{} was taken after that time: restore from an older base backup",
                base.display()
            )));
        }
        // Only the logs of the base's timeline: an archive directory's subdirectory for it, a
        // live store directory of that timeline, or a directory named after it.
        let logs: Vec<PathBuf> = logs
            .iter()
            .flat_map(|d| {
                let sub = d.join(&timeline);
                let own = persist::timeline_of(d).map_or_else(
                    || d.file_name().is_some_and(|n| *n == *timeline),
                    |t| t == timeline,
                );
                [sub.is_dir().then_some(sub), own.then(|| d.clone())]
            })
            .flatten()
            .collect();
        let logs = logs.as_slice();
        persist::copy_store_dir(base, target)?;
        // Removes the half-built target when the restore stops with an error.
        struct Cleanup<'a>(Option<&'a Path>);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if let Some(target) = self.0 {
                    let _ = std::fs::remove_dir_all(target);
                }
            }
        }
        let mut cleanup = Cleanup(Some(target));
        let store = Store::open(target)?;
        let mut restored = Restored::default();
        let mut skip = skip;
        'chain: loop {
            let name = persist::wal_file_name(generation);
            let Some(log) = logs.iter().map(|d| d.join(&name)).find(|p| p.is_file()) else {
                if let Some(later) = persist::later_log(logs, generation) {
                    return Err(StoreError::Unsupported(format!(
                        "{name} is missing but {} exists: the archive has a gap",
                        persist::wal_file_name(later)
                    )));
                }
                break;
            };
            let mut failed = None;
            let mut stop = false;
            persist::scan_log(&log, |entry| {
                match entry {
                    persist::LogEntry::Transaction(time, changes) => {
                        if skip > 0 {
                            skip -= 1;
                            return true;
                        }
                        if let (Some(until), Some(time)) = (until, time)
                            && time > until
                        {
                            stop = true;
                            return false;
                        }
                        let applied = store.transaction(|t| {
                            for (insert, quad) in &changes {
                                if *insert {
                                    t.insert(quad.as_ref());
                                } else {
                                    t.remove(quad.as_ref());
                                }
                            }
                            Ok::<_, StoreError>(())
                        });
                        if let Err(e) = applied {
                            failed = Some(e);
                            return false;
                        }
                        restored.transactions += 1;
                        restored.last_commit = time.or(restored.last_commit);
                    }
                    persist::LogEntry::Load(time) => {
                        if until.is_some_and(|u| time.is_some_and(|t| t > u)) {
                            stop = true;
                            return false;
                        }
                        failed = Some(StoreError::Unsupported(format!(
                            "a bulk load{} went into a checkpoint, not the write-ahead log: \
                             restore from a base backup taken after it, or to a time before it",
                            time.map(|t| format!(" at {t} ms")).unwrap_or_default()
                        )));
                        return false;
                    }
                }
                true
            })?;
            if let Some(e) = failed {
                drop(store);
                return Err(e);
            }
            restored.logs += 1;
            if stop {
                break 'chain;
            }
            generation += 1;
            skip = 0;
        }
        store.checkpoint()?;
        restored.quads = store.len();
        cleanup.0 = None;
        Ok(restored)
    }

    /// Writes the store, as it is now, to a new store directory at `path` that
    /// [`Store::open`] and [`Store::open_read_only`] open without loading anything: one
    /// checkpoint (with the parsed geometries in binary form) and an empty log, synced to disk.
    /// It is written under a temporary name next to `path` and renamed at the end, so `path`
    /// never holds a half-written store; `path` must not exist, or be an empty directory.
    ///
    /// Writes wait until it is done, so it holds exactly the transactions committed when it
    /// started. Works for in-memory and on-disk stores.
    pub fn save_to(&self, path: impl AsRef<Path>) -> Result<(), StoreError> {
        self.wait_verified()?;
        let _writer = self.inner.writer.lock_unpoisoned();
        self.save_locked(path.as_ref())
    }

    /// [`Store::save_to`], with the writer lock held by the caller.
    fn save_locked(&self, path: &Path) -> Result<(), StoreError> {
        let data = self.inner.d();
        let mut quads = data.quads.read_unpoisoned().clone();
        quads.compact();
        let data = self.inner.d();
        let dict = data.dict.read_unpoisoned();
        let encode = |o: u32, out: &mut Vec<u8>| self.inner.d().encode_geometry(&dict, o, out);
        persist::save(path, &dict, &quads, &encode, self.render_wkt())
    }

    /// Writes a checkpoint. While the files of a large store are still checked after it
    /// opened (#436), none is written: it would rewrite data from files not checked yet and
    /// sum it anew, so that damage in it could no longer be found. A commit then keeps its
    /// log, which the next one tries again; with `wait` (a bulk load, which is not in the
    /// log), it waits for the check. Damaged data is never written into a checkpoint.
    fn checkpoint_with(&self, disk: &mut persist::Disk, wait: bool) -> Result<(), StoreError> {
        self.checkpoint_writing(disk, wait, false)
    }

    /// The directory of the current checkpoint, with a key for it (its generation, and the
    /// store's timeline as a number), when the store holds exactly that checkpoint's quads:
    /// nothing was written since it was made or the store opened. For files derived from a
    /// checkpoint and kept beside it, such as the saved spatial index (#491). `None` for a
    /// store in memory or opened read-only, and once a write is in the log.
    pub fn clean_checkpoint(&self) -> Option<(PathBuf, [u64; 2])> {
        let writer = self.inner.writer.lock_unpoisoned();
        clean_checkpoint(writer.as_ref()?)
    }

    /// Calls `hook` with the store, the new checkpoint's directory and its key (as
    /// [`Store::clean_checkpoint`] gives them) after each checkpoint is written, while the
    /// writer's lock keeps the quads as written: for files derived from the checkpoint
    /// (#491). The hook must not write to the store.
    pub fn on_checkpoint(&self, hook: CheckpointHook) {
        self.inner.checkpoint_hooks.lock_unpoisoned().push(hook);
    }

    /// Writes a checkpoint whose every file is written anew in the formats of this build
    /// (#516), waiting for the files of the current one to be checked first. No-op for
    /// in-memory stores.
    pub(crate) fn rewrite_checkpoint(&self) -> Result<(), StoreError> {
        self.rewrite_checkpoint_after(|_, _| Ok(()))
    }

    /// [`Store::rewrite_checkpoint`], calling `before` with the store's directory and
    /// generation first, under the same writer lock.
    pub(crate) fn rewrite_checkpoint_after(
        &self,
        before: impl FnOnce(&Path, u64) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut writer = self.inner.writer.lock_unpoisoned();
        if let Some(disk) = writer.as_mut() {
            self.wait_verified()?;
            before(disk.dir(), disk.generation())?;
            self.checkpoint_writing(disk, true, true)?;
        }
        Ok(())
    }

    /// [`Store::checkpoint_with`]; with `rewrite`, no file of the current checkpoint is
    /// linked into the new one.
    fn checkpoint_writing(
        &self,
        disk: &mut persist::Disk,
        wait: bool,
        rewrite: bool,
    ) -> Result<(), StoreError> {
        if wait {
            self.wait_verified()?;
        } else if self.verification() == Verification::Checking {
            return Ok(());
        }
        self.inner.verification.damaged()?;
        let started = std::time::Instant::now();
        let data = self.inner.d();
        let mut quads = data.quads.read_unpoisoned().clone();
        quads.spill = Some(Arc::clone(&disk.spill));
        quads.compact();
        *self.inner.d().quads.write_unpoisoned() = quads.clone();
        {
            let data = self.inner.d();
            let dict = data.dict.read_unpoisoned();
            let encode = |o: u32, out: &mut Vec<u8>| self.inner.d().encode_geometry(&dict, o, out);
            disk.checkpoint(&dict, &quads, &encode, self.render_wkt(), rewrite)?;
        }
        // The data just written takes the place of its copies on the heap: mapped, it can
        // stay in the page cache or leave it (#218). The writer lock keeps it unchanged.
        match disk.mapped() {
            Ok((pieces, segments)) => {
                let data = self.inner.d();
                let mut dict = data.dict_write();
                dict.replace_saved(pieces);
                dict.note_compact(self.render_wkt());
                self.inner.d().quads.write_unpoisoned().use_saved(segments);
            }
            Err(e) => tripletrail_geo::messages::warning(format_args!(
                "tripletrail-store: checkpoint written but not mapped: {e}"
            )),
        }
        use std::sync::atomic::Ordering::Relaxed;
        let nanos = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let hooks = self.inner.checkpoint_hooks.lock_unpoisoned().clone();
        if let Some((path, key)) = clean_checkpoint(disk).filter(|_| !hooks.is_empty()) {
            for hook in hooks {
                hook(self, &path, key);
            }
        }
        let c = &self.inner.write_counts;
        c.checkpoints.fetch_add(1, Relaxed);
        c.checkpoint_nanos.fetch_add(nanos, Relaxed);
        c.last_checkpoint_nanos.store(nanos, Relaxed);
        Ok(())
    }
}

/// A block of N-Triples or N-Quads parsed on its own thread, with its text to read into again.
struct Parsed {
    text: Vec<u8>,
    /// The lines of the text, or the error in it, with its place in the text.
    result: Result<u64, RdfParseError>,
    /// Whether the dictionary's thread took the batches (it stops on an error).
    sent: bool,
    parse: std::time::Duration,
    handing: std::time::Duration,
}

/// The line ends in `text`, counted on every core, and in bytes at first: a plain count takes
/// ten times as long.
fn line_ends(text: &[u8]) -> u64 {
    text.par_chunks(1 << 20)
        .map(|part| {
            part.chunks(255)
                .map(|c| u64::from(c.iter().map(|&b| u8::from(b == b'\n')).sum::<u8>()))
                .sum::<u64>()
        })
        .sum()
}

/// The first syntax error in `text`, a block of N-Triples or N-Quads with `before` lines of
/// the input before it, with its line in the input: each part of a block is parsed on its own
/// and counts lines from its start (#1579). For that, the block is read again in one piece
/// after as many empty lines: an error ends the load, so only a load that fails takes this
/// time.
fn error_with_line(parser: RdfParser, text: &[u8], before: u64) -> Option<RdfParseError> {
    let empty = std::io::repeat(b'\n').take(before);
    parser
        .for_reader(std::io::BufReader::with_capacity(
            1 << 20,
            empty.chain(text),
        ))
        .find_map(Result::err)
}

/// Parses `text[..end]` on every core into batches of dictionary keys, and hands them to the
/// dictionary's thread.
fn parse_block(
    parser: RdfParser,
    text: Vec<u8>,
    end: usize,
    threads: usize,
    scope: Option<&labels::Scope>,
    tx: &std::sync::mpsc::SyncSender<Vec<KeyBatch>>,
) -> Parsed {
    let started = std::time::Instant::now();
    let batches = parser
        .clone()
        .split_slice_for_parallel_parsing(&text[..end], threads * 4)
        .into_par_iter()
        .map(|p| {
            let mut batch = KeyBatch::default();
            let mut key = Vec::new();
            for q in p {
                batch.push(q?.as_ref(), scope, &mut key);
            }
            Ok(batch.complete())
        })
        .collect::<Result<Vec<KeyBatch>, RdfParseError>>();
    // The next blocks' errors count their lines from here.
    let lines = batches.is_ok().then(|| line_ends(&text[..end]));
    let parse = started.elapsed();
    let started = std::time::Instant::now();
    let (result, sent) = match batches {
        Ok(batches) => (Ok(lines.unwrap_or(0)), tx.send(batches).is_ok()),
        Err(e) => (Err(e), false),
    };
    Parsed {
        text,
        result,
        sent,
        parse,
        handing: started.elapsed(),
    }
}

/// Reads into `block` until `block[..filled]` holds `size` bytes or the input ends. A pipe
/// answers each read with at most 64 KB; `take(…).read_to_end(…)` spent milliseconds per such
/// read on the block's spare room, so a load from a pipe took four times as long as from the
/// file (#775). The room is zeroed once, growing by doubling, and kept from block to block.
fn fill_block(
    reader: &mut impl std::io::Read,
    block: &mut Vec<u8>,
    filled: &mut usize,
    size: usize,
) -> std::io::Result<()> {
    while *filled < size {
        if block.len() == *filled {
            // A small input stays small: the room starts at 64 KB (#702).
            let grow = (*filled).max(64 << 10).min(size - *filled);
            block.resize(*filled + grow, 0);
        }
        match reader.read(&mut block[*filled..]) {
            Ok(0) => break,
            Ok(n) => *filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// See [`Store::clean_checkpoint`].
fn clean_checkpoint(disk: &persist::Disk) -> Option<(PathBuf, [u64; 2])> {
    if disk.log_size() != 0 {
        return None;
    }
    let timeline = persist::timeline_of(disk.dir())
        .and_then(|t| u128::from_str_radix(&t, 16).ok())
        .map_or(0, |t| (t as u64) ^ ((t >> 64) as u64));
    Some((disk.checkpoint_path()?, [disk.generation(), timeline]))
}

/// See [`Store::merge_in_background`].
/// During a bulk load with a memory limit, moves the dictionary keys added on the heap to a
/// mapped file once they take an eighth of the limit, so the keys of a load
/// larger than memory stay in the page cache rather than on the heap (#218).
fn map_dict_tail(dict: &mut Dictionary, spill: Option<&Arc<persist::Spill>>) {
    let (Some(limit), Some(spill)) = (index::memory_limit(), spill) else {
        return;
    };
    if dict.tail_bytes() < (limit / 8).max(4096) {
        return;
    }
    if let Err(e) = dict.map_tail(|bytes, ends| spill.map_keys(bytes, ends)) {
        tripletrail_geo::messages::warning(format_args!(
            "tripletrail-store: keeping new dictionary keys on the heap: {e}"
        ));
    }
}

/// Starts a merge in the background (see [`Store::merge_in_background`]). With `idle`, of
/// the runs of segments up to 256M quads that hold 1/1024 of them (#442). The caller holds the writer lock.
fn merge_in_background(inner: &Arc<Inner>, writer: &Option<persist::Disk>, idle: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    if inner.read_only
        || inner.closed.load(SeqCst)
        || !inner.background_merges.load(SeqCst)
        || !(if idle {
            inner.d().quads.read_unpoisoned().has_idle_runs()
        } else {
            inner.d().quads.read_unpoisoned().has_unmerged_runs()
        })
        || inner.merging.swap(true, SeqCst)
    {
        return;
    }
    let mut index = if idle {
        inner.d().quads.write_unpoisoned().start_merge_idle()
    } else {
        inner.d().quads.write_unpoisoned().start_merge()
    };
    index.spill = writer.as_ref().map(|d| Arc::clone(&d.spill));
    let data = inner.d();
    let weak = Arc::downgrade(inner);
    let stop = Arc::clone(&inner.closed);
    let spawned = std::thread::Builder::new()
        .name("tripletrail-merge".into())
        .spawn(move || {
            // `None` when stopped: what was written is removed with `index`.
            let merged = index.merge_runs(&stop);
            drop(index);
            // Flushed here, off the write path: the checkpoint that links the new segments
            // would otherwise flush them under the writer lock.
            for m in merged.iter().flatten() {
                m.sync();
            }
            let Some(inner) = weak.upgrade() else { return };
            let writer = inner.writer.lock_unpoisoned();
            // A compaction that replaced the data meanwhile retired the data merged: the
            // merge is dropped with it (#760, decision record 0013 I2).
            if Arc::ptr_eq(&inner.d(), &data) {
                // On a copy, so that reads go on: only the holder of the writer lock changes
                // the quads.
                let mut quads = data.quads.read_unpoisoned().clone();
                quads.finish_merge(merged.unwrap_or_default());
                let old = std::mem::replace(&mut *data.quads.write_unpoisoned(), quads);
                drop(old);
            }
            inner.merging.store(false, SeqCst);
            merge_in_background(&inner, &writer, false);
        });
    match spawned {
        Ok(thread) => {
            let mut threads = inner.merge_threads.lock_unpoisoned();
            threads.retain(|t| !t.is_finished());
            threads.push(thread);
        }
        Err(_) => {
            inner.d().quads.write_unpoisoned().finish_merge(Vec::new());
            inner.merging.store(false, SeqCst);
        }
    }
}

/// Starts the thread that merges the runs a store has left once it has gone
/// [`IDLE_MERGE_AFTER`] without writes (#442): a read-mostly phase after a batch of updates
/// then reads the segments alone. Such a merge goes on through later writes (see
/// [`Store::note_write`]). The thread ends when the store closes.
fn watch_idle(inner: &Arc<Inner>) {
    use std::sync::atomic::Ordering::SeqCst;
    let weak = Arc::downgrade(inner);
    let closed = Arc::clone(&inner.closed);
    let spawned = std::thread::Builder::new()
        .name("tripletrail-idle".into())
        .spawn(move || {
            loop {
                // In short steps, so that a store closes without waiting for this thread.
                let wait = IDLE_MERGE_AFTER.load(SeqCst).clamp(10, 1000);
                for _ in 0..wait.div_ceil(20) {
                    std::thread::sleep(std::time::Duration::from_millis(wait.min(20)));
                    if closed.load(SeqCst) {
                        return;
                    }
                }
                let Some(inner) = weak.upgrade() else { return };
                if inner.merging.load(SeqCst)
                    || now_ms().saturating_sub(inner.last_write.load(SeqCst))
                        < IDLE_MERGE_AFTER.load(SeqCst)
                {
                    continue;
                }
                // Under the writer lock, so no write comes between the check and the start.
                let Ok(writer) = inner.writer.try_lock() else {
                    continue;
                };
                if !inner.d().quads.read_unpoisoned().has_idle_runs() {
                    // Nothing left: the next write that leaves runs starts a new watch.
                    inner.idle_watch.store(false, SeqCst);
                    return;
                }
                merge_in_background(&inner, &writer, true);
            }
        });
    match spawned {
        Ok(thread) => {
            let mut threads = inner.merge_threads.lock_unpoisoned();
            threads.retain(|t| !t.is_finished());
            threads.push(thread);
        }
        Err(_) => inner.idle_watch.store(false, SeqCst),
    }
}

impl Data {
    /// Writes the binary form of the geometry literal `ordinal` of `dict` to `out`, for a
    /// checkpoint: its saved record, or the geometry parsed already, or parsed now; false when
    /// it is not valid. A checkpoint encodes only the geometries of the dictionary pieces it
    /// writes (#218).
    fn encode_geometry(&self, dict: &Dictionary, ordinal: u32, out: &mut Vec<u8>) -> bool {
        if let Some(r) = self
            .geometries
            .saved_record(ordinal)
            .or_else(|| dict.geometry_record(ordinal))
        {
            // A record from before the CRS table (#456) is written again with its short tag.
            if geobin::long_tag(r)
                && let Some(g) = geobin::decode(r)
            {
                return geobin::encode(&g, out);
            }
            out.extend_from_slice(r);
            return true;
        }
        let g = match self.geometries.peek(ordinal) {
            Some(Some(g)) => g,
            Some(None) => return false,
            None => match parse_wkt_literal_uncached(&dict.term(ordinal)) {
                Some(g) => g,
                None => return false,
            },
        };
        geobin::encode(&g, out)
    }
}

/// A term of a quad being bulk-loaded: its id, or the key to add to the dictionary.
enum Slot {
    Id(u64),
    New(Kind, Box<[u8]>),
}

/// The slots of a quad's terms (subject, predicate, object, graph), looked up in `dict`.
fn slots(dict: &Dictionary, q: QuadRef<'_>, key: &mut Vec<u8>) -> [Slot; 4] {
    let mut slot = |term: TermRef<'_>| match dict::encode(term, key) {
        Encoded::Inline(id) => Slot::Id(id.0),
        Encoded::Key(kind) => match dict.get(key) {
            Some(o) => Slot::Id(TermId::new(kind, u64::from(o)).0),
            None => Slot::New(kind, key.as_slice().into()),
        },
    };
    let g = match q.graph_name {
        GraphNameRef::DefaultGraph => Slot::Id(0),
        GraphNameRef::NamedNode(n) => slot(n.into()),
        GraphNameRef::BlankNode(b) => slot(b.into()),
    };
    [
        slot(q.subject.into()),
        slot(q.predicate.into()),
        slot(q.object),
        g,
    ]
}

/// The terms of parsed quads, four per quad, with their dictionary keys in one buffer: each
/// key once, in the order the terms first have it, with its [`dict::full_key_hash`]. A term
/// repeats in a batch (a subject on each of its lines, the predicates and classes on most),
/// so the thread that adds the keys to the dictionary looks up each one once a batch, and
/// does not hash at all (#419).
#[derive(Default)]
struct KeyBatch {
    bytes: Vec<u8>,
    /// Where each key ends in `bytes`.
    ends: Vec<u32>,
    hashes: Vec<u64>,
    terms: Vec<BatchTerm>,
    /// The keys so far, by hash; emptied once the batch is complete.
    seen: hashbrown::HashTable<u32>,
}

enum BatchTerm {
    /// An inline id (or the default graph).
    Id(u64),
    /// The key of this kind with this number in the batch.
    Key(Kind, u32),
}

impl KeyBatch {
    fn push(&mut self, q: QuadRef<'_>, scope: Option<&labels::Scope>, key: &mut Vec<u8>) {
        if let Some(q) = scope.and_then(|s| s.quad(q)) {
            return self.push(q.as_ref(), None, key);
        }
        let s = self.term(q.subject.into(), key);
        let p = self.term(q.predicate.into(), key);
        let o = self.term(q.object, key);
        let g = match q.graph_name {
            GraphNameRef::DefaultGraph => BatchTerm::Id(0),
            GraphNameRef::NamedNode(n) => self.term(n.into(), key),
            GraphNameRef::BlankNode(b) => self.term(b.into(), key),
        };
        self.terms.extend([s, p, o, g]);
    }

    fn term(&mut self, t: TermRef<'_>, key: &mut Vec<u8>) -> BatchTerm {
        let kind = match dict::encode(t, key) {
            Encoded::Inline(id) => return BatchTerm::Id(id.0),
            Encoded::Key(kind) => kind,
        };
        let h = dict::full_key_hash(key);
        let Self {
            bytes,
            ends,
            hashes,
            seen,
            ..
        } = self;
        let key_of = |i: u32| {
            let start = match i {
                0 => 0,
                _ => ends[i as usize - 1] as usize,
            };
            &bytes[start..ends[i as usize] as usize]
        };
        if let Some(&i) = seen.find(h, |&i| hashes[i as usize] == h && key_of(i) == &key[..]) {
            return BatchTerm::Key(kind, i);
        }
        #[allow(
            clippy::expect_used,
            reason = "a batch holds PARSE_BATCH (65,536) quads: 4 GB of keys is 16 KB a term"
        )]
        let i = u32::try_from(ends.len()).expect("fewer than 2^32 keys in a batch");
        #[allow(
            clippy::expect_used,
            reason = "a batch holds PARSE_BATCH (65,536) quads: 4 GB of keys is 16 KB a term"
        )]
        let end = u32::try_from(bytes.len() + key.len()).expect("a batch's keys fit in 4 GB");
        bytes.extend_from_slice(key);
        ends.push(end);
        hashes.push(h);
        seen.insert_unique(h, i, |&i| hashes[i as usize]);
        BatchTerm::Key(kind, i)
    }

    /// The keys, in order, with their hashes.
    fn keys(&self) -> impl Iterator<Item = (&[u8], u64)> {
        let starts = std::iter::once(0).chain(self.ends.iter().copied());
        starts
            .zip(&self.ends)
            .zip(&self.hashes)
            .map(|((start, &end), &h)| (&self.bytes[start as usize..end as usize], h))
    }

    /// Frees the table of keys seen: the batch is complete.
    fn complete(mut self) -> Self {
        self.seen = hashbrown::HashTable::new();
        self
    }
}

/// Turns terms into ids, adding them to the dictionary.
struct Interner<'a> {
    store: &'a Store,
    key: Vec<u8>,
}

impl<'a> Interner<'a> {
    fn new(store: &'a Store) -> Self {
        Self {
            store,
            key: Vec::new(),
        }
    }

    fn term(&mut self, dict: &mut Dictionary, term: TermRef<'_>) -> u64 {
        match dict::encode(term, &mut self.key) {
            Encoded::Inline(id) => id.0,
            Encoded::Key(kind) => {
                let (o, _) = dict.get_or_insert(&self.key);
                TermId::new(kind, u64::from(o)).0
            }
        }
    }

    fn quad(&mut self, q: QuadRef<'_>) -> [u64; 4] {
        let data = self.store.inner.d();
        let mut dict = data.dict_write();
        let s = self.term(&mut dict, q.subject.into());
        let p = self.term(&mut dict, q.predicate.into());
        let o = self.term(&mut dict, q.object);
        let g = match q.graph_name {
            GraphNameRef::DefaultGraph => 0,
            GraphNameRef::NamedNode(n) => self.term(&mut dict, n.into()),
            GraphNameRef::BlankNode(b) => self.term(&mut dict, b.into()),
        };
        [s, p, o, g]
    }
}

/// What a committed transaction did: the quads it added (`true`) and removed (`false`), each
/// once and in no particular order. Writes that changed nothing (adding a quad already there,
/// or adding and then removing one) are left out. Kept as term ids and decoded on demand, so
/// that a large write does not hold its quads as text (#382).
pub struct Changes {
    quads: NetChanges,
    inner: Option<Arc<Inner>>,
    generation: Option<u64>,
}

impl Changes {
    /// The [`Store::generation`] the commit made, whose quads hold these changes and every
    /// earlier commit's: `None` when it changed nothing, or for changes of no commit.
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// How many quads were added or removed.
    pub fn len(&self) -> usize {
        self.quads.len()
    }

    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }

    /// How many quads were added and how many removed, net (#1521): one pass over the ids,
    /// with nothing decoded.
    pub fn counts(&self) -> (u64, u64) {
        let added = self.quads.count_added() as u64;
        (added, self.quads.len() as u64 - added)
    }

    /// The changes, decoded a few thousand at a time (the dictionary is not locked between).
    pub fn iter(&self) -> impl Iterator<Item = (bool, Quad)> + '_ {
        self.quads.signed().chunks(4096).flat_map(move |chunk| {
            let decoded: Vec<(bool, Quad)> = match &self.inner {
                Some(inner) => {
                    let data = inner.d();
                    let dict = data.dict.read_unpoisoned();
                    chunk
                        .iter()
                        .map(|(q, sign)| (*sign > 0, decode_quad(&dict, *q)))
                        .collect()
                }
                None => Vec::new(),
            };
            decoded
        })
    }

    /// The predicates of the changes, each once.
    pub fn predicates(&self) -> Vec<NamedNode> {
        self.predicate_terms().into_values().collect()
    }

    /// The objects of the changes that `keep` selects, by predicate, as term ids with whether
    /// their quad was added: `keep` sees the predicate and the object's id, and nothing is
    /// decoded but the predicates, each once (#292, #1595).
    pub fn objects_where(
        &self,
        keep: impl Fn(&NamedNode, TermId) -> bool,
    ) -> Vec<(NamedNode, Vec<(bool, TermId)>)> {
        let mut objects: FxHashMap<u64, (NamedNode, Vec<(bool, TermId)>)> = self
            .predicate_terms()
            .into_iter()
            .map(|(id, p)| (id, (p, Vec::new())))
            .collect();
        for (q, added) in self.quads.iter() {
            if let Some((p, of)) = objects.get_mut(&q[1])
                && keep(p, TermId(q[2]))
            {
                of.push((added, TermId(q[2])));
            }
        }
        objects.retain(|_, (_, of)| !of.is_empty());
        objects.into_values().collect()
    }

    /// How many quads each graph gained and lost, in graph order (the default graph first):
    /// each graph is decoded once, the quads never are (#207: the audit log).
    pub fn per_graph(&self) -> Vec<GraphChanges> {
        let mut counts: FxHashMap<u64, (u64, u64)> = FxHashMap::default();
        for (q, added) in self.quads.iter() {
            let c = counts.entry(q[3]).or_default();
            if added {
                c.0 += 1;
            } else {
                c.1 += 1;
            }
        }
        let Some(inner) = &self.inner else {
            return Vec::new();
        };
        let data = inner.d();
        let dict = data.dict.read_unpoisoned();
        let mut graphs: Vec<GraphChanges> = counts
            .into_iter()
            .map(|(g, (added, removed))| GraphChanges {
                graph: match g {
                    0 => GraphName::DefaultGraph,
                    g => match decode_term(&dict, g) {
                        Term::NamedNode(n) => n.into(),
                        Term::BlankNode(b) => b.into(),
                        t => unreachable!("literal graph name {t}"),
                    },
                },
                added,
                removed,
            })
            .collect();
        graphs.sort_by(|a, b| match (&a.graph, &b.graph) {
            (GraphName::DefaultGraph, GraphName::DefaultGraph) => std::cmp::Ordering::Equal,
            (GraphName::DefaultGraph, _) => std::cmp::Ordering::Less,
            (_, GraphName::DefaultGraph) => std::cmp::Ordering::Greater,
            (a, b) => a.to_string().cmp(&b.to_string()),
        });
        graphs
    }

    /// The predicate of each predicate id of the changes.
    fn predicate_terms(&self) -> FxHashMap<u64, NamedNode> {
        let Some(inner) = &self.inner else {
            return FxHashMap::default();
        };
        let ids: rustc_hash::FxHashSet<u64> = self.quads.iter().map(|(q, _)| q[1]).collect();
        let data = inner.d();
        let dict = data.dict.read_unpoisoned();
        ids.into_iter()
            .filter_map(|id| match decode_term(&dict, id) {
                Term::NamedNode(n) => Some((id, n)),
                _ => None,
            })
            .collect()
    }
}

/// What a write did to one graph: see [`Changes::per_graph`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphChanges {
    pub graph: GraphName,
    /// Quads added.
    pub added: u64,
    /// Quads removed.
    pub removed: u64,
}

impl std::fmt::Debug for Changes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The term of a stored id.
fn decode_term(dict: &Dictionary, id: u64) -> Term {
    let id = TermId(id);
    dict::inline_term(id).unwrap_or_else(|| dict.term(id.payload() as u32))
}

/// The quad of stored ids (graph id 0: the default graph).
fn decode_quad(dict: &Dictionary, q: [u64; 4]) -> Quad {
    let subject = match decode_term(dict, q[0]) {
        Term::NamedNode(n) => NamedOrBlankNode::from(n),
        Term::BlankNode(b) => b.into(),
        t => unreachable!("literal subject {t}"),
    };
    let Term::NamedNode(predicate) = decode_term(dict, q[1]) else {
        unreachable!("predicate is not an IRI")
    };
    let graph_name = match q[3] {
        0 => GraphName::DefaultGraph,
        g => match decode_term(dict, g) {
            Term::NamedNode(n) => n.into(),
            Term::BlankNode(b) => b.into(),
            t => unreachable!("literal graph name {t}"),
        },
    };
    Quad::new(subject, predicate, decode_term(dict, q[2]), graph_name)
}

/// Writes of one [`Store::transaction`].
pub struct Transaction<'a> {
    interner: Interner<'a>,
    /// The quads when the transaction started.
    base: QuadIndex,
    /// What this transaction changed: quads it added (`true`, not in `base`) or removed
    /// (`false`, in `base`). A quad added and then removed again (or the other way round) is
    /// not in it, so it holds each net change once (#382).
    pending: Pending,
    /// [`Transaction::entail_rdfs`] ran into the graph the store keeps its entailment in: it
    /// needs no maintenance.
    entailed: bool,
    /// An entailment changed at least [`FOLD_ENTAILED`] quads: the commit folds them into the
    /// segments rather than leaving them in the delta (#1036).
    fold: bool,
    /// Under row rules (#202): every quad the transaction is asked to add is judged by this
    /// filter, whether or not it is there already, and the first it hides is kept in
    /// `refused`, so adding an existing hidden quad is refused like any other.
    judge: Option<Arc<RowFilter>>,
    refused: Option<[u64; 4]>,
}

impl<'a> Transaction<'a> {
    fn new(store: &'a Store) -> Self {
        Self {
            base: store.inner.d().quads.read_unpoisoned().clone(),
            interner: Interner::new(store),
            pending: Pending::default(),
            entailed: false,
            fold: false,
            judge: None,
            refused: None,
        }
    }

    /// Judges every quad this transaction is asked to add from now on by `filter` (see
    /// [`Transaction::refused`]).
    pub fn judge_adds(&mut self, filter: Arc<RowFilter>) {
        self.judge = Some(filter);
    }

    /// The first quad asked to be added that the filter of [`Transaction::judge_adds`] hides.
    pub fn refused(&self) -> Option<[u64; 4]> {
        self.refused
    }

    fn judge(&mut self, q: &[u64; 4]) {
        if self.refused.is_none() && self.judge.as_ref().is_some_and(|f| f.hides(q)) {
            self.refused = Some(*q);
        }
    }

    fn store(&self) -> &'a Store {
        self.interner.store
    }

    fn finish(self) -> NetChanges {
        self.pending.finish()
    }

    fn has(&self, q: &[u64; 4]) -> bool {
        self.pending.get(q).unwrap_or_else(|| self.base.contains(q))
    }

    /// Adds a quad; returns false if it was already there.
    pub fn insert<'b>(&mut self, quad: impl Into<QuadRef<'b>>) -> bool {
        let ids = self.interner.quad(quad.into());
        self.insert_ids(ids)
    }

    /// Records the quad of `ids` as added; returns false if it was already there.
    fn insert_ids(&mut self, ids: [u64; 4]) -> bool {
        self.judge(&ids);
        if self.has(&ids) {
            return false;
        }
        self.pending.change(ids, true);
        true
    }

    /// Adds quads, as [`Transaction::insert`] does one by one, but with their terms looked up
    /// and their presence checked on every core; returns how many were not there yet.
    pub fn insert_all(&mut self, quads: Vec<Quad>) -> usize {
        // A few quads one by one, here: handing them to other threads costs more than their
        // lookups, even cold ones (a single-quad `INSERT DATA` took 25% longer, #757).
        if quads.len() < SMALL_WRITE {
            return quads.iter().filter(|q| self.insert(q.as_ref())).count();
        }
        let mut ids = Vec::with_capacity(quads.len());
        self.store().intern_into(&quads, &mut ids);
        drop(quads);
        self.insert_interned(ids)
    }

    /// The ids of `quads`, added to `ids`, their new terms to the dictionary: for quads to insert
    /// later ([`Transaction::insert_interned`]).
    pub(crate) fn intern(&self, quads: &[Quad], ids: &mut Vec<[u64; 4]>) {
        self.store().intern_into(quads, ids);
    }

    /// [`Transaction::insert_all`] of quads as ids of [`Transaction::intern`].
    pub(crate) fn insert_interned(&mut self, ids: Vec<[u64; 4]>) -> usize {
        use rayon::prelude::*;
        // Here, as in `insert_all`: every update with a WHERE comes this way, most of them with
        // no quad left, and waking the other threads for it kept the writers waiting.
        if ids.len() < SMALL_WRITE {
            return ids.into_iter().filter(|q| self.insert_ids(*q)).count();
        }
        let present: Vec<bool> = self.store().on_lookup_threads(|| {
            ids.par_iter()
                .with_min_len(LOOKUP_CHUNK)
                .map(|q| self.has(q))
                .collect()
        });
        let mut added = 0;
        for (q, present) in ids.into_iter().zip(present) {
            self.judge(&q);
            // A quad given twice is in `pending` the second time.
            if !present && self.insert_ids(q) {
                added += 1;
            }
        }
        added
    }

    /// Makes graph `into` hold what the RDFS rules derive from the other graphs, as this
    /// transaction sees them ([`entail::rdfs`], #187): the triples no longer derived leave it,
    /// the new ones come in.
    pub fn entail_rdfs(&mut self, into: NamedNodeRef<'_>) -> entail::Entailed {
        self.entail(into, entail::Regime::Rdfs)
    }

    /// [`Transaction::entail_rdfs`] under a regime.
    #[allow(clippy::expect_used, reason = "it has no bounds to stop at")]
    pub fn entail(&mut self, into: NamedNodeRef<'_>, regime: entail::Regime) -> entail::Entailed {
        self.entail_until(into, regime, &entail::Bounds::new(&|| false))
            .expect("never stopped")
    }

    /// [`Transaction::entail`] within `bounds` (#647): `None`, with the transaction's writes
    /// as they were, once it stopped.
    pub fn entail_until(
        &mut self,
        into: NamedNodeRef<'_>,
        regime: entail::Regime,
        bounds: &entail::Bounds<'_>,
    ) -> Option<entail::Entailed> {
        // Into the graph the store keeps its entailment in: no maintenance needed after.
        // Into another, what lands there is data to the kept entailment.
        let keeps = self
            .store()
            .kept_entailment()
            .is_some_and(|(g, r)| g.as_ref() == into && r == regime);
        let g = self.entailed_graph(into);
        let (changes, out) = entailed_changes(&self.view(), g, regime, bounds)?;
        self.take_entailed(changes);
        // Set only now: a stopped entailment leaves the kept one to maintain.
        self.entailed |= keeps;
        Some(out)
    }

    /// The id of the graph an entailment goes into.
    fn entailed_graph(&mut self, into: NamedNodeRef<'_>) -> u64 {
        let store = self.store();
        let data = store.inner.d();
        let mut dict = data.dict_write();
        // The RDFS terms too, even if no quad holds them yet: a term the store lacks gets
        // no id and the rules skip it, so a kept entailment that first meets rdf:type in
        // a write would miss what the earlier data implies with it.
        for t in entail::VOCABULARY {
            self.interner.term(&mut dict, t.into());
        }
        self.interner.term(&mut dict, into.into())
    }

    /// Notes what an entailment changes ([`entailed_changes`]).
    fn take_entailed(&mut self, changes: QuadChanges) {
        self.fold |= changes.len() >= FOLD_ENTAILED;
        if Pending::takes_as_list(changes.len()) {
            self.pending.extend(changes);
        } else {
            for (ids, sign) in changes {
                self.pending.change(ids, sign > 0);
            }
        }
    }

    /// Brings graph `into`, which held the entailment of the store when the transaction
    /// began, up to date with this transaction's writes (see [`Store::set_rdfs_entailment`]).
    fn maintain(
        &mut self,
        into: NamedNodeRef<'_>,
        regime: entail::Regime,
        bounds: &entail::Bounds<'_>,
    ) -> Result<(), StoreError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let Some(g) = term_id(&self.store().inner.d().dict.read_unpoisoned(), into.into()) else {
            // Never entailed: entail.
            return self.full_entail(into, regime, bounds);
        };
        let g = g.0;
        let mut added: Vec<[TermId; 3]> = Vec::new();
        let mut removed: Vec<[TermId; 3]> = Vec::new();
        if self.pending.iter().any(|(q, _)| q[3] == g) {
            // A write into the graph itself, which is the reasoner's: entailing again
            // undoes it.
            return self.full_entail(into, regime, bounds);
        }
        for ([s, p, o, _], present) in self.pending.iter() {
            let t = [TermId(s), TermId(p), TermId(o)];
            if present {
                added.push(t);
            } else {
                removed.push(t);
            }
        }
        added.sort_unstable();
        added.dedup();
        removed.sort_unstable();
        removed.dedup();
        let view = self.view();
        let change = match regime {
            entail::Regime::Rdfs => {
                entail::rdfs_changed(&view, TermId(g), &added, &removed, bounds)
            }
            // Additions only: OWL 2 RL has no delete and rederive here.
            entail::Regime::OwlRl if removed.is_empty() => {
                entail::owl_rl_added(&view, &added, bounds).map(|insert| entail::Change {
                    insert,
                    remove: Vec::new(),
                })
            }
            entail::Regime::OwlRl => None,
        };
        drop(view);
        let Some(change) = change else {
            return self.full_entail(into, regime, bounds);
        };
        // Asserted now: no longer the reasoner's.
        for [s, p, o] in added {
            let q = [s.0, p.0, o.0, g];
            if self.has(&q) {
                self.remove_ids(q);
            }
        }
        for [s, p, o] in change.remove {
            self.remove_ids([s.0, p.0, o.0, g]);
        }
        for [s, p, o] in change.insert {
            self.insert_ids([s.0, p.0, o.0, g]);
        }
        Ok(())
    }

    fn full_entail(
        &mut self,
        into: NamedNodeRef<'_>,
        regime: entail::Regime,
        bounds: &entail::Bounds<'_>,
    ) -> Result<(), StoreError> {
        // Asked first: what stopped a change has stopped this too.
        if bounds.stopped() || self.entail_until(into, regime, bounds).is_none() {
            return Err(stopped(bounds));
        }
        Ok(())
    }

    /// Removes a quad by its ids, which is in the store as the transaction sees it.
    fn remove_ids(&mut self, ids: [u64; 4]) {
        self.pending.change(ids, false);
    }

    /// Removes a quad; returns false if it was not there.
    pub fn remove<'b>(&mut self, quad: impl Into<QuadRef<'b>>) -> bool {
        let quad = quad.into();
        let Some(ids) = quad_ids(&self.store().inner.d().dict.read_unpoisoned(), quad) else {
            return false;
        };
        if !self.has(&ids) {
            return false;
        }
        self.pending.change(ids, false);
        true
    }

    /// Removes quads, as [`Transaction::remove`] does one by one, but with their terms looked
    /// up and their presence checked on every core (#966); returns how many were there.
    pub fn remove_all(&mut self, quads: &[Quad]) -> usize {
        use rayon::prelude::*;
        if quads.len() < SMALL_WRITE {
            return quads.iter().filter(|q| self.remove(q.as_ref())).count();
        }
        let store = self.store();
        let found: Vec<Option<[u64; 4]>> = store.on_lookup_threads(|| {
            let data = store.inner.d();
            let dict = data.dict.read_unpoisoned();
            quads
                .par_iter()
                .with_min_len(LOOKUP_CHUNK)
                .map(|q| quad_ids(&dict, q.as_ref()).filter(|ids| self.has(ids)))
                .collect()
        });
        let mut removed = 0;
        for ids in found.into_iter().flatten() {
            // Checked again: a quad given twice is removed the first time, also one this
            // transaction added (gone from `pending` then, and not in `base`).
            if self.has(&ids) {
                self.remove_ids(ids);
                removed += 1;
            }
        }
        removed
    }

    /// A read-only view of the store as this transaction sees it so far.
    /// What this transaction changed so far, as ids: each quad added (`true`) or removed
    /// (`false`), once.
    /// The id of a graph's name; `0` for the default graph, `None` for a name the dictionary
    /// does not hold (so no quad is in that graph).
    fn graph_id(&self, graph: GraphNameRef<'_>) -> Option<u64> {
        let term: TermRef<'_> = match graph {
            GraphNameRef::DefaultGraph => return Some(0),
            GraphNameRef::NamedNode(n) => n.into(),
            GraphNameRef::BlankNode(b) => b.into(),
        };
        term_id(&self.store().inner.d().dict.read_unpoisoned(), term).map(|id| id.0)
    }

    fn graph_pattern(g: Option<u64>, all_graphs: bool) -> index::Pattern {
        index::Pattern {
            s: None,
            p: None,
            o: None,
            g,
            all_graphs,
        }
    }

    /// Whether the graph holds a quad, as this transaction sees it.
    pub fn graph_has_quads(&self, graph: GraphNameRef<'_>) -> bool {
        let Some(g) = self.graph_id(graph) else {
            return false;
        };
        self.base
            .scan(Self::graph_pattern(Some(g), false))
            .any(|q| self.pending.get(&q) != Some(false))
            || self.pending.iter().any(|(q, added)| added && q[3] == g)
    }

    /// Removes every quad of `graph` (`None`: every graph, or the named graphs only), by id,
    /// without decoding a term (`DROP` and `CLEAR`, #1534). Returns how many it removed.
    pub fn clear_graphs(&mut self, graph: Option<GraphNameRef<'_>>, named_only: bool) -> usize {
        let pattern = match graph {
            Some(graph) => match self.graph_id(graph) {
                Some(g) => Self::graph_pattern(Some(g), false),
                None => return 0,
            },
            None => Self::graph_pattern(None, !named_only),
        };
        let Some(quads) = self.pending.few_quads(&self.base, pattern) else {
            return self.pending.clear_graphs(&self.base, pattern);
        };
        for &q in &quads {
            self.remove_ids(q);
        }
        quads.len()
    }

    /// Adds every triple of `from` (with `from_all`: of every graph, the default one
    /// included) to the graph `to`, by id: what `ADD`, and `COPY` and `MOVE` after their drop,
    /// do (#1534). Returns how many quads it read.
    pub fn copy_graph(
        &mut self,
        from: GraphNameRef<'_>,
        from_all: bool,
        to: GraphNameRef<'_>,
    ) -> usize {
        let pattern = if from_all {
            Self::graph_pattern(None, true)
        } else {
            match self.graph_id(from) {
                Some(g) => Self::graph_pattern(Some(g), false),
                None => return 0,
            }
        };
        let Some(quads) = self.pending.few_quads(&self.base, pattern) else {
            let head = self.pending.append_graphs(&self.base, pattern);
            let read = self.pending.appended(head).len();
            if read == 0 {
                return 0;
            }
            let to = self.graph_id_made(to);
            for (q, _) in self.pending.appended(head) {
                q[3] = to;
            }
            if self.judge.is_some() {
                for at in 0..read {
                    let q = self.pending.appended(head)[at].0;
                    self.judge(&q);
                }
            }
            self.pending.settle_added(&self.base, head);
            return read;
        };
        if quads.is_empty() {
            return 0;
        }
        let to = self.graph_id_made(to);
        for &[s, p, o, _] in &quads {
            self.insert_ids([s, p, o, to]);
        }
        quads.len()
    }

    /// [`Self::graph_id`], with an id made for a name that has none.
    fn graph_id_made(&mut self, graph: GraphNameRef<'_>) -> u64 {
        let term: TermRef<'_> = match graph {
            GraphNameRef::DefaultGraph => return 0,
            GraphNameRef::NamedNode(n) => n.into(),
            GraphNameRef::BlankNode(b) => b.into(),
        };
        let data = self.store().inner.d();
        let mut dict = data.dict_write();
        self.interner.term(&mut dict, term)
    }

    pub fn pending_ids(&self) -> Vec<([u64; 4], bool)> {
        self.pending.iter().collect()
    }

    /// Undoes this transaction's change of `q`: a removed quad stays, an added one is not.
    pub fn keep(&mut self, q: [u64; 4]) {
        self.pending.undo(q);
    }

    /// The data as it was when the transaction started.
    pub fn base_view(&self) -> Snapshot {
        Snapshot {
            inner: Arc::clone(&self.store().inner),
            // The writer lock the transaction holds keeps the data.
            data: self.store().inner.d_full(),
            quads: self.base.clone(),
            ephemeral: Arc::default(),
            stored_default: Arc::default(),
            all_graphs: false,
            merged_default: MergedDefault::Plain,
            tables: table::pending(),
            rows: None,
            generation: None,
            stored: None,
            stop: None,
        }
    }

    pub fn view(&self) -> Snapshot {
        Snapshot {
            inner: Arc::clone(&self.store().inner),
            // The writer lock the transaction holds keeps the data.
            data: self.store().inner.d_full(),
            quads: self.pending.applied(&self.base),
            ephemeral: Arc::default(),
            stored_default: Arc::default(),
            all_graphs: false,
            merged_default: MergedDefault::Plain,
            tables: table::pending(),
            rows: None,
            generation: None,
            stored: None,
            stop: None,
        }
    }
}

fn term_id(dict: &Dictionary, term: TermRef<'_>) -> Option<TermId> {
    let mut key = Vec::new();
    match dict::encode(term, &mut key) {
        Encoded::Inline(id) => Some(id),
        Encoded::Key(kind) => dict.get(&key).map(|o| TermId::new(kind, u64::from(o))),
    }
}

/// From this many changes on, a transaction's changes are put in the order of their objects
/// before they are written to the log: the hash map's order reads the dictionary all over the
/// place, once per term (#1602).
const SORT_CHANGES_FROM: usize = 1 << 16;

/// Quads a lookup task takes at a time: few, so that a commit of 10,000 quads keeps every
/// thread of [`lookup_pool`] busy.
const LOOKUP_CHUNK: usize = 64;

/// Below this many quads, [`Transaction::insert_all`] inserts them one by one on the calling
/// thread.
const SMALL_WRITE: usize = 4 * LOOKUP_CHUNK;

/// Why an entailment within `bounds` stopped.
fn stopped(bounds: &entail::Bounds<'_>) -> StoreError {
    match bounds.exceeded() {
        Some(most) => StoreError::EntailmentTooLarge(most),
        None => StoreError::EntailmentStopped,
    }
}

/// Quads by their ids that come in (1) and leave (-1).
type QuadChanges = Vec<([u64; 4], i64)>;

/// What graph `g` changes by to hold the entailment of the other graphs of `view`: quads that
/// come in (1) and leave (-1); `None` once `bounds` stopped it.
fn entailed_changes(
    view: &Snapshot,
    g: u64,
    regime: entail::Regime,
    bounds: &entail::Bounds<'_>,
) -> Option<(QuadChanges, entail::Entailed)> {
    let derived = entail::entail_until(view, Some(TermId(g)), regime, bounds)?;
    // The graph's quads come sorted by (s, p, o) like `derived`: one merge gives what
    // leaves and what comes in, which `pending` takes as is (each is known to be in the
    // graph or not).
    let mut old = view
        .quad_ids_for_pattern(None, None, None, GraphSelector::Graph(TermId(g)))
        .map(|[s, p, o, _]| [s.0, p.0, o.0])
        .peekable();
    let mut changes = QuadChanges::new();
    for (i, t) in derived.iter().enumerate() {
        if i % 65_536 == 65_535 && bounds.stopped() {
            return None;
        }
        let t = [t[0].0, t[1].0, t[2].0];
        while let Some(gone) = old.next_if(|o| *o < t) {
            changes.push(([gone[0], gone[1], gone[2], g], -1));
        }
        if old.next_if_eq(&t).is_none() {
            changes.push(([t[0], t[1], t[2], g], 1));
        }
    }
    changes.extend(old.map(|q| ([q[0], q[1], q[2], g], -1)));
    let added = changes.iter().filter(|c| c.1 > 0).count();
    let out = entail::Entailed {
        triples: derived.len(),
        added,
        removed: changes.len() - added,
    };
    // Last asked here: noting the changes and the commit that follows, once begun, finish
    // (seconds for tens of millions of triples).
    (!bounds.stopped()).then_some((changes, out))
}

/// The threads that keep a kept entailment up to date with each write (#1036): half the
/// cores, so that reads, which go on from the last commit meanwhile, have the others.
#[allow(
    clippy::expect_used,
    reason = "as rayon's global pool: a pool that cannot start its threads is out of resources"
)]
fn maintain_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads((rayon::current_num_threads() / 2).max(1))
            .thread_name(|i| format!("tripletrail-entail-{i}"))
            .build()
            .expect("the entailment threads start")
    })
}

/// Threads for looking up the terms and quads of a write in a store on disk (#437). On a
/// store just opened, each lookup can wait on a read of the disk, ~1 ms on a network volume,
/// with the CPU idle: on as many threads as cores, a commit of 10,000 new triples into a
/// billion-triple store took a minute. More threads keep more reads waiting at once; once
/// the pages are cached, they cost little more than the cores would.
#[allow(
    clippy::expect_used,
    reason = "without threads the store cannot answer: as when the process cannot start one"
)]
fn lookup_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::env::var("TRIPLETRAIL_LOOKUP_THREADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| (rayon::current_num_threads() * 4).clamp(32, 128));
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("tripletrail-lookup-{i}"))
            .build()
            .expect("the lookup threads start")
    })
}

fn quad_ids(dict: &Dictionary, quad: QuadRef<'_>) -> Option<[u64; 4]> {
    let g = match quad.graph_name {
        GraphNameRef::DefaultGraph => 0,
        GraphNameRef::NamedNode(n) => term_id(dict, n.into())?.0,
        GraphNameRef::BlankNode(b) => term_id(dict, b.into())?.0,
    };
    Some([
        term_id(dict, quad.subject.into())?.0,
        term_id(dict, quad.predicate.into())?.0,
        term_id(dict, quad.object)?.0,
        g,
    ])
}

/// Terms on their way to their ids ([`Snapshot::prepare_ids`]).
#[derive(Default)]
pub struct PreparedIds {
    ids: Vec<Prepared>,
    /// The keys of the terms that are not inline, one after another.
    keys: Vec<u8>,
}

enum Prepared {
    Id(TermId),
    /// A key, ending at `end` in the keys, with its stored id when the dictionary had it.
    Key {
        end: usize,
        stored: Option<TermId>,
    },
}

/// Terms a query made up (constants not in the store, computed values), numbered per view.
struct Ephemeral {
    /// The dictionary keys of the terms, one after another.
    keys: Vec<u8>,
    /// Where each term's key ends in `keys`.
    ends: Vec<usize>,
    /// The terms' numbers, by the hash of their key. One copy of each key, and the term made
    /// from it when asked: a query that computes a new term per row (an update's `BIND(IRI(…))`)
    /// holds about its key's length per term (#382).
    ids: hashbrown::HashTable<u64>,
    /// The bytes of the keys of [`LONG_KEY`] and more.
    long: usize,
}

/// A made-up term whose key has this many bytes counts in [`Snapshot::long_text_bytes`].
pub const LONG_KEY: usize = 1 << 10;

impl Ephemeral {
    fn key(&self, i: u64) -> &[u8] {
        let i = i as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.keys[start..self.ends[i]]
    }

    fn hash(key: &[u8]) -> u64 {
        use std::hash::BuildHasher;
        rustc_hash::FxBuildHasher.hash_one(key)
    }

    fn get(&self, key: &[u8]) -> Option<u64> {
        self.ids
            .find(Self::hash(key), |&i| self.key(i) == key)
            .copied()
    }

    /// The number of the term of `key`, given one if it has none yet.
    fn get_or_insert(&mut self, key: &[u8]) -> u64 {
        if let Some(i) = self.get(key) {
            return i;
        }
        let i = self.ends.len() as u64;
        if key.len() >= LONG_KEY {
            self.long += key.len();
        }
        self.keys.extend_from_slice(key);
        self.ends.push(self.keys.len());
        let (keys, ends) = (&self.keys, &self.ends);
        let key_of = |i: u64| {
            let i = i as usize;
            &keys[if i == 0 { 0 } else { ends[i - 1] }..ends[i]]
        };
        self.ids
            .insert_unique(Self::hash(key), i, |&j| Self::hash(key_of(j)));
        i
    }

    fn term(&self, i: u64) -> Option<Term> {
        ((i as usize) < self.ends.len()).then(|| dict::decode(self.key(i)))
    }
}

impl Default for Ephemeral {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            ends: Vec::new(),
            ids: hashbrown::HashTable::new(),
            long: 0,
        }
    }
}

thread_local! {
    /// The changes of the write-ahead log an open replays at a time (#1562): about 100 MB of
    /// decoded quads and pending changes at most, whatever the size of the log.
    static REPLAY_BATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(1 << 18) };
    /// Stops a replay after this many batches, as a crash would (for tests).
    static REPLAY_FAIL_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// The stop of [`REPLAY_FAIL_AFTER`] panics rather than returning an error.
    static REPLAY_PANICS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// Buffer for dictionary keys, so looking a term up doesn't allocate.
    static KEY: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The dictionary under its write lock; its number of keys is published when it is let go.
struct DictWrite<'a> {
    guard: std::sync::RwLockWriteGuard<'a, Dictionary>,
    len: &'a std::sync::atomic::AtomicUsize,
}

impl std::ops::Deref for DictWrite<'_> {
    type Target = Dictionary;
    fn deref(&self) -> &Dictionary {
        &self.guard
    }
}

impl std::ops::DerefMut for DictWrite<'_> {
    fn deref_mut(&mut self) -> &mut Dictionary {
        &mut self.guard
    }
}

impl Drop for DictWrite<'_> {
    fn drop(&mut self) {
        self.len
            .store(self.guard.len(), std::sync::atomic::Ordering::Release);
    }
}

impl Data {
    fn dict_write(&self) -> DictWrite<'_> {
        DictWrite {
            guard: self.dict.write_unpoisoned(),
            len: &self.dict_len,
        }
    }
}

/// A read-only, consistent view of a [`Store`]. Cheap to clone.
#[derive(Clone)]
pub struct Snapshot {
    inner: Arc<Inner>,
    /// The data the view was taken from: its ids are read against it alone, even once a
    /// compaction has replaced the store's (#760, decision record 0013 I1).
    data: Arc<Data>,
    quads: QuadIndex,
    /// Read under a shared lock, so the query threads decode its terms side by side.
    ephemeral: Arc<RwLock<Ephemeral>>,
    /// The id of [`STORED_DEFAULT_GRAPH`] in this view, once asked (#706).
    stored_default: Arc<std::sync::OnceLock<TermId>>,
    /// Whether "any graph" scans read the default graph too, which a query whose default
    /// graph is the union of all graphs needs (see [`Snapshot::with_all_graphs`]).
    all_graphs: bool,
    /// What the default graph is: the store's own, or an RDF merge of graphs (issue #376).
    merged_default: MergedDefault,
    /// The result tables of the query this snapshot evaluates (see [`register_table`]).
    tables: table::Tables,
    /// What this view hides (#202); `None` reads every quad.
    rows: Option<Arc<RowFilter>>,
    /// The store's [`Store::generation`] when the view was taken; `None` for a transaction's
    /// view, which holds writes not committed yet.
    generation: Option<u64>,
    /// The dictionary's keys when the view was taken (`None` for a transaction's view): a
    /// term a later writer adds is not stored for this view, whose quads don't hold it, so
    /// the terms made up for its queries get one id each however the writes interleave.
    stored: Option<usize>,
    /// Cancels the query that reads this view ([`Snapshot::with_stop`]).
    stop: Option<CancellationToken>,
}

/// Up to how many graphs a merged default graph is read graph by graph (see [`GraphMerge`]);
/// more are read in one scan of all graphs.
const MERGE_GRAPH_SCANS: usize = 16;

/// The order, as positions in `[s, p, o]`, in which a scan with these positions bound gives
/// its triples: that of the permutation the quad index reads (SPO, POS or OSP, the same
/// with or without a graph).
fn scan_order(s: bool, p: bool, o: bool) -> [usize; 3] {
    match (s, p, o) {
        (false, true, _) => [1, 2, 0],
        (true, false, true) | (false, false, true) => [2, 0, 1],
        _ => [0, 1, 2],
    }
}

/// The triples of several graphs' scans, each in the same order, merged in that order, each
/// once.
struct GraphMerge {
    scans: Vec<std::iter::Peekable<Box<dyn Iterator<Item = [TermId; 4]>>>>,
    order: [usize; 3],
    last: Option<[TermId; 3]>,
}

impl Iterator for GraphMerge {
    type Item = [TermId; 3];

    fn next(&mut self) -> Option<[TermId; 3]> {
        let [a, b, c] = self.order;
        loop {
            let (i, _) = self
                .scans
                .iter_mut()
                .enumerate()
                .filter_map(|(i, scan)| scan.peek().map(|q| (i, [q[a], q[b], q[c]])))
                .min_by_key(|(_, key)| *key)?;
            let q = self.scans[i].next()?;
            let triple = [q[0], q[1], q[2]];
            if self.last != Some(triple) {
                self.last = Some(triple);
                return Some(triple);
            }
        }
    }
}

/// The default graph of a query as an RDF merge of graphs (issue #376): each triple once, as
/// Fuseki's union default graph and `FROM` with several graphs give it. SPARQL evaluation
/// asked for the quads of each graph and got a triple once per graph that holds it.
#[derive(Clone, Debug, Default)]
pub enum MergedDefault {
    /// The store's default graph.
    #[default]
    Plain,
    /// The union of all graphs, the default graph included.
    All,
    /// The merge of these graphs (the default graph is id 0), in id order.
    Graphs(Arc<[TermId]>),
}

/// What [`Store::dead_terms`] returns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeadTerms {
    /// Terms in the dictionary.
    pub terms: u64,
    /// Of those, the terms no quad uses.
    pub dead: u64,
    /// The bytes of their keys in `dict.bin`.
    pub key_bytes: u64,
    /// The bytes of their saved geometries in `geoms.bin` (geometry literals).
    pub geometry_bytes: u64,
}

/// What [`Snapshot::dataset_counts`] returns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DatasetCounts {
    /// Quads in all graphs.
    pub triples: u64,
    pub distinct_subjects: u64,
    pub distinct_predicates: u64,
    pub distinct_objects: u64,
    /// Distinct IRI subjects.
    pub entities: u64,
    /// Per predicate, in id order; `None` with more than 4,096 predicates.
    pub predicates: Option<Vec<PredicateCounts>>,
    /// Per graph (the default graph is id 0), in id order; `None` with more than 4,096.
    pub graphs: Option<Vec<GraphCounts>>,
    /// Per object of `rdf:type`, in id order.
    pub classes: Vec<ClassCounts>,
}

/// The quads of one predicate, over all graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredicateCounts {
    pub predicate: TermId,
    pub triples: u64,
    pub distinct_subjects: u64,
    pub distinct_objects: u64,
}

/// The quads of one graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCounts {
    /// `TermId(0)` for the default graph.
    pub graph: TermId,
    pub triples: u64,
    pub distinct_subjects: u64,
    pub distinct_predicates: u64,
    pub distinct_objects: u64,
}

/// The distinct subjects typed with one class, over all graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassCounts {
    pub class: TermId,
    pub instances: u64,
}

/// A [`Snapshot`] with the dictionary locked for reading, for many lookups in a row without
/// taking the lock (or allocating a key buffer) for each. Writers wait while it lives: keep it
/// for a batch of lookups, not longer. Threads may share it (#891): it takes no lock of its own.
pub struct SnapshotReader<'a> {
    snapshot: &'a Snapshot,
    dict: std::sync::RwLockReadGuard<'a, Dictionary>,
}

thread_local! {
    /// The key buffer of [`SnapshotReader::term_id`], one per thread.
    static READER_KEY: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl SnapshotReader<'_> {
    /// The view this reader reads.
    pub fn snapshot(&self) -> &Snapshot {
        self.snapshot
    }

    /// Whether a language string of the dictionary has language tag `tag` (in lower case,
    /// without a base direction), from its key: the term is not decoded. `None` for any
    /// other id.
    pub fn language_is(&self, id: TermId, tag: &str) -> Option<bool> {
        if id.kind() != Kind::LangString || !id.is_dictionary() {
            return None;
        }
        let o = id.payload();
        if o == 0 || o as usize > self.dict.len() {
            return None;
        }
        // The kind byte, the tag (with `--direction`), a 0, the value.
        let key = &self.dict.raw_key(o as u32)[1..];
        let zero = key.iter().position(|&b| b == 0)?;
        let language = &key[..zero];
        let language = language
            .windows(2)
            .position(|w| w == b"--")
            .map_or(language, |at| &language[..at]);
        Some(language == tag.as_bytes())
    }

    /// The language tag of a language string of the dictionary as stored (with `--direction`
    /// when it has one), read from its key: the term is not decoded. `None` for any other id.
    pub fn language_tag(&self, id: TermId) -> Option<&str> {
        if id.kind() != Kind::LangString || !id.is_dictionary() {
            return None;
        }
        let o = id.payload();
        if o == 0 || o as usize > self.dict.len() {
            return None;
        }
        // The kind byte, the tag (with `--direction`), a 0, the value.
        let key = &self.dict.raw_key(o as u32)[1..];
        let zero = key.iter().position(|&b| b == 0)?;
        std::str::from_utf8(&key[..zero]).ok()
    }

    /// The value of a string or language string of the dictionary, read from its key: the
    /// term is not decoded. `None` for any other id (an inline string included).
    pub fn string_value(&self, id: TermId) -> Option<&str> {
        if !matches!(id.kind(), Kind::String | Kind::LangString) || !id.is_dictionary() {
            return None;
        }
        let o = id.payload();
        if o == 0 || o as usize > self.dict.len() {
            return None;
        }
        let key = self.dict.raw_key(o as u32);
        let (value, _) = ranks::sort_key(key).or_else(|| {
            // A directional language string: the value after the 0.
            let zero = key[1..].iter().position(|&b| b == 0)?;
            Some((&key[zero + 2..], &[][..]))
        })?;
        std::str::from_utf8(value).ok()
    }

    /// The datatype IRI and the lexical form of a typed literal of the dictionary
    /// ([`Kind::Typed`]), read from its key: the term is not decoded. `None` for any other id.
    pub fn typed_value(&self, id: TermId) -> Option<(&str, &str)> {
        if id.kind() != Kind::Typed || !id.is_dictionary() {
            return None;
        }
        let o = id.payload();
        if o == 0 || o as usize > self.dict.len() {
            return None;
        }
        let key = self.dict.raw_key(o as u32);
        let zero = key.get(1..)?.iter().position(|&b| b == 0)?;
        let datatype = std::str::from_utf8(&key[1..=zero]).ok()?;
        let value = std::str::from_utf8(&key[zero + 2..]).ok()?;
        Some((datatype, value))
    }

    /// The id of a term stored in this store, if any.
    pub fn term_id(&self, term: TermRef<'_>) -> Option<TermId> {
        READER_KEY.with_borrow_mut(|key| match dict::encode(term, key) {
            Encoded::Inline(id) => Some(id),
            Encoded::Key(kind) => self
                .dict
                .get(key)
                .filter(|&o| self.snapshot.holds(o))
                .map(|o| TermId::new(kind, u64::from(o))),
        })
    }

    /// The term an id stands for.
    pub fn term(&self, id: TermId) -> Result<Term, StoreError> {
        if let Some(t) = dict::inline_term(id) {
            return Ok(t);
        }
        if id.is_dictionary() {
            let o = id.payload();
            if o == 0 || o as usize > self.dict.len() {
                return Err(StoreError::Corrupt(format!("unknown term {id:?}")));
            }
            return Ok(self.dict.term(o as u32));
        }
        self.snapshot.term(id)
    }

    /// See [`Snapshot::quad_ids_for_pattern`].
    pub fn quad_ids_for_pattern(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
    ) -> impl Iterator<Item = [TermId; 4]> + use<> {
        self.snapshot.quad_ids_for_pattern(s, p, o, graph)
    }
}

impl Snapshot {
    /// A filter hiding the quads that repeat a triple already in a graph of a lower id (the
    /// default graph first): this view with it and [`GraphSelector::All`] reads the union of
    /// all graphs as an RDF merge, each triple once, with the scans on ids (#808). `Some(None)`
    /// when no triple is in two graphs.
    ///
    /// Found by one scan of all quads, then kept up to date after each commit from the subjects
    /// it touched ([`Store::touched_between`]), so that a write costs a scan of what it changed.
    /// The scan of the whole store is only made when `scan` says it is worth it; without it, and
    /// when the commits since the last result are not known, `None`. Also `None` for a
    /// transaction's view, once `cancelled` says so, or past [`MAX_UNION_COPIES`] copies.
    /// The RDF 1.2 triple terms of the store's dictionary, each with the ids of its subject,
    /// predicate and object (#9 of the enterprise tracker): row rules hide a triple term whose
    /// triple they hide, as the readers of the triple would otherwise see it there. Found once
    /// and then for the keys added since, so most calls find nothing new.
    pub fn triple_terms(&self) -> Arc<Vec<TripleTermIds>> {
        let mut kept = self.data.triple_terms.lock_unpoisoned();
        let dict = self.data.dict.read_unpoisoned();
        let len = dict.len();
        if kept.0 >= len {
            return Arc::clone(&kept.1);
        }
        let mut found: Vec<TripleTermIds> = kept.1.as_ref().clone();
        let mut key = Vec::new();
        let mut id_of = |term: TermRef<'_>| match dict::encode(term, &mut key) {
            Encoded::Inline(id) => id.0,
            Encoded::Key(kind) => dict
                .get(&key)
                .map_or(TripleTermIds::ABSENT, |o| TermId::new(kind, u64::from(o)).0),
        };
        for ordinal in kept.0 + 1..=len {
            let raw = dict.raw_key(ordinal as u32);
            if raw.first() != Some(&(Kind::Triple as u8)) || dict::is_compact(raw) {
                continue;
            }
            let Term::Triple(t) = dict.term(ordinal as u32) else {
                continue;
            };
            let nested = matches!(t.object, Term::Triple(_));
            found.push(TripleTermIds {
                id: TermId::new(Kind::Triple, ordinal as u64).0,
                subject: id_of(t.subject.as_ref().into()),
                predicate: id_of(t.predicate.as_ref().into()),
                object: id_of(t.object.as_ref()),
                nested,
            });
        }
        *kept = (len, Arc::new(found));
        Arc::clone(&kept.1)
    }

    pub fn union_copies(
        &self,
        scan: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Option<Arc<RowFilter>>> {
        let generation = self.generation?;
        // Held throughout: queries that arrive together wait for one scan.
        let mut cached = self.data.union_copies.lock_unpoisoned();
        let mut filter = match &*cached {
            Some((g, found)) if *g == generation => return Some(found.clone()),
            Some((g, found)) if *g < generation => {
                match Store::touched_between_inner(&self.inner, *g, generation) {
                    Some((resources, _)) => {
                        let mut f = found.as_deref().cloned().unwrap_or_default();
                        f.forget(&resources);
                        Some((f, resources))
                    }
                    None => None,
                }
            }
            _ => None,
        };
        let found = match filter.take() {
            // The subjects the commits touched, judged again from all their quads.
            Some((mut f, resources)) => {
                for &s in &resources {
                    if cancelled() {
                        return None;
                    }
                    let mut scan = self.quads.scan(Pattern::of_ids(
                        Some(TermId(s)),
                        None,
                        None,
                        GraphSelector::All,
                    ));
                    Self::hide_copies(&mut scan, &mut f, cancelled)?;
                }
                f
            }
            None if scan => {
                let mut f = RowFilter::new();
                let mut scan =
                    self.quads
                        .scan(Pattern::of_ids(None, None, None, GraphSelector::All));
                Self::hide_copies(&mut scan, &mut f, cancelled)?;
                f
            }
            None => return None,
        };
        if found.hidden_quads() > MAX_UNION_COPIES {
            return None;
        }
        let found = (!found.is_empty()).then(|| Arc::new(found));
        *cached = Some((generation, found.clone()));
        Some(found)
    }

    /// What reading the RDF merge of `graphs` (the default graph is id 0) as the union of
    /// all graphs hides: every quad of another graph, and the copies of a triple in those
    /// graphs after the first that holds it, as [`Snapshot::union_copies`] does for all
    /// graphs (#204). Made from the copies over all graphs: only a triple held by several
    /// graphs can have copies within some of them. `None` as for [`Snapshot::union_copies`].
    pub fn copies_within(
        &self,
        graphs: &[TermId],
        scan: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Arc<RowFilter>> {
        let all = self.union_copies(scan, cancelled)?;
        let shown: rustc_hash::FxHashSet<u64> = graphs.iter().map(|g| g.0).collect();
        let mut filter = RowFilter::new();
        filter.show_only_graphs(shown.iter().copied());
        if let Some(all) = all {
            self.hide_copies_in(&all, &|g| shown.contains(&g), &mut filter, cancelled)?;
        }
        Some(Arc::new(filter))
    }

    /// The copies [`Snapshot::union_copies`] hides, in the union of all graphs but `hidden`: a
    /// triple whose first copy is in one of those is shown in the next graph that holds it.
    pub fn union_copies_without(
        &self,
        hidden: &rustc_hash::FxHashSet<u64>,
        scan: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Option<Arc<RowFilter>>> {
        let all = self.union_copies(scan, cancelled)?;
        if hidden.is_empty() {
            return Some(all);
        }
        let Some(all) = all else {
            return Some(None);
        };
        let mut filter = RowFilter::new();
        self.hide_copies_in(&all, &|g| !hidden.contains(&g), &mut filter, cancelled)?;
        Some((!filter.is_empty()).then(|| Arc::new(filter)))
    }

    /// Hides in `filter` the copies of each triple of `all` (the copies over all graphs) after
    /// the first in the graphs `shown` takes.
    fn hide_copies_in(
        &self,
        all: &RowFilter,
        shown: &dyn Fn(u64) -> bool,
        filter: &mut RowFilter,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<()> {
        let mut triples: Vec<[u64; 3]> = all.quad_list().map(|q| [q[0], q[1], q[2]]).collect();
        triples.sort_unstable();
        triples.dedup();
        for [s, p, o] in triples {
            if cancelled() {
                return None;
            }
            // In SPOG order: the lowest graph first.
            let mut first = true;
            for q in self.quads.scan(Pattern::of_ids(
                Some(TermId(s)),
                Some(TermId(p)),
                Some(TermId(o)),
                GraphSelector::All,
            )) {
                if !shown(q[3]) {
                    continue;
                }
                if first {
                    first = false;
                } else {
                    filter.hide_quad(q);
                }
            }
        }
        Some(())
    }

    /// Hides in `filter` every quad of `scan` (in SPOG order) whose triple the quad before it
    /// has: the copies of a triple are next to each other, the lowest graph first.
    fn hide_copies(
        scan: &mut index::Scan,
        filter: &mut RowFilter,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<()> {
        let mut last: Option<[u64; 3]> = None;
        let mut chunk = Vec::new();
        loop {
            chunk.clear();
            if !scan.next_chunk(&mut chunk) {
                return Some(());
            }
            if cancelled() || filter.hidden_quads() > MAX_UNION_COPIES {
                return None;
            }
            for q in &chunk {
                let triple = [q[0], q[1], q[2]];
                if last == Some(triple) {
                    filter.hide_quad(*q);
                } else {
                    last = Some(triple);
                }
            }
        }
    }

    /// Whether any quad is in a named graph (one seek). Without, the union of all graphs is
    /// the default graph.
    pub fn has_named_graphs(&self) -> bool {
        self.quads.has_named_graphs()
    }

    /// The ids of the graphs that hold quads, in order: one seek per graph.
    pub fn graph_ids(&self) -> Vec<TermId> {
        self.quads.graph_ids().into_iter().map(TermId).collect()
    }

    /// Whether `graph` is a named graph that holds a quad this view shows: one seek.
    pub fn holds_named_graph(&self, graph: TermId) -> bool {
        graph != TermId::DEFAULT_GRAPH
            && graph.kind() != Kind::Ephemeral
            && self
                .quad_ids_for_pattern(None, None, None, GraphSelector::Graph(graph))
                .next()
                .is_some()
    }

    /// Ranks of the stored IRIs, blank nodes and `xsd:string` literals in the order of their
    /// texts (issue #171): comparing ranks of one kind compares the terms. Built on first
    /// use (one sort of those terms, holding the dictionary's read lock), and built again once
    /// the dictionary has grown by more than an eighth since; terms added in between have no
    /// rank.
    pub fn string_ranks(&self) -> Arc<StringRanks> {
        self.string_ranks_within(|covered| covered / 8)
    }

    /// [`Snapshot::string_ranks`] if they are built and cover nearly all terms (as there),
    /// without building them, nor waiting while they are built.
    pub fn string_ranks_built(&self) -> Option<Arc<StringRanks>> {
        let cached = match self.data.ranks.try_lock() {
            Ok(cached) => cached,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let r = cached.as_ref()?;
        let covered = r.covered() as usize;
        (covered + covered / 8 >= self.data.dict.read_unpoisoned().len()).then(|| Arc::clone(r))
    }

    /// Builds [`Snapshot::string_ranks`] ahead of the first query that needs them (`serve`,
    /// as a dataset opens) when the dictionary holds at most `max_terms` terms: they take 8
    /// bytes a term. The number of terms they were built for, else `None`.
    pub fn warm_string_ranks(&self, max_terms: usize) -> Option<usize> {
        let terms = self.data.dict.read_unpoisoned().len();
        (terms <= max_terms).then(|| self.string_ranks().covered() as usize)
    }

    /// Whether [`Snapshot::string_ranks_in_background`] is building them now.
    pub fn string_ranks_building(&self) -> bool {
        self.data
            .ranks_building
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Builds [`Snapshot::string_ranks`] on a thread of its own, unless that is under way,
    /// so that later queries find them built while this one does without (#10). Whether this
    /// started it.
    pub fn string_ranks_in_background(&self) -> bool {
        if self
            .data
            .ranks_building
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return false;
        }
        let snapshot = self.clone();
        std::thread::spawn(move || {
            snapshot.string_ranks();
            snapshot
                .data
                .ranks_building
                .store(false, std::sync::atomic::Ordering::Release);
        });
        true
    }

    /// [`Snapshot::string_ranks`], built again once more than `slack(covered)` terms have no
    /// rank.
    fn string_ranks_within(&self, slack: impl Fn(usize) -> usize) -> Arc<StringRanks> {
        let mut cached = self.data.ranks.lock_unpoisoned();
        let dict = self.data.dict.read_unpoisoned();
        if let Some(r) = cached.as_ref() {
            let covered = r.covered() as usize;
            if covered + slack(covered) >= dict.len() {
                return Arc::clone(r);
            }
        }
        let r = Arc::new(StringRanks::build(&dict));
        *cached = Some(Arc::clone(&r));
        r
    }

    /// The ranks (see [`Snapshot::string_ranks`]) of the ranked terms of `kind` whose text (an
    /// IRI, blank node label or string value) starts with `prefix`, for `STRSTARTS` and
    /// `REGEX(?x, "^...")`. Empty for a kind without ranks.
    pub fn string_prefix(
        &self,
        ranks: &StringRanks,
        kind: Kind,
        prefix: &str,
    ) -> std::ops::Range<u32> {
        ranks.prefix(&self.data.dict.read_unpoisoned(), kind, prefix)
    }

    /// The IRIs starting with `prefix` that are the subject of a quad in any graph, at most
    /// `limit`: from the string ranks, plus the IRIs added since they were built (at most
    /// 65,536 terms, else the ranks are built again), without a scan of the quads. For Linked Data, which serves `IRI#...` with `IRI`.
    pub fn subjects_with_prefix(&self, prefix: &str, limit: usize) -> Vec<NamedNode> {
        // The terms without a rank are read one by one, so keep them few: past this, the
        // ranks are built again (once, for every later request).
        const UNRANKED: usize = 65_536;
        let ranks = self.string_ranks_within(|covered| (covered / 8).min(UNRANKED));
        let mut ids = Vec::new();
        {
            let dict = self.data.dict.read_unpoisoned();
            for r in ranks.prefix(&dict, Kind::Iri, prefix) {
                ids.extend(ranks.id(Kind::Iri, r));
            }
            for o in ranks.covered() + 1..=dict.len() as u32 {
                if dict
                    .iri_text(dict.raw_key(o))
                    .is_some_and(|t| t.starts_with(prefix.as_bytes()))
                {
                    ids.push(TermId::new(Kind::Iri, u64::from(o)));
                }
            }
        }
        ids.into_iter()
            .filter(|&id| {
                self.quad_ids_for_pattern(Some(id), None, None, GraphSelector::All)
                    .next()
                    .is_some()
            })
            .filter_map(|id| match self.term(id) {
                Ok(Term::NamedNode(n)) => Some(n),
                _ => None,
            })
            .take(limit)
            .collect()
    }

    /// Whether every object of `predicate`, in any graph, is an IRI or a blank node, as the
    /// counts kept with the quad indexes tell (#185): `Some(true)` only when that is certain.
    /// `None` when the counts are not kept per predicate.
    pub fn objects_are_resources(&self, predicate: TermId) -> Option<bool> {
        self.quads.objects_are_resources(predicate.0)
    }

    /// A count over the triple pattern `?s ?p ?o` (three distinct variables) in `graph`, from
    /// the counts kept with the quad indexes, without a scan: [`TripleCount::Rows`] is the
    /// number of solutions, [`TripleCount::Distinct`] that of distinct values of a position.
    /// With `kinds = Some((position, kinds))`, only the solutions whose term at `position` is
    /// of one of `kinds` count (`FILTER isLiteral(?o)`); a distinct count then has to be of
    /// that same position.
    ///
    /// Writes not yet compacted are counted in (issue #213). `None` when the counts don't
    /// answer it: the permutation holds more than 4,096 uncompacted writes, the graph selector
    /// is [`GraphSelector::AnyNamed`], or the combination is not kept.
    pub fn count_triples(
        &self,
        graph: GraphSelector,
        count: TripleCount,
        kinds: Option<(usize, &[Kind])>,
    ) -> Option<u64> {
        // The position the answer is read at.
        if self.rows.is_some() {
            return None;
        }
        let at = match (count, kinds) {
            (TripleCount::Distinct(d), Some((k, _))) if d != k => return None,
            (TripleCount::Distinct(d), _) => d,
            (TripleCount::Rows, Some((k, _))) => k,
            (TripleCount::Rows, None) => 0,
        };
        if at > 2 {
            return None;
        }
        let distinct = matches!(count, TripleCount::Distinct(_));
        let sum = |k: &crate::stats::KindCounts| -> u64 {
            let counts = if distinct { &k.distinct } else { &k.rows };
            kinds.map_or(0, |(_, ks)| ks.iter().map(|k| counts[*k as usize]).sum())
        };
        match graph {
            GraphSelector::Default | GraphSelector::Graph(_) => {
                let key = match graph {
                    GraphSelector::Graph(g) => g.0,
                    _ => 0,
                };
                // GSPO, GPOS, GOSP: the graph first, then the position.
                let stats = self.quads.stats(3 + at)?;
                let Some(group) = stats.group(key)? else {
                    return Some(0);
                };
                Some(match (kinds, distinct) {
                    (Some(_), _) => sum(&group.kinds1),
                    (None, true) => group.distinct1,
                    (None, false) => group.rows,
                })
            }
            // SPOG, POSG, OSPG: the position first. Rows are quads: one per graph a triple
            // is in, as the scans of the union of all graphs give them.
            GraphSelector::All => {
                let stats = self.quads.stats(at)?;
                Some(match (kinds, distinct) {
                    (Some(_), _) => sum(&stats.kinds0),
                    (None, true) => stats.distinct[0],
                    (None, false) => stats.rows,
                })
            }
            GraphSelector::AnyNamed => None,
        }
    }

    /// Per predicate of the default graph, in id order: (predicate, quads, distinct subjects,
    /// distinct objects), from the counts kept with the quad indexes, for `?s ?p ?o GROUP BY
    /// ?p` (#243). `None` when they don't answer it: a permutation has writes not yet
    /// compacted, there are more than 4,096 predicates, or a named graph has quads (the
    /// per-predicate counts are kept over all graphs only).
    pub fn predicate_counts(&self) -> Option<Vec<(TermId, u64, u64, u64)>> {
        use crate::index::{GSPO, POSG, PSOG};
        if self.rows.is_some() {
            return None;
        }
        let graphs = self.quads.stats(GSPO)?;
        if graphs.groups.as_ref()?.iter().any(|g| g.key != 0) {
            return None;
        }
        let (by_o, by_s) = (self.quads.stats(POSG)?, self.quads.stats(PSOG)?);
        let (by_o, by_s) = (by_o.groups.as_ref()?, by_s.groups.as_ref()?);
        Some(
            by_o.iter()
                .zip(by_s)
                .map(|(o, s)| (TermId(o.key), o.rows, s.distinct1, o.distinct1))
                .collect(),
        )
    }

    /// This view for a query whose default graph is the union of all graphs: SPARQL
    /// evaluation then asks for the quads of every graph, the default one included. Otherwise
    /// such a request only comes from `GRAPH ?g`, which drops default-graph quads anyway, so
    /// they are not read.
    /// Whether every graph holding a quad is among `graphs` (sorted; the default graph is id 0).
    pub(crate) fn graphs_within(&self, graphs: &[TermId]) -> bool {
        let ids: Vec<u64> = graphs.iter().map(|g| g.0).collect();
        self.quads.graphs_within(&ids)
    }

    /// This view without the quads `rows` hides (#202): every scan of it, and so every query
    /// on it, leaves them out. The counts kept with the quad indexes do not answer for such a
    /// view ([`Snapshot::count_triples`] and the like give `None`), so their callers scan.
    pub fn with_rows(mut self, rows: Option<Arc<RowFilter>>) -> Self {
        self.rows = rows.filter(|r| !r.is_empty());
        self
    }

    /// A new view of the same quads, as [`Store::snapshot`] gave it: it hides nothing, reads
    /// the store's own default graph, and shares none of the terms and tables this one's
    /// queries made up. For a view kept to be read again by other queries.
    pub fn again(&self) -> Snapshot {
        Snapshot {
            inner: Arc::clone(&self.inner),
            data: Arc::clone(&self.data),
            quads: self.quads.clone(),
            ephemeral: Arc::default(),
            all_graphs: false,
            merged_default: MergedDefault::Plain,
            tables: table::pending(),
            rows: None,
            generation: self.generation,
            stored: self.stored,
            stop: None,
            stored_default: Arc::default(),
        }
    }

    /// The [`Store::generation`] of the quads this view reads; `None` for a transaction's view.
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// What a count through a row filter is kept for ([`RowFilter::kept_count`]): the store,
    /// the generation and the data epoch of the quads this view reads; `None` for a
    /// transaction's view.
    pub(crate) fn count_version(&self) -> Option<rows::CountVersion> {
        Some((self.inner.id, self.generation?, self.data_epoch()))
    }

    /// The quads the view's row filter hides in this version of the data, by predicate
    /// (#889), worked out once per version: the quads of each hidden subject, those that
    /// refer to a hidden resource, and those of a predicate hidden on some subjects. None when
    /// the filter's are not worked out ([`RowFilter::touched_from`]), or it hides more than
    /// [`MAX_TOUCHED_FROM`] resources.
    pub(crate) fn touched_predicates(&self) -> rows::Touched {
        let rows = self.rows()?;
        let version = self.count_version()?;
        if let Some(touched) = rows.kept_touched(version) {
            return touched;
        }
        let touched = self.read_touched(rows).map(Arc::new);
        rows.keep_touched(version, touched.clone());
        touched
    }

    /// The geometry literals that quads the view's row filter hides have as their object
    /// (#925): a geometry no other list keeps out is the object of a quad the view shows.
    /// `None` when they are not worked out ([`Snapshot::touched_predicates`]) or the filter
    /// hides whole predicates or graphs.
    pub fn hidden_geometries(&self) -> Option<Vec<TermId>> {
        let hidden = self.touched_predicates()?;
        Some(
            hidden
                .geometries
                .as_ref()?
                .iter()
                .map(|&g| TermId(g))
                .collect(),
        )
    }

    /// Works out what reads through the view's row filter use, for this version of the data:
    /// the quads it hides by predicate ([`Snapshot::touched_predicates`]). For a server to do
    /// before the first read under the filter asks for it (#889: 0.1 s for 160,000 hidden
    /// resources).
    pub fn prepare_rows(&self) {
        self.touched_predicates();
    }

    fn read_touched(&self, rows: &RowFilter) -> Option<rows::Hidden> {
        let (subjects, objects, pairs, quads) = rows.touched_from()?;
        if subjects.len() + objects.len() + pairs.len() > MAX_TOUCHED_FROM {
            return None;
        }
        let mut counts: rustc_hash::FxHashMap<u64, u64> = rustc_hash::FxHashMap::default();
        let mut geometries: Vec<u64> = Vec::new();
        let mut chunk = Vec::new();
        // Each hidden quad is counted where it is first found: with its subject, else with its
        // object, else with its subject and predicate.
        let mut read = |pattern: Pattern, counted: &dyn Fn(&[u64; 4]) -> bool| {
            let mut scan = self.quads.scan_sorted(pattern, None);
            loop {
                chunk.clear();
                if !scan.next_chunk(&mut chunk) {
                    break;
                }
                for q in &chunk {
                    if !rows.hides_predicate(q[1]) && counted(q) {
                        *counts.entry(q[1]).or_default() += 1;
                        if TermId(q[2]).kind() == Kind::Geometry {
                            geometries.push(q[2]);
                        }
                    }
                }
            }
        };
        for s in subjects {
            read(
                Pattern::of_ids(Some(TermId(s)), None, None, GraphSelector::All),
                &|_| true,
            );
        }
        for o in objects {
            read(
                Pattern::of_ids(None, None, Some(TermId(o)), GraphSelector::All),
                &|q| !rows.hides_subject(q[0]),
            );
        }
        for (s, p) in pairs {
            let pattern =
                Pattern::of_ids(Some(TermId(s)), Some(TermId(p)), None, GraphSelector::All);
            read(pattern, &|q| {
                !rows.hides_subject(q[0]) && !rows.hides_object(q[2])
            });
        }
        let graphs = !rows.hidden_graphs().is_empty();
        let exact = quads.is_empty() && !graphs;
        for p in quads {
            counts.entry(p).or_default();
        }
        geometries.sort_unstable();
        geometries.dedup();
        let geometries = (!rows.hides_some_predicate() && !graphs).then_some(geometries);
        Some(rows::Hidden {
            counts,
            exact,
            geometries,
        })
    }

    /// The instances of each class of this view (#889): its `rdf:type` quads counted by
    /// object ([`Snapshot::value_counts`]), so through a row filter what it leaves. `None`
    /// when a named graph has quads (a subject typed in two graphs would count twice), as for
    /// [`Snapshot::predicate_counts`], past `max` classes, or once `cancelled`.
    pub fn class_counts(
        &self,
        max: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<(TermId, u64)>> {
        let graphs = self.quads.stats(crate::index::GSPO)?;
        if graphs.groups.as_ref()?.iter().any(|g| g.key != 0) {
            return None;
        }
        let Some(rdf_type) = self.term_id(oxigraph::model::vocab::rdf::TYPE.into()) else {
            return Some(Vec::new());
        };
        self.value_counts(
            None,
            Some(rdf_type),
            None,
            GraphSelector::All,
            2,
            max,
            cancelled,
        )
    }

    /// The number of quads of each predicate of this view (#889), as
    /// [`Snapshot::predicate_counts`] gives them, and through a row filter the store's less
    /// those it hides ([`Snapshot::touched_predicates`]). Predicates with none are left out.
    pub fn predicate_rows(&self) -> Option<Vec<(TermId, u64)>> {
        let Some(rows) = self.rows() else {
            return Some(
                self.predicate_counts()?
                    .into_iter()
                    .map(|(p, n, _, _)| (p, n))
                    .collect(),
            );
        };
        let hidden = self.touched_predicates()?;
        if !hidden.exact {
            return None;
        }
        let all = self.clone().with_rows(None).predicate_counts()?;
        Some(
            all.into_iter()
                .filter(|(p, ..)| !rows.hides_predicate(p.0))
                .map(|(p, n, _, _)| (p, n - hidden.counts.get(&p.0).copied().unwrap_or(0).min(n)))
                .filter(|&(_, n)| n > 0)
                .collect(),
        )
    }

    /// The [`Store::data_epoch`] of the data this view reads: ids of views of different epochs
    /// mean different terms (an online compaction renumbered them, #760). Work derived from
    /// the data by id, brought up to date from one view to the next, starts over when it
    /// changes.
    pub fn data_epoch(&self) -> u64 {
        self.data.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A number unique to the store this view reads, among the stores of this process: with
    /// [`Snapshot::generation`], a key for what is derived from these quads.
    pub fn store_id(&self) -> u64 {
        self.inner.id
    }

    /// This view with the result tables registered on this thread so far (see
    /// [`register_table`]): for a snapshot taken before the rewrite that registered them.
    pub fn with_pending_tables(mut self) -> Self {
        self.tables = table::pending();
        self
    }

    /// What this view hides, if anything.
    pub fn rows(&self) -> Option<&Arc<RowFilter>> {
        self.rows.as_ref()
    }

    pub fn with_all_graphs(mut self) -> Self {
        self.all_graphs = true;
        self
    }

    /// This view with its default graph read as an RDF merge (see [`MergedDefault`]): the
    /// quads SPARQL evaluation asks of the default graph are those of the merged graphs, each
    /// triple once.
    pub fn with_merged_default(mut self, merged: MergedDefault) -> Self {
        self.merged_default = merged;
        self
    }

    /// The triples of the merged default graph matching a pattern, each once, as default-graph
    /// quads. Read from a permutation whose last column is the graph, where the copies of a
    /// triple in several graphs are adjacent.
    fn merged_quads(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        unknown: bool,
    ) -> impl Iterator<Item = Result<InternalQuad<TermId>, StoreError>> + use<> {
        let triples = if unknown {
            Either::Left(std::iter::empty())
        } else {
            match &self.merged_default {
                // A few graphs of many, read by predicate or whole: their own scans, merged. A
                // lookup by subject or object (a join's probe) is one seek in all graphs
                // instead, with the other graphs' copies filtered out (#204).
                MergedDefault::Graphs(graphs)
                    if graphs.len() <= MERGE_GRAPH_SCANS && s.is_none() && o.is_none() =>
                {
                    Either::Right(Either::Left(GraphMerge {
                        scans: graphs
                            .iter()
                            .map(|g| {
                                let scan: Box<dyn Iterator<Item = [TermId; 4]>> = Box::new(
                                    self.quad_ids_for_pattern(s, p, o, GraphSelector::Graph(*g)),
                                );
                                scan.peekable()
                            })
                            .collect(),
                        order: scan_order(s.is_some(), p.is_some(), o.is_some()),
                        last: None,
                    }))
                }
                // All graphs in one scan: the graph is the last column of the permutation read,
                // so the copies of a triple are next to each other.
                merged => {
                    let graphs = match merged {
                        MergedDefault::Graphs(g) => Some(Arc::clone(g)),
                        _ => None,
                    };
                    let mut last: Option<[TermId; 3]> = None;
                    Either::Right(Either::Right(
                        self.quad_ids_for_pattern(s, p, o, GraphSelector::All)
                            .filter(move |q| {
                                graphs
                                    .as_ref()
                                    .is_none_or(|g| g.binary_search(&q[3]).is_ok())
                            })
                            .filter_map(move |q| {
                                let triple = [q[0], q[1], q[2]];
                                (last != Some(triple)).then(|| {
                                    last = Some(triple);
                                    triple
                                })
                            }),
                    ))
                }
            }
        };
        triples.map(|[subject, predicate, object]| {
            Ok(InternalQuad {
                subject,
                predicate,
                object,
                graph_name: None,
            })
        })
    }

    /// Whether an id means the same term in this view and in `other`: both are views of the
    /// same store's data (a compaction gives the store new data and new ids).
    pub fn shares_ids_with(&self, other: &Snapshot) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// Locks the dictionary for a batch of lookups (see [`SnapshotReader`]).
    pub fn reader(&self) -> SnapshotReader<'_> {
        SnapshotReader {
            snapshot: self,
            dict: self.data.dict.read_unpoisoned(),
        }
    }

    /// The quads of this view: under a row filter (#202), those it shows.
    pub fn len(&self) -> usize {
        match &self.rows {
            None => self.quads.len(),
            Some(rows) => self
                .quads
                .scan(Pattern::of_ids(None, None, None, GraphSelector::All))
                .with_rows(Some(rows))
                .count(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match &self.rows {
            None => self.quads.len() == 0,
            Some(rows) => self
                .quads
                .scan(Pattern::of_ids(None, None, None, GraphSelector::All))
                .with_rows(Some(rows))
                .next()
                .is_none(),
        }
    }

    /// The id of a term stored in this store (or a column of this query's result tables), if
    /// any.
    pub fn term_id(&self, term: TermRef<'_>) -> Option<TermId> {
        if !self.tables.is_empty()
            && let TermRef::NamedNode(n) = term
            && let Some(id) = table::column(&self.tables, n.as_str())
        {
            return Some(id);
        }
        term_id(&self.data.dict.read_unpoisoned(), term)
            .filter(|id| !id.is_dictionary() || self.holds(id.payload() as u32))
    }

    /// For each language-tagged, typed or geometry literal of the dictionary among `ids`,
    /// calls `f(i, tag)` with its position and tag: the language (with `--direction`) or the
    /// datatype IRI, as bytes. One lock of the dictionary for all of them; other ids are
    /// skipped. LANG and DATATYPE of a literal read only its kind and tag.
    pub fn literal_tags(
        &self,
        ids: &[TermId],
        f: &mut dyn FnMut(usize, &[u8]),
    ) -> Result<(), StoreError> {
        let dict = self.data.dict.read_unpoisoned();
        for (i, id) in ids.iter().enumerate() {
            if !matches!(id.kind(), Kind::LangString | Kind::Typed | Kind::Geometry)
                || !id.is_dictionary()
            {
                continue;
            }
            let o = id.payload();
            if o == 0 || o as usize > dict.len() {
                return Err(StoreError::Corrupt(format!("unknown term {id:?}")));
            }
            let key = dict.raw_key(o as u32);
            // A compact key is a WKT literal: its datatype without writing its text.
            if dict::is_compact(key) {
                f(i, tripletrail_geo::WKT_LITERAL.as_str().as_bytes());
                continue;
            }
            let (prefix, _) = dict::split_key(key);
            // The kind byte, the tag, and its zero separator.
            f(i, &prefix[1..prefix.len() - 1]);
        }
        Ok(())
    }

    /// The term an id stands for.
    pub fn term(&self, id: TermId) -> Result<Term, StoreError> {
        if let Some(t) = dict::inline_term(id) {
            return Ok(t);
        }
        match id.kind() {
            Kind::Ephemeral => self
                .ephemeral
                .read_unpoisoned()
                .term(id.payload())
                .ok_or_else(|| StoreError::Corrupt(format!("unknown term {id:?}"))),
            _ if id.is_dictionary() => {
                let dict = self.data.dict.read_unpoisoned();
                let o = id.payload();
                if o == 0 || o as usize > dict.len() {
                    return Err(StoreError::Corrupt(format!("unknown term {id:?}")));
                }
                Ok(dict.term(o as u32))
            }
            // Result-table rows and columns are not data; named for completeness only.
            Kind::Row => Ok(Term::BlankNode(oxigraph::model::BlankNode::new_unchecked(
                format!("mgrow{:x}", id.payload()),
            ))),
            Kind::Column => Ok(Term::NamedNode(oxigraph::model::NamedNode::new_unchecked(
                format!(
                    "urn:tripletrail:table:{}:{}",
                    id.payload() >> 16,
                    id.payload() & 0xffff
                ),
            ))),
            _ => Err(StoreError::Corrupt(format!("not a term: {id:?}"))),
        }
    }

    /// The order of two dictionary terms of the same kind: IRIs, blank nodes or simple
    /// literals (SPARQL orders each of these by its text), or language-tagged strings without
    /// a base direction (by value, then language tag). `None` for other ids.
    pub fn cmp_texts(&self, a: TermId, b: TermId) -> Option<std::cmp::Ordering> {
        if a.kind() != b.kind()
            || !matches!(
                a.kind(),
                Kind::Iri | Kind::Blank | Kind::String | Kind::LangString
            )
            || !a.is_dictionary()
            || !b.is_dictionary()
        {
            return None;
        }
        let dict = self.data.dict.read_unpoisoned();
        let key = |id: TermId| {
            let o = id.payload();
            (o != 0 && o as usize <= dict.len())
                .then(|| ranks::text_key(&dict, dict.raw_key(o as u32)))
                .flatten()
        };
        // Texts are in UTF-8, whose byte order is the order of their characters.
        Some(key(a)?.cmp(&key(b)?))
    }

    /// The parsed geometry of a geometry literal in the store, parsed on first use.
    pub fn geometry(&self, id: TermId) -> Option<Arc<Geom>> {
        self.data.geometry(id)
    }

    /// The parsed geometry of a geometry literal in the store, without keeping it in the
    /// store's cache (one already there is returned).
    pub fn geometry_transient(&self, id: TermId) -> Option<Arc<Geom>> {
        self.data.geometry_transient(id)
    }

    /// The box (`[min lon, min lat, max lon, max lat]`) of the geometry literal with id `id` in
    /// the lon/lat index frame (#522, decision record 0011), as `f32` rounded outward: a lens
    /// for finding candidates, never an answer. For a projected geometry, the frame box the
    /// checkpoint saved (with this build's transform stamp), else computed from the geometry
    /// ([`tripletrail_geo::frame_box`]); for a geographic one, its own box as it is, which is
    /// not bounded like a projected one's (it may be wider than 180 degrees or reach off the
    /// globe). `None` for an empty geometry, one that is not valid, or a projected one whose
    /// CRS has no transform to CRS84 here (or that leaves the globe or spans more than 180
    /// degrees).
    pub fn geometry_frame_box(&self, id: TermId) -> Option<[f32; 4]> {
        self.data.geometry_frame_box(id)
    }

    fn quad_ids(&self, quad: QuadRef<'_>) -> Option<[u64; 4]> {
        quad_ids(&self.data.dict.read_unpoisoned(), quad)
    }

    pub fn contains<'a>(&self, quad: impl Into<QuadRef<'a>>) -> bool {
        self.quad_ids(quad.into()).is_some_and(|q| {
            self.quads.contains(&q) && !self.rows.as_ref().is_some_and(|r| r.hides(&q))
        })
    }

    /// Ids of the quads matching a pattern of ids, as `[s, p, o, g]` with `g == 0` for the
    /// default graph. `graph`: see [`GraphSelector`].
    pub fn quad_ids_for_pattern(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
    ) -> impl Iterator<Item = [TermId; 4]> + use<> {
        self.quads
            .scan(Pattern::of_ids(s, p, o, graph))
            .with_rows(self.rows.as_ref())
            .map(|q| [TermId(q[0]), TermId(q[1]), TermId(q[2]), TermId(q[3])])
    }

    /// As [`Snapshot::quad_ids_for_pattern`], sorted by position `by` (0 subject, 1
    /// predicate, 2 object) when a quad index gives that order: always for a position after
    /// the bound ones in SPO, POS or OSP order, and for the subject of `?s <p> ?o` (issue
    /// #168). Otherwise in the order of [`Snapshot::quad_ids_for_pattern`].
    pub fn quad_ids_sorted(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
        by: usize,
    ) -> impl Iterator<Item = [TermId; 4]> + use<> {
        self.quad_ids_by(s, p, o, graph, Some(by))
    }

    /// How many quads matching a pattern of ids hold each value at position `by` (0 subject,
    /// 1 predicate, 2 object), as `(value, quads)` in id order: `?f a ?c GROUP BY ?c` with
    /// `COUNT(*)`. A value's quads are read until there are [`RUN`] of them; the rest are
    /// counted from the block index (as [`Snapshot::estimate_ids`] does) and skipped by a
    /// seek, so a value with millions of quads costs a few blocks. Through a row filter every
    /// quad is read and those it hides are left out (#889). `None` when no permutation
    /// gives the order, for [`GraphSelector::AnyNamed`] (whose estimates are not exact), or
    /// past `max` values, or once `cancelled`.
    #[allow(clippy::too_many_arguments)]
    pub fn value_counts(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
        by: usize,
        max: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Vec<(TermId, u64)>> {
        /// Quads of one value read before its count is taken from the block index.
        const RUN: u64 = 256;
        if by > 2 || matches!(graph, GraphSelector::AnyNamed) || [s, p, o][by].is_some() {
            return None;
        }
        // Through a row filter (#889) each quad is tested and counted: the block index counts
        // the hidden ones too.
        let rows = self.rows.as_deref();
        if rows.is_some_and(|r| p.is_some_and(|p| r.hides_all(None, Some(p.0), None))) {
            return Some(Vec::new());
        }
        // Kept per version of the data, as the counts through a filter.
        let kept = rows.zip(self.count_version()).map(|(rows, version)| {
            let key: rows::CountKey = ([s.map(|s| s.0), p.map(|p| p.0), o.map(|o| o.0)], graph);
            (rows, version, key)
        });
        if let Some((rows, version, key)) = &kept
            && let Some(groups) = rows.kept_groups(*version, key, by)
        {
            return (groups.len() <= max).then(|| groups.to_vec());
        }
        let pattern = Pattern::of_ids(s, p, o, graph);
        let mut scan = self.quads.scan_sorted(pattern, Some(by));
        if scan.sorted_by() != Some(by) {
            return None;
        }
        let mut out: Vec<(TermId, u64)> = Vec::new();
        let mut read = 0u64;
        while let Some(q) = scan.next() {
            read += 1;
            if read.is_multiple_of(65_536) && cancelled() {
                return None;
            }
            if rows.is_some_and(|r| r.hides(&q)) {
                continue;
            }
            let v = q[by];
            let full = out.len() >= max;
            match out.last_mut() {
                Some((last, n)) if last.0 == v => {
                    *n += 1;
                    if *n == RUN && rows.is_none() {
                        let mut bound = [s, p, o];
                        bound[by] = Some(TermId(v));
                        let [s, p, o] = bound;
                        *n = self.quads.estimate(Pattern::of_ids(s, p, o, graph)) as u64;
                        if cancelled() {
                            return None;
                        }
                        match v.checked_add(1) {
                            Some(next) => scan.seek(next),
                            None => break,
                        }
                    }
                }
                Some((last, _)) if last.0 > v => return None,
                _ if full => return None,
                _ => out.push((TermId(v), 1)),
            }
        }
        if let Some((rows, version, key)) = kept {
            rows.keep_groups(version, key, by, out.as_slice().into());
        }
        Some(out)
    }

    /// The nodes of a graph: every term that is the subject or object of one of its quads, in
    /// id order, each once (#721: what a zero-length path between two variables matches).
    /// Read from the subject- and object-sorted permutations side by side, a few quads of each
    /// value and then a seek past it, so a node with many quads costs about one seek. `None` for
    /// [`GraphSelector::AnyNamed`], under a row filter or a merged default graph, past `max`
    /// nodes, or once `cancelled`.
    pub fn node_ids(
        &self,
        graph: GraphSelector,
        max: usize,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<TermId>> {
        /// Quads of one value read before seeking past it.
        const RUN: u32 = 4;
        if matches!(graph, GraphSelector::AnyNamed)
            || self.rows.is_some()
            || !matches!(self.merged_default, MergedDefault::Plain)
        {
            return None;
        }
        let each = |by: usize| -> Option<Vec<TermId>> {
            let mut scan = self
                .quads
                .scan_sorted(Pattern::of_ids(None, None, None, graph), Some(by));
            if scan.sorted_by() != Some(by) {
                return None;
            }
            let mut out: Vec<TermId> = Vec::new();
            let mut run = 0u32;
            let mut read = 0u64;
            while let Some(q) = scan.next() {
                read += 1;
                if read.is_multiple_of(65_536) && cancelled() {
                    return None;
                }
                let v = q[by];
                match out.last() {
                    Some(last) if last.0 == v => {
                        run += 1;
                        if run == RUN {
                            match v.checked_add(1) {
                                Some(next) => scan.seek(next),
                                None => break,
                            }
                        }
                    }
                    Some(last) if last.0 > v => return None,
                    _ if out.len() >= max => return None,
                    _ => {
                        out.push(TermId(v));
                        run = 0;
                    }
                }
            }
            Some(out)
        };
        // The subjects and the objects side by side.
        let (subjects, objects) = std::thread::scope(|scope| {
            let objects = scope.spawn(|| each(2));
            let subjects = each(0);
            (subjects, objects.join().ok().flatten())
        });
        let (subjects, objects) = (subjects?, objects?);
        let mut nodes = Vec::with_capacity(subjects.len() + objects.len());
        let (mut i, mut j) = (0, 0);
        while i < subjects.len() || j < objects.len() {
            let next = match (subjects.get(i), objects.get(j)) {
                (Some(a), Some(b)) if a <= b => {
                    i += 1;
                    if a == b {
                        j += 1;
                    }
                    *a
                }
                (_, Some(b)) => {
                    j += 1;
                    *b
                }
                (Some(a), None) => {
                    i += 1;
                    *a
                }
                (None, None) => unreachable!(),
            };
            if nodes.len() >= max {
                return None;
            }
            nodes.push(next);
        }
        Some(nodes)
    }

    /// [`Snapshot::quad_ids_sorted`] with `by: None`: any order.
    pub(crate) fn quad_ids_by(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
        by: Option<usize>,
    ) -> impl Iterator<Item = [TermId; 4]> + use<> {
        self.quads
            .scan_sorted(Pattern::of_ids(s, p, o, graph), by)
            .with_rows(self.rows.as_ref())
            .map(|q| [TermId(q[0]), TermId(q[1]), TermId(q[2]), TermId(q[3])])
    }

    /// What a dataset description (VoID) says about the store: totals over all graphs, per
    /// graph and per predicate, from the counts kept with the quad indexes, and the instances
    /// of each class from a read of the `rdf:type` quads. Quads count once per graph they are
    /// in. While writes are not yet folded into the indexes and are under 1 % of them, the
    /// numbers leave them out; past that, the indexes are read. `None` once `cancelled`.
    pub fn dataset_counts(&self, cancelled: &dyn Fn() -> bool) -> Option<DatasetCounts> {
        use crate::index::{GOSP, GPOS, GSPO, OSPG, POSG, PSOG, SPOG};
        if self.rows.is_some() {
            return None;
        }
        let stats = |perm| self.quads.current_stats(perm, cancelled);
        let (spog, posg, ospg) = (stats(SPOG)?, stats(POSG)?, stats(OSPG)?);
        let entities = spog.kinds0.distinct[Kind::Iri as usize];
        let predicates = match (&posg.groups, &stats(PSOG)?.groups) {
            (Some(by_o), Some(by_s)) => Some(
                by_o.iter()
                    .zip(by_s)
                    .map(|(o, s)| PredicateCounts {
                        predicate: TermId(o.key),
                        triples: o.rows,
                        distinct_subjects: s.distinct1,
                        distinct_objects: o.distinct1,
                    })
                    .collect(),
            ),
            _ => None,
        };
        let (gspo, gpos, gosp) = (stats(GSPO)?, stats(GPOS)?, stats(GOSP)?);
        let graphs = match (&gspo.groups, &gpos.groups, &gosp.groups) {
            (Some(s), Some(p), Some(o)) => Some(
                s.iter()
                    .zip(p)
                    .zip(o)
                    .map(|((s, p), o)| GraphCounts {
                        graph: TermId(s.key),
                        triples: s.rows,
                        distinct_subjects: s.distinct1,
                        distinct_predicates: p.distinct1,
                        distinct_objects: o.distinct1,
                    })
                    .collect(),
            ),
            _ => None,
        };
        // Instances per class: distinct subjects per object of `rdf:type`, read in POSG order.
        let mut classes: Vec<ClassCounts> = Vec::new();
        if let Some(rdf_type) = self.term_id(oxigraph::model::vocab::rdf::TYPE.into()) {
            let mut last: Option<(TermId, TermId)> = None;
            for (i, q) in self
                .quad_ids_sorted(None, Some(rdf_type), None, GraphSelector::All, 2)
                .enumerate()
            {
                if i % 65_536 == 0 && cancelled() {
                    return None;
                }
                if last == Some((q[2], q[0])) {
                    continue;
                }
                match classes.last_mut() {
                    Some(c) if c.class == q[2] => c.instances += 1,
                    _ => classes.push(ClassCounts {
                        class: q[2],
                        instances: 1,
                    }),
                }
                last = Some((q[2], q[0]));
            }
        }
        Some(DatasetCounts {
            triples: spog.rows,
            distinct_subjects: spog.distinct[0],
            distinct_predicates: posg.distinct[0],
            distinct_objects: ospg.distinct[0],
            entities,
            predicates,
            graphs,
            classes,
        })
    }

    /// How many quads with predicate `p` one value of the subject (`subject`) or object side
    /// matches on average, weighted by how often values come up (as a join key bound from
    /// the data does), over all graphs: from the counts kept with the quad indexes (#210).
    /// `None` when they don't have it (the predicate is only in uncompacted writes, or there
    /// are more than 4,096 predicates).
    pub fn predicate_fanout(&self, p: TermId, subject: bool) -> Option<u64> {
        self.quads.fanout(p.0, subject)
    }

    /// How many quads match a pattern of ids, from the block index of the quad permutations
    /// rather than by reading the quads (two blocks are read, whatever the count). Exact, except
    /// with [`GraphSelector::AnyNamed`] and a bound term, where default-graph matches are also
    /// counted once there are more than a few hundred. For planning.
    pub fn estimate_ids(
        &self,
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
    ) -> usize {
        // A term the view's rows hide everywhere matches nothing (#204): join orders start
        // there, as they would in a store without it.
        if let Some(rows) = &self.rows
            && rows.hides_all(s.map(|t| t.0), p.map(|t| t.0), o.map(|t| t.0))
        {
            return 0;
        }
        if let Some(p) = p.filter(|p| p.kind() == Kind::Column) {
            return table::estimate(&self.tables, p, s.is_some());
        }
        self.quads.estimate(Pattern::of_ids(s, p, o, graph))
    }

    /// How many quads match a pattern, without reading them (see [`Snapshot::estimate_ids`]);
    /// `graph_name: None` is every graph, the default included.
    pub fn estimate_len(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
        graph_name: Option<GraphNameRef<'_>>,
    ) -> usize {
        let lookup = |t: Option<TermRef<'_>>| match t {
            None => Some(None),
            Some(t) => self.term_id(t).map(Some),
        };
        let graph = match graph_name {
            None => Some(GraphSelector::All),
            Some(GraphNameRef::DefaultGraph) => Some(GraphSelector::Default),
            Some(GraphNameRef::NamedNode(n)) => self.term_id(n.into()).map(GraphSelector::Graph),
            Some(GraphNameRef::BlankNode(b)) => self.term_id(b.into()).map(GraphSelector::Graph),
        };
        match (
            lookup(subject.map(Into::into)),
            lookup(predicate.map(Into::into)),
            lookup(object),
            graph,
        ) {
            (Some(s), Some(p), Some(o), Some(g)) => self.estimate_ids(s, p, o, g),
            _ => 0,
        }
    }

    /// Quads matching a pattern; `graph_name: None` is every graph, the default included.
    pub fn quads_for_pattern(
        &self,
        subject: Option<NamedOrBlankNodeRef<'_>>,
        predicate: Option<NamedNodeRef<'_>>,
        object: Option<TermRef<'_>>,
        graph_name: Option<GraphNameRef<'_>>,
    ) -> impl Iterator<Item = Quad> + use<> {
        let lookup = |t: Option<TermRef<'_>>| match t {
            None => Some(None),
            Some(t) => self.term_id(t).map(Some),
        };
        let graph = match graph_name {
            None => Some(GraphSelector::All),
            Some(GraphNameRef::DefaultGraph) => Some(GraphSelector::Default),
            Some(GraphNameRef::NamedNode(n)) => self.term_id(n.into()).map(GraphSelector::Graph),
            Some(GraphNameRef::BlankNode(b)) => self.term_id(b.into()).map(GraphSelector::Graph),
        };
        let ids = match (
            lookup(subject.map(Into::into)),
            lookup(predicate.map(Into::into)),
            lookup(object),
            graph,
        ) {
            (Some(s), Some(p), Some(o), Some(g)) => Some(self.quad_ids_for_pattern(s, p, o, g)),
            _ => None,
        };
        let snapshot = self.clone();
        ids.into_iter()
            .flatten()
            .filter_map(move |q| snapshot.quad(q).ok())
    }

    fn quad(&self, q: [TermId; 4]) -> Result<Quad, StoreError> {
        let subject = match self.term(q[0])? {
            Term::NamedNode(n) => NamedOrBlankNode::from(n),
            Term::BlankNode(b) => b.into(),
            t => return Err(StoreError::Corrupt(format!("literal subject {t}"))),
        };
        let Term::NamedNode(predicate) = self.term(q[1])? else {
            return Err(StoreError::Corrupt("predicate is not an IRI".into()));
        };
        let graph_name = match q[3] {
            TermId::DEFAULT_GRAPH => GraphName::DefaultGraph,
            g => match self.term(g)? {
                Term::NamedNode(n) => n.into(),
                Term::BlankNode(b) => b.into(),
                t => return Err(StoreError::Corrupt(format!("literal graph name {t}"))),
            },
        };
        Ok(Quad::new(subject, predicate, self.term(q[2])?, graph_name))
    }

    /// The id of `term` in this view: its stored id, or one made up for this view (which
    /// [`Snapshot::term`] gives back), as the evaluator's terms get.
    pub fn id_of(&self, term: Term) -> TermId {
        self.internal_id(term)
    }

    /// The first half of [`Snapshot::id_of`] for each of `terms`, which the query threads
    /// take side by side: inline and stored ids, and the keys of the others. The ids are then
    /// [`Snapshot::finish_ids`] (#11).
    pub fn prepare_ids(&self, terms: impl IntoIterator<Item = Term>) -> PreparedIds {
        let mut out = PreparedIds::default();
        let dict = self.data.dict.read_unpoisoned();
        KEY.with_borrow_mut(|key| {
            for term in terms {
                if !self.tables.is_empty()
                    && let Term::NamedNode(n) = &term
                    && let Some(id) = table::column(&self.tables, n.as_str())
                {
                    out.ids.push(Prepared::Id(id));
                    continue;
                }
                let kind = match dict::encode(term.as_ref(), key) {
                    Encoded::Inline(id) => {
                        out.ids.push(Prepared::Id(id));
                        continue;
                    }
                    Encoded::Key(kind) => kind,
                };
                out.keys.extend_from_slice(key);
                out.ids.push(Prepared::Key {
                    end: out.keys.len(),
                    stored: dict
                        .get(key)
                        .filter(|&o| self.holds(o))
                        .map(|o| TermId::new(kind, u64::from(o))),
                });
            }
        });
        out
    }

    /// The ids of [`Snapshot::prepare_ids`]: a term made up for this view keeps its id (as
    /// in `internal_id`), one the dictionary holds is its stored id, any other is made up.
    pub fn finish_ids(&self, prepared: PreparedIds) -> Vec<TermId> {
        let mut ephemeral = self.ephemeral.write_unpoisoned();
        let mut start = 0;
        prepared
            .ids
            .into_iter()
            .map(|p| match p {
                Prepared::Id(id) => id,
                Prepared::Key { end, stored } => {
                    let key = &prepared.keys[start..end];
                    start = end;
                    match (ephemeral.get(key), stored) {
                        (Some(i), _) => TermId::new(Kind::Ephemeral, i),
                        (None, Some(id)) => id,
                        (None, None) => TermId::new(Kind::Ephemeral, ephemeral.get_or_insert(key)),
                    }
                }
            })
            .collect()
    }

    /// This view for a query that `stop` cancels, for the parts of it that only have the view.
    pub fn with_stop(mut self, stop: Option<CancellationToken>) -> Self {
        self.stop = stop;
        self
    }

    /// See [`Snapshot::with_stop`].
    pub fn stop(&self) -> Option<&CancellationToken> {
        self.stop.as_ref()
    }

    /// The bytes of the long texts (from [`LONG_KEY`]) this view holds that no triple has: what
    /// queries of it computed.
    pub fn long_text_bytes(&self) -> usize {
        self.ephemeral.read_unpoisoned().long
    }

    /// Whether the dictionary key `o` is a term this view stores: one a writer added after
    /// the view was taken is made up for it instead, whichever thread asks first.
    fn holds(&self, o: u32) -> bool {
        self.stored.is_none_or(|n| o as usize <= n)
    }

    /// The id of `term`: its stored id, or one made up for this view.
    fn internal_id(&self, term: Term) -> TermId {
        if !self.tables.is_empty()
            && let Term::NamedNode(n) = &term
            && let Some(id) = table::column(&self.tables, n.as_str())
        {
            return id;
        }
        KEY.with_borrow_mut(|key| {
            let kind = match dict::encode(term.as_ref(), key) {
                Encoded::Inline(id) => return id,
                Encoded::Key(kind) => kind,
            };
            // A term made up for this view keeps its id even once the dictionary has it: an
            // update writes the quads of its first rows (#382), or another writer commits,
            // while this view is still evaluating, and one term must have one id in it.
            if let Some(i) = self.ephemeral.read_unpoisoned().get(key) {
                return TermId::new(Kind::Ephemeral, i);
            }
            if let Some(o) = self
                .data
                .dict
                .read_unpoisoned()
                .get(key)
                .filter(|&o| self.holds(o))
            {
                return TermId::new(kind, u64::from(o));
            }
            let i = self.ephemeral.write_unpoisoned().get_or_insert(key);
            TermId::new(Kind::Ephemeral, i)
        })
    }

    /// Whether `graph` is [`STORED_DEFAULT_GRAPH`], the name of the stored default graph in a
    /// query (#706): `GRAPH`, `FROM` and `FROM NAMED` read it as the stored default graph, as
    /// Jena does, whatever the query's default graph is.
    fn is_stored_default(&self, graph: TermId) -> bool {
        matches!(graph.kind(), Kind::Iri | Kind::Ephemeral)
            && graph
                == *self.stored_default.get_or_init(|| {
                    self.internal_id(
                        oxigraph::model::NamedNode::new_unchecked(STORED_DEFAULT_GRAPH).into(),
                    )
                })
    }
}

/// What [`Snapshot::count_triples`] counts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TripleCount {
    /// The solutions of `?s ?p ?o`.
    Rows,
    /// The distinct values of a position: 0 subject, 1 predicate, 2 object.
    Distinct(usize),
}

/// Which graphs a pattern matches.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum GraphSelector {
    Default,
    Graph(TermId),
    AnyNamed,
    All,
}

impl Pattern {
    fn of_ids(
        s: Option<TermId>,
        p: Option<TermId>,
        o: Option<TermId>,
        graph: GraphSelector,
    ) -> Self {
        Self {
            s: s.map(|t| t.0),
            p: p.map(|t| t.0),
            o: o.map(|t| t.0),
            g: match graph {
                GraphSelector::Default => Some(0),
                GraphSelector::Graph(g) => Some(g.0),
                GraphSelector::AnyNamed | GraphSelector::All => None,
            },
            all_graphs: graph == GraphSelector::All,
        }
    }

    fn named(s: Option<u64>, p: Option<u64>, o: Option<u64>, g: Option<u64>) -> Self {
        Self {
            s,
            p,
            o,
            g,
            all_graphs: false,
        }
    }
}

impl<'a> QueryableDataset<'a> for Snapshot {
    type InternalTerm = TermId;
    type Error = StoreError;

    fn internal_quads_for_pattern(
        &self,
        subject: Option<&TermId>,
        predicate: Option<&TermId>,
        object: Option<&TermId>,
        graph_name: Option<Option<&TermId>>,
    ) -> impl Iterator<Item = Result<InternalQuad<TermId>, StoreError>> + use<'a> {
        // A column of a result table: its rows, in the default graph. The rewrites put them
        // only in the query's own groups, never in `GRAPH`, so a named graph asked for is the
        // one graph of a dataset's default graph (a caller who may read one graph, #203).
        if let Some(p) = predicate.filter(|p| p.kind() == Kind::Column) {
            let made = |terms: &[Term]| self.finish_ids(self.prepare_ids(terms.iter().cloned()));
            let rows = table::quads(&self.tables, *p, subject.copied(), object.copied(), &made);
            let p = *p;
            return Either::Left(Either::Left(rows.into_iter().map(move |(s, o)| {
                Ok(InternalQuad {
                    subject: s,
                    predicate: p,
                    object: o,
                    graph_name: None,
                })
            })));
        }
        // The stored default graph by its name (#706): its quads, named so.
        if let Some(Some(g)) = graph_name
            && self.is_stored_default(*g)
        {
            let g = *g;
            let unknown = [subject, predicate, object]
                .into_iter()
                .flatten()
                .any(|t| t.kind() == Kind::Ephemeral);
            let scan = (!unknown).then(|| {
                self.quad_ids_for_pattern(
                    subject.copied(),
                    predicate.copied(),
                    object.copied(),
                    GraphSelector::Default,
                )
            });
            return Either::Left(Either::Right(Either::Right(
                scan.into_iter().flatten().map(move |q| {
                    Ok(InternalQuad {
                        subject: q[0],
                        predicate: q[1],
                        object: q[2],
                        graph_name: Some(g),
                    })
                }),
            )));
        }
        // A term the store doesn't have matches nothing.
        let unknown = [subject, predicate, object, graph_name.flatten()]
            .into_iter()
            .flatten()
            .any(|t| t.kind() == Kind::Ephemeral);
        let graph = match graph_name {
            None if self.all_graphs => GraphSelector::All,
            None => GraphSelector::AnyNamed,
            Some(None) if !matches!(self.merged_default, MergedDefault::Plain) => {
                return Either::Left(Either::Right(Either::Left(self.merged_quads(
                    subject.copied(),
                    predicate.copied(),
                    object.copied(),
                    unknown,
                ))));
            }
            Some(None) => GraphSelector::Default,
            Some(Some(g)) => GraphSelector::Graph(*g),
        };
        let scan = (!unknown).then(|| {
            self.quad_ids_for_pattern(subject.copied(), predicate.copied(), object.copied(), graph)
        });
        Either::Right(scan.into_iter().flatten().map(|q| {
            Ok(InternalQuad {
                subject: q[0],
                predicate: q[1],
                object: q[2],
                graph_name: (q[3] != TermId::DEFAULT_GRAPH).then_some(q[3]),
            })
        }))
    }

    fn internal_named_graphs(&self) -> impl Iterator<Item = Result<TermId, StoreError>> + use<'a> {
        let mut graphs = self.quads.graph_ids();
        // Under a row filter (#202), a graph whose every quad is hidden is not shown.
        if let Some(rows) = &self.rows {
            graphs.retain(|g| {
                self.quads
                    .scan(Pattern::named(None, None, None, Some(*g)))
                    .with_rows(Some(rows))
                    .next()
                    .is_some()
            });
        }
        graphs.into_iter().map(|g| Ok(TermId(g)))
    }

    fn contains_internal_graph_name(&self, graph_name: &TermId) -> Result<bool, StoreError> {
        if self.is_stored_default(*graph_name) {
            return Ok(self
                .quad_ids_for_pattern(None, None, None, GraphSelector::Default)
                .next()
                .is_some());
        }
        if graph_name.kind() == Kind::Ephemeral {
            return Ok(false);
        }
        Ok(self
            .quads
            .scan(Pattern::named(None, None, None, Some(graph_name.0)))
            .with_rows(self.rows.as_ref())
            .next()
            .is_some())
    }

    fn internalize_term(&self, term: Term) -> Result<TermId, StoreError> {
        Ok(self.internal_id(term))
    }

    fn externalize_term(&self, term: TermId) -> Result<Term, StoreError> {
        self.term(term)
    }

    /// An integer, a boolean, a string or an IRI in the id is written canonically: its value.
    fn externalize_written_term(&self, term: TermId) -> Result<ExpressionTerm, StoreError> {
        match term.kind() {
            Kind::Integer | Kind::Boolean | Kind::String | Kind::LangString | Kind::Iri => {
                self.externalize_expression_term(term)
            }
            _ => Ok(match self.externalize_term(term)? {
                Term::Literal(literal) => ExpressionTerm::from_literal_as_written(literal),
                term => term.into(),
            }),
        }
    }

    fn externalize_expression_term(&self, term: TermId) -> Result<ExpressionTerm, StoreError> {
        match term.kind() {
            Kind::Integer => Ok(ExpressionTerm::IntegerLiteral(term.as_integer().into())),
            Kind::Boolean => Ok(ExpressionTerm::BooleanLiteral((term.payload() != 0).into())),
            Kind::Double | Kind::Decimal => Ok(match term.numeric() {
                Some(Numeric::Double(d)) => ExpressionTerm::DoubleLiteral(d.into()),
                Some(Numeric::Decimal { digits, scale }) => {
                    match oxsdatatypes::Decimal::new(digits, u32::from(scale)) {
                        Ok(d) => ExpressionTerm::DecimalLiteral(d),
                        Err(_) => self.term(term)?.into(),
                    }
                }
                None => self.term(term)?.into(),
            }),
            _ => Ok(self.term(term)?.into()),
        }
    }

    fn internalize_expression_term(&self, term: ExpressionTerm) -> Result<TermId, StoreError> {
        match &term {
            ExpressionTerm::BooleanLiteral(b) => return Ok(TermId::boolean(bool::from(*b))),
            ExpressionTerm::IntegerLiteral(i) => {
                if let Some(id) = TermId::integer(i64::from(*i)) {
                    return Ok(id);
                }
            }
            _ => {}
        }
        self.internalize_term(term.into())
    }

    fn internal_term_effective_boolean_value(
        &self,
        term: TermId,
    ) -> Result<Option<bool>, StoreError> {
        match term.kind() {
            Kind::Boolean => Ok(Some(term.payload() != 0)),
            Kind::Integer => Ok(Some(term.as_integer() != 0)),
            Kind::Double | Kind::Decimal => Ok(Some(match term.numeric() {
                Some(Numeric::Double(d)) => !(d == 0.0 || d.is_nan()),
                Some(Numeric::Decimal { digits, .. }) => digits != 0,
                None => false,
            })),
            Kind::DateTime => Ok(None),
            Kind::String => Ok(Some(match self.term(term)? {
                Term::Literal(l) => !l.value().is_empty(),
                _ => true,
            })),
            // By its length, as a plain string (#2074).
            Kind::LangString => Ok(match self.term(term)? {
                Term::Literal(l) => Some(!l.value().is_empty()),
                _ => None,
            }),
            Kind::Typed | Kind::Ephemeral => Ok(match self.externalize_expression_term(term)? {
                ExpressionTerm::StringLiteral(s) => Some(!s.is_empty()),
                ExpressionTerm::LangStringLiteral { value, .. }
                | ExpressionTerm::DirLangStringLiteral { value, .. } => Some(!value.is_empty()),
                ExpressionTerm::BigIntegerLiteral(_) => Some(true),
                ExpressionTerm::BooleanLiteral(b) => Some(b.into()),
                ExpressionTerm::IntegerLiteral(i) => Some(i != 0.into()),
                ExpressionTerm::DecimalLiteral(d) => Some(d != 0.into()),
                ExpressionTerm::FloatLiteral(f) => Some(!(f == 0f32.into() || f.is_nan())),
                ExpressionTerm::DoubleLiteral(d) => Some(!(d == 0f64.into() || d.is_nan())),
                _ => None,
            }),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write that a full disk refused is not there after a restart, whole or in part, and the
    /// next one is as if it had never been.
    #[test]
    fn a_refused_write_is_not_there_after_a_restart() {
        let quads = |from: usize, n: usize| -> Vec<Quad> {
            (from..from + n)
                .map(|i| {
                    Quad::new(
                        NamedNode::new_unchecked(format!("http://e/s{i}")),
                        NamedNode::new_unchecked("http://e/p"),
                        NamedNode::new_unchecked(format!("http://e/o{i}")),
                        GraphName::DefaultGraph,
                    )
                })
                .collect()
        };
        let insert = |store: &Store, quads: &[Quad]| {
            store.transaction(|t| {
                for q in quads {
                    t.insert(q.as_ref());
                }
                Ok::<_, StoreError>(())
            })
        };
        let full = |r: Result<(), StoreError>| matches!(r, Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::StorageFull);
        let dir = tripletrail_testdir::tempdir("refused-write");
        let held = |expected: usize| {
            let store = Store::open(&dir).unwrap();
            assert_eq!(store.len(), expected);
            assert_eq!(store.iter().count(), expected);
            store
        };
        let store = Store::open(&dir).unwrap();
        insert(&store, &quads(0, 10)).unwrap();
        // The log has room for some lines of the write, and for part of one.
        for room in [0, 30, 1_000] {
            persist::LOG_ROOM.set(Some(room));
            assert!(full(insert(&store, &quads(100, 50))), "{room}");
            persist::LOG_ROOM.set(None);
            assert_eq!(store.len(), 10, "{room}");
        }
        // There is space again: writes go on without a restart.
        insert(&store, &quads(10, 1)).unwrap();
        // A bulk load is refused before its checkpoint, and is in no later one.
        persist::LOG_ROOM.set(Some(0));
        assert!(full(store.bulk_load_quads(quads(1_000, SMALL_LOAD + 1))));
        persist::LOG_ROOM.set(None);
        assert_eq!(store.len(), 11);
        store.rewrite_checkpoint().unwrap();
        insert(&store, &quads(11, 1)).unwrap();
        drop(store);
        let store = held(12);

        // A sync that fails: the store takes no more writes, and forgets that one.
        persist::FAIL_SYNC.set(true);
        assert!(full(insert(&store, &quads(200, 5))));
        assert!(full(insert(&store, &quads(300, 5))));
        assert!(
            store.rewrite_checkpoint().is_err(),
            "a checkpoint would keep it"
        );
        drop(store);
        held(12);
    }

    /// #1145: a store that begins to refuse its own writes while one is still being synced counts
    /// that one in its log's position, where a follower goes on from; and says so when it cannot.
    #[test]
    fn refusing_own_writes_waits_for_the_sync_of_the_last_one() {
        use std::sync::mpsc;
        let dir = tripletrail_testdir::tempdir("refuse-own-writes");
        let store = Store::open(&dir).unwrap();
        let n = |s: &str| NamedNode::new_unchecked(format!("http://e/{s}"));
        let quad = |s: &str| Quad::new(n(s), n("p"), n("o"), GraphName::DefaultGraph);
        store.insert(&quad("a")).unwrap();
        let before = store.log_position().unwrap().length;

        let (started, syncing) = mpsc::channel();
        let (let_go, held) = mpsc::channel();
        let (answer, position) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                persist::HOLD_SYNC.set(Some((started, held)));
                store.insert(&quad("b")).unwrap();
            });
            syncing.recv().unwrap();
            assert_eq!(store.len(), 2, "readers see it before it is on disk");
            assert_eq!(store.log_position().unwrap().length, before);
            scope.spawn(|| {
                store.refuse_own_writes(true).unwrap();
                answer.send(store.log_position().unwrap().length).unwrap();
            });
            let early = position.recv_timeout(std::time::Duration::from_millis(200));
            let_go.send(()).unwrap();
            assert!(
                early.is_err(),
                "the position {early:?} lacks the last write"
            );
            assert!(position.recv().unwrap() > before);
        });
        assert!(matches!(
            store.insert(&quad("c")),
            Err(StoreError::ReadOnly)
        ));

        // A write that is not on disk, though readers see it.
        store.refuse_own_writes(false).unwrap();
        persist::FAIL_SYNC.set(true);
        store.insert(&quad("d")).unwrap_err();
        store.refuse_own_writes(true).unwrap_err();
    }

    /// #1563: a large commit folds its list of changes in place. What it returns is still
    /// what the log says, and a store opened from that log holds the same quads.
    #[test]
    fn a_large_fold_returns_the_changes_that_the_log_holds() {
        let dir = tripletrail_testdir::tempdir("fold-in-place");
        let store = Store::open(&dir).unwrap();
        let n = |s: String| NamedNode::new_unchecked(s);
        let quad = |i: usize, g: &str| {
            Quad::new(
                n(format!("http://e/s{}", i % 9_973)),
                n(format!("http://e/p{}", i % 7)),
                n(format!("http://e/o{i}")),
                n(format!("http://e/{g}")),
            )
        };
        store
            .bulk_load_quads((0..COMPACT_AT).map(|i| quad(i, "a")))
            .unwrap();
        // A delta of an earlier commit, which is not among the changes of the large one.
        store
            .transaction(|t| {
                t.remove(quad(1, "a").as_ref());
                t.insert(quad(1, "b").as_ref());
                Ok::<_, StoreError>(())
            })
            .unwrap();
        index::sequential_fold_from_in_tests(Some(1000));
        let ((), changes) = store
            .transaction_with_changes(|t| {
                for i in 2..COMPACT_AT {
                    t.remove(quad(i, "a").as_ref());
                    t.insert(quad(i, "b").as_ref());
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
        index::sequential_fold_from_in_tests(None);
        let set = |changes: &mut dyn Iterator<Item = (bool, Quad)>| -> std::collections::HashSet<(bool, Quad)> {
            changes.collect()
        };
        let returned = set(&mut changes.iter());
        assert_eq!(returned.len(), 2 * (COMPACT_AT - 2));
        let logged = {
            let writer = store.inner.writer.lock_unpoisoned();
            let path = persist::wal_path(&dir, writer.as_ref().unwrap().generation());
            let (log, _, transactions) = persist::read_log(&path).unwrap();
            assert_eq!(transactions, 2);
            // The first transaction's two changes come first.
            set(&mut log.into_iter().skip(2))
        };
        assert!(returned == logged, "the log and the changes differ");
        let quads = |store: &Store| -> std::collections::HashSet<Quad> { store.iter().collect() };
        let want: std::collections::HashSet<Quad> = std::iter::once(quad(0, "a"))
            .chain((1..COMPACT_AT).map(|i| quad(i, "b")))
            .collect();
        assert!(quads(&store) == want);
        drop(store);
        assert!(quads(&Store::open(&dir).unwrap()) == want);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// #1576: a store killed while a merge in the background is folding in quads that were
    /// deleted meanwhile opens with the right quads, and so does one closed after the merge.
    #[test]
    fn a_store_killed_during_a_merge_and_a_delete_reopens() {
        let quad = |i: usize, graph: &str| {
            Quad::new(
                NamedNode::new_unchecked(format!("urn:s{}", i / 4)),
                NamedNode::new_unchecked(format!("urn:p{}", i % 4)),
                oxigraph::model::Literal::from(i as i64),
                NamedNode::new_unchecked(graph),
            )
        };
        let dir = tripletrail_testdir::tempdir("killed-merge");
        let copy = tripletrail_testdir::tempdir("killed-merge-copy");
        let store = Store::open(dir.path()).unwrap();
        let model = Store::new();
        for s in [&store, &model] {
            s.bulk_load_quads((0..40_000).map(|i| quad(i, "urn:base")))
                .unwrap();
        }
        // The test merges by itself, at the moments it chooses.
        store.set_background_merges(false);
        let write = |from: usize, present: bool| {
            for s in [&store, &model] {
                s.transaction(|t| {
                    for i in from..from + 500 {
                        let q = quad(i, "urn:graph");
                        if present {
                            t.insert(&q);
                        } else {
                            t.remove(&q);
                        }
                    }
                    Ok::<_, StoreError>(())
                })
                .unwrap();
            }
        };
        let quads = |s: &Store| {
            let mut quads: Vec<String> = s.iter().map(|q| q.to_string()).collect();
            quads.sort_unstable();
            quads
        };
        for from in (0..2_000).step_by(500) {
            write(from, true);
            store.checkpoint().unwrap();
        }
        let data = store.inner.d();
        let mut merge = data.quads.write_unpoisoned().start_merge();
        merge.spill = data.quads.read_unpoisoned().spill.clone();
        assert!(!merge.perms[0].runs.is_empty());
        write(0, false);
        store.checkpoint().unwrap();
        // This one is in the log only.
        write(500, false);
        persist::copy_store_dir(dir.path(), copy.path()).unwrap();
        let killed = Store::open(copy.path()).unwrap();
        assert_eq!(quads(&killed), quads(&model));
        drop(killed);
        let merged = merge
            .merge_runs(&std::sync::atomic::AtomicBool::new(false))
            .unwrap();
        drop(merge);
        data.quads.write_unpoisoned().finish_merge(merged);
        assert_eq!(quads(&store), quads(&model));
        write(1_000, false);
        store.checkpoint().unwrap();
        drop(data);
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(quads(&store), quads(&model));
    }

    /// DR 0020: a commit past the write grant of the thread is refused whole, whichever path
    /// wrote it; other stores and other threads are not limited by it.
    #[test]
    fn a_commit_past_the_write_grant_is_refused_whole() {
        let store = Store::new();
        let n = |s: &str| NamedNode::new_unchecked(s);
        let quad = |s: &str, g: &str| Quad::new(n(s), n("urn:p"), n("urn:o"), n(g));
        let wip = quad("urn:w", "urn:wip");
        let log = quad("urn:l", "urn:log");
        store
            .transaction(|t| {
                t.insert(wip.as_ref());
                t.insert(log.as_ref());
                Ok::<_, StoreError>(())
            })
            .unwrap();
        let other = Store::new();
        let set = |names: &[&str]| grant::GraphSet {
            default_graph: false,
            named: names.iter().map(|g| n(g)).collect(),
        };
        // Writes <urn:wip>, adds to <urn:log> too, and to a graph not made yet.
        grant::set(grant::WriteGrant {
            store: store.store_id(),
            insert: Some(set(&["urn:wip", "urn:log", "urn:new"])),
            remove: Some(set(&["urn:wip"])),
            strict: true,
        });
        let write = |inserts: &[&Quad], removes: &[&Quad]| {
            store.transaction(|t| {
                for q in inserts {
                    t.insert(q.as_ref());
                }
                for q in removes {
                    t.remove(q.as_ref());
                }
                Ok::<_, StoreError>(())
            })
        };
        let added = quad("urn:a", "urn:log");
        let fresh = quad("urn:f", "urn:new");
        assert!(write(&[&added, &fresh], &[&wip]).is_ok());
        assert!(store.contains(&added) && store.contains(&fresh) && !store.contains(&wip));
        // A removal from <urn:log>, with an allowed insert beside it: nothing is written.
        let more = quad("urn:m", "urn:log");
        let err = write(&[&more], &[&log]).unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
        assert!(err.to_string().contains("urn:log"), "{err}");
        assert!(store.contains(&log) && !store.contains(&more));
        // An insert into a graph outside, or into the default graph.
        let outside = quad("urn:x", "urn:other");
        assert!(matches!(
            write(&[&outside], &[]),
            Err(StoreError::Forbidden(_))
        ));
        let default = Quad::new(n("urn:x"), n("urn:p"), n("urn:o"), GraphName::DefaultGraph);
        let err = write(&[&default], &[]).unwrap_err();
        assert!(err.to_string().contains("the default graph"), "{err}");
        assert!(!store.contains(&outside) && !store.contains(&default));
        // A bulk load is refused whole.
        assert!(matches!(
            store.bulk_load_quads([added.clone()]),
            Err(StoreError::Forbidden(_))
        ));
        // Another store, and another thread, are not limited.
        other
            .transaction(|t| {
                t.insert(outside.as_ref());
                Ok::<_, StoreError>(())
            })
            .unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                assert!(
                    store
                        .transaction(|t| {
                            t.insert(outside.as_ref());
                            Ok::<_, StoreError>(())
                        })
                        .is_ok()
                );
            });
        });
        // Once cleared, the next request writes as it may.
        grant::clear();
        assert!(write(&[&default], &[&log]).is_ok());
        assert!(store.contains(&default) && !store.contains(&log));
    }

    /// A reader like a pipe: at most 64 KB per read.
    struct Piped<'a> {
        text: &'a [u8],
        reads: usize,
    }

    impl std::io::Read for Piped<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            let n = buf.len().min(64 << 10).min(self.text.len());
            buf[..n].copy_from_slice(&self.text[..n]);
            self.text = &self.text[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_block_fills_from_a_pipe_in_few_reads() {
        let text: Vec<u8> = (0..10 << 20).map(|i| (i % 251) as u8).collect();
        let mut pipe = Piped {
            text: &text,
            reads: 0,
        };
        let (mut block, mut filled) = (Vec::new(), 0);
        super::fill_block(&mut pipe, &mut block, &mut filled, 4 << 20).unwrap();
        assert_eq!(&block[..filled], &text[..4 << 20]);
        // One read per 64 KB, and no more room than the block.
        assert_eq!(pipe.reads, 64);
        assert_eq!(block.len(), 4 << 20);
        // The rest, then the end of the input.
        block.copy_within(1 << 20..filled, 0);
        filled -= 1 << 20;
        super::fill_block(&mut pipe, &mut block, &mut filled, 16 << 20).unwrap();
        assert_eq!(&block[..filled], &text[1 << 20..]);
        assert!(pipe.reads <= 64 + 96 + 2, "{} reads", pipe.reads);
        // A small input makes a small block.
        let mut pipe = Piped {
            text: b"<a> <b> <c> .\n",
            reads: 0,
        };
        let (mut block, mut filled) = (Vec::new(), 0);
        super::fill_block(&mut pipe, &mut block, &mut filled, 64 << 20).unwrap();
        assert_eq!((filled, block.len()), (14, 64 << 10));
    }

    /// A subject, predicate or object the rows hide everywhere matches nothing in a view,
    /// and its estimates and compiled patterns say so, so join orders start there (#204).
    /// One hidden only on some subjects keeps its estimate and its other quads.
    #[test]
    fn terms_hidden_everywhere_match_nothing_and_are_estimated_so() {
        use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern, Variable};
        let store = Store::new();
        let mut nt = String::new();
        for i in 0..200 {
            nt += &format!(
                "<http://e/s{i}> <http://e/p> <http://e/o{}> .\n<http://e/s{i}> <http://e/q> \"{i}\" .\n",
                i % 3
            );
        }
        store.bulk_load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
        // Some quads in the delta too.
        store
            .insert(QuadRef::new(
                NamedNodeRef::new_unchecked("http://e/s0"),
                NamedNodeRef::new_unchecked("http://e/p"),
                NamedNodeRef::new_unchecked("http://e/o0"),
                GraphNameRef::DefaultGraph,
            ))
            .unwrap();
        store
            .insert(QuadRef::new(
                NamedNodeRef::new_unchecked("http://e/s1"),
                NamedNodeRef::new_unchecked("http://e/q"),
                NamedNodeRef::new_unchecked("http://e/o1"),
                GraphNameRef::DefaultGraph,
            ))
            .unwrap();
        let plain = store.snapshot();
        let id = |iri: &str| {
            plain
                .term_id(NamedNodeRef::new_unchecked(iri).into())
                .unwrap()
        };
        let (p, q, s5, o1) = (
            id("http://e/p"),
            id("http://e/q"),
            id("http://e/s5"),
            id("http://e/o1"),
        );
        let mut rows = RowFilter::new();
        rows.hide_predicate(p);
        rows.hide_resource(s5, false);
        rows.hide_resource(o1, true);
        rows.hide_predicate_on(id("http://e/s7"), q);
        let view = plain.clone().with_rows(Some(Arc::new(rows)));
        let pattern = |s: Option<&str>, p: Option<&str>, o: Option<&str>| {
            let term = |t: Option<&str>, v: &str| match t {
                Some(iri) => TermPattern::NamedNode(NamedNode::new_unchecked(iri)),
                None => TermPattern::Variable(Variable::new_unchecked(v)),
            };
            TriplePattern {
                subject: term(s, "s"),
                predicate: match p {
                    Some(iri) => NamedNodePattern::NamedNode(NamedNode::new_unchecked(iri)),
                    None => NamedNodePattern::Variable(Variable::new_unchecked("p")),
                },
                object: term(o, "o"),
            }
        };
        let all = GraphSelector::All;
        for (s, p_, o, ids) in [
            (None, Some("http://e/p"), None, (None, Some(p), None)),
            (Some("http://e/s5"), None, None, (Some(s5), None, None)),
            (None, None, Some("http://e/o1"), (None, None, Some(o1))),
        ] {
            assert!(plain.estimate_ids(ids.0, ids.1, ids.2, all) > 0);
            assert_eq!(view.estimate_ids(ids.0, ids.1, ids.2, all), 0, "{ids:?}");
            assert_eq!(
                view.quad_ids_for_pattern(ids.0, ids.1, ids.2, all).count(),
                0
            );
            let one = [pattern(s, p_, o)];
            assert!(!plain.compile_bgp(&one, &[]).unwrap().empty);
            assert!(view.compile_bgp(&one, &[]).unwrap().empty, "{ids:?}");
        }
        // Hidden on one subject only: estimated and read as before, less that subject.
        let q_all = plain.estimate_ids(None, Some(q), None, all);
        assert_eq!(view.estimate_ids(None, Some(q), None, all), q_all);
        assert!(
            !view
                .compile_bgp(&[pattern(None, Some("http://e/q"), None)], &[])
                .unwrap()
                .empty
        );
        // Less s7's own, s5's (hidden as a resource) and the one with object o1.
        assert_eq!(
            view.quad_ids_for_pattern(None, Some(q), None, all).count(),
            plain.quad_ids_for_pattern(None, Some(q), None, all).count() - 3
        );
    }

    /// A triple whose first copy is in a graph the filter hides is read, once, in the next graph
    /// that holds it, and what a filter that hides a graph counts is what it shows.
    #[test]
    fn the_union_without_a_hidden_graph_keeps_the_other_copies() {
        let store = Store::new();
        let nq = "<http://e/s> <http://e/p> <http://e/o> <http://e/first> .\n\
                  <http://e/s> <http://e/p> <http://e/o> <http://e/second> .\n\
                  <http://e/s> <http://e/p> <http://e/o> <http://e/third> .\n\
                  <http://e/s> <http://e/p> <http://e/hidden> <http://e/first> .\n\
                  <http://e/s> <http://e/p> <http://e/own> <http://e/third> .\n";
        store.bulk_load(RdfFormat::NQuads, nq.as_bytes()).unwrap();
        let base = store.snapshot();
        let first = base
            .term_id(NamedNodeRef::new_unchecked("http://e/first").into())
            .unwrap();
        let mut rows = RowFilter::new();
        rows.hide_graph(first);
        let copies = base
            .union_copies_without(rows.hidden_graphs(), true, &|| false)
            .unwrap()
            .unwrap();
        let view = base.clone().with_rows(Some(Arc::new(copies.merged(&rows))));
        assert_eq!(view.len(), 2, "the triple once, and the third graph's own");
        assert_eq!(view.graph_ids().len(), 3, "the store's");
        let one = base.with_rows(Some(Arc::new(rows)));
        assert_eq!(one.len(), 3);
        assert_eq!(
            one.predicate_rows(),
            None,
            "not the store's less the hidden"
        );
    }

    #[test]
    fn subjects_with_prefix_finds_ranked_and_new_iris() {
        let store = Store::new();
        let nt = "<http://e/v> <http://e/p> \"1\" .\n<http://e/v#a> <http://e/p> \"2\" .\n\
                  <http://e/x> <http://e/p> <http://e/v#object-only> .\n";
        store.bulk_load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
        let names = |store: &Store| -> Vec<String> {
            let mut v: Vec<String> = store
                .snapshot()
                .subjects_with_prefix("http://e/v#", 10)
                .into_iter()
                .map(|n| n.into_string())
                .collect();
            v.sort();
            v
        };
        assert_eq!(names(&store), ["http://e/v#a"]);
        // Added after the ranks were built: found among the unranked terms.
        store
            .bulk_load(
                RdfFormat::NTriples,
                "<http://e/v#b> <http://e/p> \"3\" .\n".as_bytes(),
            )
            .unwrap();
        assert_eq!(names(&store), ["http://e/v#a", "http://e/v#b"]);
    }

    /// The distinct blank nodes of the store.
    fn blank_nodes(store: &Store) -> std::collections::BTreeSet<String> {
        store
            .snapshot()
            .quads_for_pattern(None, None, None, None)
            .flat_map(|q| [Term::from(q.subject), q.object])
            .filter_map(|t| match t {
                Term::BlankNode(b) => Some(b.into_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn each_load_has_its_own_blank_nodes() {
        // #840: N-Triples long enough to be read in many blocks (100 bytes in tests), each
        // parsed in parts, with `_:shared` in the first line and the last: one node per load.
        let mut nt = String::from("_:shared <http://e/p> \"first\" .\n");
        for i in 0..300 {
            nt += &format!("<http://e/s{i}> <http://e/p> _:n{} .\n", i % 7);
        }
        nt += "<http://e/last> <http://e/p> _:shared .\n";
        for format in [RdfFormat::NTriples, RdfFormat::Turtle] {
            let store = Store::new();
            let load = |blank_nodes| {
                store
                    .bulk_load_with_blank_nodes(
                        RdfParser::from_format(format),
                        nt.as_bytes(),
                        blank_nodes,
                    )
                    .unwrap()
            };
            assert_eq!(load(BlankNodes::PerLoad), 302);
            assert_eq!(blank_nodes(&store).len(), 8, "{format}");
            // `_:shared` is one node: the literal's subject is the last line's object.
            let snapshot = store.snapshot();
            let first: Vec<Quad> = snapshot
                .quads_for_pattern(
                    None,
                    None,
                    Some(
                        Term::from(oxigraph::model::Literal::new_simple_literal("first")).as_ref(),
                    ),
                    None,
                )
                .collect();
            let last = NamedNode::new_unchecked("http://e/last");
            let object = snapshot
                .quads_for_pattern(Some(last.as_ref().into()), None, None, None)
                .next()
                .unwrap()
                .object;
            assert_eq!(Term::from(first[0].subject.clone()), object);
            assert_ne!(
                object,
                Term::from(oxigraph::model::BlankNode::new_unchecked("shared"))
            );
            drop(snapshot);
            // A second load of the same text: its own 8 nodes, and its quads are new.
            assert_eq!(load(BlankNodes::PerLoad), 302);
            assert_eq!(blank_nodes(&store).len(), 16, "{format}");
            // Kept labels: `_:shared` as written, and again as written on a second load.
            let store = Store::new();
            for _ in 0..2 {
                store
                    .bulk_load_with_blank_nodes(
                        RdfParser::from_format(format),
                        nt.as_bytes(),
                        BlankNodes::Keep,
                    )
                    .unwrap();
            }
            assert_eq!(blank_nodes(&store).len(), 8, "{format}");
            assert!(blank_nodes(&store).contains("shared"));
        }
    }

    #[test]
    fn a_bulk_load_records_each_step_once_with_its_time() {
        let dir = tripletrail_testdir::tempdir("load-steps");
        let store = Store::open(dir.path()).unwrap();
        let mut nt = String::new();
        for i in 0..2000 {
            nt += &format!(
                "<http://e/s{i}> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT({i} 1)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n"
            );
        }
        store.bulk_load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
        let steps = store.load_steps();
        let names: Vec<&str> = steps.iter().map(|s| s.name.as_str()).collect();
        let mut expected = vec!["read", "sort", "write"];
        if rayon::current_num_threads() > 1 {
            expected.extend([
                "read/input",
                "read/parse",
                "read/look up",
                "read/add terms",
                "read/ids and sorted runs",
                "read/dictionary to disk",
            ]);
        }
        for name in expected.into_iter().chain(["write/spog.seg"]) {
            assert_eq!(
                names.iter().filter(|&&n| n == name).count(),
                1,
                "{name} in {names:?}"
            );
        }
        // The steps in order, each followed by its parts.
        let order: Vec<&str> = steps
            .iter()
            .filter(|s| !s.part())
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(order, ["read", "sort", "write"]);
        let mut step = "";
        for s in &steps {
            match s.name.split_once('/') {
                Some((of, _)) => assert_eq!(of, step, "{names:?}"),
                None => step = &s.name,
            }
        }
        assert!(steps.iter().all(|s| s.seconds >= 0.0 && s.seconds < 600.0));
        #[cfg(target_os = "linux")]
        assert!(steps.iter().all(|s| s.peak_rss.is_some()));
        // The next load starts a new list.
        store
            .bulk_load(
                RdfFormat::NTriples,
                "<http://e/a> <http://e/p> <http://e/b> .\n".as_bytes(),
            )
            .unwrap();
        assert_eq!(
            store
                .load_steps()
                .iter()
                .filter(|s| s.name == "read")
                .count(),
            1
        );
    }

    #[test]
    fn bulk_load_reads_in_blocks() {
        let mut nt = String::new();
        for i in 0..500 {
            nt += &format!(
                "<http://e/s{i}> <http://e/p> \"{}\" .\n",
                "x".repeat(i % 300)
            );
        }
        nt += "<http://e/last> <http://e/p> _:b1 ."; // no final line end
        let store = Store::new();
        assert_eq!(
            store.bulk_load(RdfFormat::NTriples, nt.as_bytes()).unwrap(),
            501
        );
        let expected: Vec<Quad> = RdfParser::from_format(RdfFormat::NTriples)
            .for_slice(nt.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
        for q in &expected {
            assert!(q.object.is_blank_node() || store.contains(q), "{q}");
        }
        assert_eq!(store.len(), 501);
        assert!(
            store
                .bulk_load(
                    RdfFormat::NTriples,
                    "<http://e/a> <http://e/p> .\n".as_bytes()
                )
                .is_err()
        );
        assert_eq!(store.len(), 501);
    }

    /// #1579: an error names the line of the input, in whatever block and part of it.
    #[test]
    fn a_syntax_error_has_the_line_of_the_input() {
        for format in [RdfFormat::NTriples, RdfFormat::NQuads] {
            for bad in [1, 2, 77, 300] {
                let mut text = String::new();
                for line in 1..=300 {
                    text += &match line {
                        l if l == bad => "<http://e/s> \"oops\" \"é\" .\n".to_owned(),
                        l if l % 7 == 0 => "\n".to_owned(),
                        l if l % 11 == 0 => "# a comment\r\n".to_owned(),
                        l => format!("<http://e/s{l}> <http://e/p> \"{}\" .\n", "x".repeat(l)),
                    };
                }
                // A later error is not the one named, though its part may be parsed first.
                text += "<http://e/s> oops .\n";
                let store = Store::new();
                let error = store.bulk_load(format, text.as_bytes()).unwrap_err();
                let StoreError::Parse(RdfParseError::Syntax(error)) = error else {
                    panic!("{error}");
                };
                let at = error.location().unwrap().start;
                assert_eq!((at.line + 1, at.column), (bad as u64, 13), "{error}");
                assert!(error.to_string().contains(&format!("at line {bad} ")));
                assert!(store.is_empty());
            }
        }
    }

    /// A bulk load numbers the terms in the order the input first has them, as adding them
    /// one by one would, whether a batch looks each key up once (#419) or not: the store a
    /// load writes does not depend on how its keys were batched. Both the parallel parse
    /// (N-Quads, blocks of 100 bytes in tests) and the one-thread parse (Turtle).
    #[test]
    fn bulk_load_numbers_terms_in_order_of_first_appearance() {
        let mut nq = String::new();
        for i in 0..300 {
            let g = match i % 4 {
                0 => String::new(),
                n => format!(" <http://e/g{n}>"),
            };
            nq += &format!(
                "<http://e/s{}> <http://e/p{}> \"v{}\"@en{g} .\n<http://e/s{}> <http://e/q> <http://e/s{}>{g} .\n",
                i / 3,
                i % 5,
                i % 11,
                i / 3,
                (i * 7) % 50,
            );
        }
        let ttl = nq
            .replace(" <http://e/g1> .", " .")
            .replace(" <http://e/g2> .", " .");
        let ttl = ttl.replace(" <http://e/g3> .", " .");
        for (format, text) in [(RdfFormat::NQuads, &nq), (RdfFormat::Turtle, &ttl)] {
            let store = Store::new();
            store.bulk_load(format, text.as_bytes()).unwrap();
            let quads: Vec<Quad> = RdfParser::from_format(format)
                .for_slice(text.as_bytes())
                .collect::<Result<_, _>>()
                .unwrap();
            let mut first: FxHashMap<Vec<u8>, u64> = FxHashMap::default();
            let mut key = Vec::new();
            let snapshot = store.snapshot();
            for q in &quads {
                let mut terms: Vec<TermRef<'_>> = vec![
                    q.subject.as_ref().into(),
                    q.predicate.as_ref().into(),
                    q.object.as_ref(),
                ];
                if let GraphNameRef::NamedNode(g) = q.graph_name.as_ref() {
                    terms.push(g.into());
                }
                for t in terms {
                    if let Encoded::Key(_) = dict::encode(t, &mut key) {
                        let next = first.len() as u64 + 1;
                        let ordinal = *first.entry(key.clone()).or_insert(next);
                        let id = snapshot.term_id(t).expect("a loaded term has an id");
                        assert_eq!(id.payload(), ordinal, "{format:?}: {t}");
                    }
                }
            }
            assert!(first.len() > 100);
        }
    }

    #[test]
    fn turtle_loads_hand_batches_to_the_interner() {
        let mut ttl = String::from("@prefix e: <http://e/> .\n");
        for i in 0..50 {
            ttl += &format!(
                "e:s{i} e:p \"v{}\", {i}, \"{i}.5\"^^<http://www.w3.org/2001/XMLSchema#decimal> ; e:q e:s{} .\n",
                i % 7,
                i / 2
            );
        }
        let store = Store::new();
        assert_eq!(
            store.bulk_load(RdfFormat::Turtle, ttl.as_bytes()).unwrap(),
            200
        );
        let expected: Vec<Quad> = RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(ttl.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
        for q in &expected {
            assert!(store.contains(q), "{q}");
        }
        assert_eq!(store.len(), 200);
        // A syntax error after a few batches: nothing is added.
        let bad = format!("{ttl}e:x e:p .\n");
        assert!(store.bulk_load(RdfFormat::Turtle, bad.as_bytes()).is_err());
        assert_eq!(store.len(), 200);
    }

    /// #1036: an entailment of thousands of triples is folded into the segments at its commit,
    /// not left in the delta every later read goes through; a small write after it is not.
    #[test]
    fn a_large_entailment_is_folded_at_its_commit() {
        let store = Store::new();
        let mut ttl = String::from(
            "@prefix e: <http://e/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             e:C rdfs:subClassOf e:D .\n",
        );
        for i in 0..5000 {
            ttl.push_str(&format!("e:x{i} a e:C .\n"));
        }
        store
            .transaction(|t| {
                for q in RdfParser::from_format(RdfFormat::Turtle).for_slice(ttl.as_bytes()) {
                    t.insert(q.unwrap().as_ref());
                }
                Ok::<_, StoreError>(())
            })
            .unwrap();
        let into = NamedNode::new_unchecked("urn:inferred");
        store.set_entailment(Some(into.clone()), entail::Regime::Rdfs);
        let entailed = store
            .transaction(|t| Ok::<_, StoreError>(t.entail(into.as_ref(), entail::Regime::Rdfs)))
            .unwrap();
        assert!(entailed.added >= FOLD_ENTAILED, "{entailed:?}");
        let delta = || store.inner.d().quads.read_unpoisoned().delta_len();
        assert_eq!(delta(), 0);
        // A small write, with its entailment, stays in the delta.
        store
            .transaction(|t| {
                t.insert(QuadRef::new(
                    NamedNodeRef::new_unchecked("http://e/y"),
                    oxigraph::model::vocab::rdf::TYPE,
                    NamedNodeRef::new_unchecked("http://e/C"),
                    GraphNameRef::DefaultGraph,
                ));
                Ok::<_, StoreError>(())
            })
            .unwrap();
        assert!((1..FOLD_ENTAILED).contains(&delta()), "{}", delta());
        assert!(store.contains(QuadRef::new(
            NamedNodeRef::new_unchecked("http://e/y"),
            oxigraph::model::vocab::rdf::TYPE,
            NamedNodeRef::new_unchecked("http://e/D"),
            into.as_ref(),
        )));
    }
}

/// The step a bulk load is at (see [`Store::load_progress`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadPhase {
    /// No load is running.
    Idle,
    /// Parsing the input and adding its terms to the dictionary.
    Reading,
    /// Sorting the quads into the index permutations: past the memory limit, an external
    /// sort that merges its runs with the store's quads.
    Sorting,
    /// Writing the checkpoint, or the write-ahead log of a small load.
    Writing,
    /// Bringing the kept RDFS entailment up to date.
    Entailing,
}

impl LoadPhase {
    const ALL: [Self; 5] = [
        Self::Idle,
        Self::Reading,
        Self::Sorting,
        Self::Writing,
        Self::Entailing,
    ];

    /// The step in one lower-case word, as a progress line shows it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Reading => "reading",
            Self::Sorting => "sorting",
            Self::Writing => "writing",
            Self::Entailing => "entailing",
        }
    }
}

impl std::fmt::Display for LoadPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How far a bulk load has got (see [`Store::load_progress`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadProgress {
    /// Its step.
    pub phase: LoadPhase,
    /// The quads it has read so far, before duplicates are dropped.
    pub quads: u64,
}

/// What [`Store::load_progress`] reads, set by the one writer that loads.
#[derive(Default)]
struct LoadState {
    phase: std::sync::atomic::AtomicU8,
    quads: std::sync::atomic::AtomicU64,
    /// The steps of the load under way, or of the last one (#730).
    steps: Arc<steps::Steps>,
}

impl LoadState {
    /// A load starts reading; back to [`LoadPhase::Idle`] when the guard drops, on an error
    /// too.
    fn start(&self) -> LoadGuard<'_> {
        self.quads.store(0, Relaxed);
        self.steps.clear();
        self.phase.store(LoadPhase::Reading as u8, Relaxed);
        LoadGuard(self)
    }

    /// The step of the load under way; nothing outside one (a union into the default graph
    /// sorts too).
    fn set(&self, phase: LoadPhase) {
        let _ = self.phase.fetch_update(Relaxed, Relaxed, |p| {
            (p != LoadPhase::Idle as u8).then_some(phase as u8)
        });
    }

    fn add(&self, quads: u64) {
        self.quads.fetch_add(quads, Relaxed);
    }

    fn progress(&self) -> LoadProgress {
        let phase = usize::from(self.phase.load(Relaxed));
        LoadProgress {
            phase: LoadPhase::ALL
                .get(phase)
                .copied()
                .unwrap_or(LoadPhase::Idle),
            quads: self.quads.load(Relaxed),
        }
    }
}

/// Sets the load's step back to [`LoadPhase::Idle`] when dropped.
struct LoadGuard<'a>(&'a LoadState);

impl Drop for LoadGuard<'_> {
    fn drop(&mut self) {
        self.0.phase.store(LoadPhase::Idle as u8, Relaxed);
    }
}

/// The most hidden resources whose quads [`Snapshot::touched_predicates`] reads: past it, every
/// scan of a view goes through its filter.
const MAX_TOUCHED_FROM: usize = 4_000_000;
