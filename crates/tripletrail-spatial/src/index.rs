use geo::BoundingRect;
use oxigraph::model::{Literal, NamedNode, NamedNodeRef, Term};
use rstar::{AABB, RTreeObject};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tripletrail_geo::{Crs, Geom, parse_wkt_literal};
use tripletrail_store::{Dataset, DatasetError, Kind, TermId};

mod mapped;
mod saved;
pub use saved::{
    KEY_FILE as SAVED_KEY_FILE, SavedIndex, file_of as saved_file_of, saved_transform_stamp,
};
mod tree;
use tree::Tree;

const AS_WKT: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.opengis.net/ont/geosparql#asWKT");

/// An R-tree entry: a bounding box and the slot of its literal (see [`SpatialIndex::slots`]).
///
/// The box is in `f32`, rounded outwards, so it holds the geometry's box: candidates are a
/// superset of the exact ones, and the exact tests are on the geometry. An entry is 20 bytes; a
/// packed tree (see [`tree::Tree`]) keeps them in one vector, and its levels add about 5%.
///
/// Kept without a niche on purpose: rstar's bulk load (used for the trees in tests) collects each
/// leaf in place when a tree node is no larger than an entry, and the leaf then keeps the whole
/// capacity of the slab it was cut from (over 900 MB for 700k entries of 128 bytes).
///
/// Laid out as the file `spatial-*.idx` keeps it (#491): five little-endian words.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Entry {
    lower: [f32; 2],
    upper: [f32; 2],
    slot: u32,
}

// SAFETY: `#[repr(C)]` of `f32` and `u32` fields, 20 bytes with no padding; any bits are a
// value (a NaN box meets nothing).
unsafe impl mapped::Pod for Entry {}

const _: () = assert!(size_of::<Entry>() == 20);

/// `envelope` in `f32`, rounded outwards so that it holds `envelope`.
fn widen(envelope: &AABB<[f64; 2]>) -> AABB<[f32; 2]> {
    let down = |v: f64| {
        let f = v as f32;
        if f64::from(f) > v { f.next_down() } else { f }
    };
    let up = |v: f64| {
        let f = v as f32;
        if f64::from(f) < v { f.next_up() } else { f }
    };
    let (lo, hi) = (envelope.lower(), envelope.upper());
    AABB::from_corners([down(lo[0]), down(lo[1])], [up(hi[0]), up(hi[1])])
}

const _: () = assert!(size_of::<rstar::RTreeNode<Entry>>() > size_of::<Entry>());

impl Entry {
    pub(crate) fn new(envelope: AABB<[f32; 2]>, slot: u32) -> Self {
        Self {
            lower: envelope.lower(),
            upper: envelope.upper(),
            slot,
        }
    }

    /// The bounding box (holding the geometry's, see [`Entry`]).
    pub(crate) fn envelope(&self) -> AABB<[f32; 2]> {
        AABB::from_corners(self.lower, self.upper)
    }

    /// The bounding box, as lower and upper corners (holding the geometry's, see [`Entry`]).
    pub(crate) fn bbox(&self) -> ([f64; 2], [f64; 2]) {
        let (lo, hi) = (self.lower, self.upper);
        (
            [f64::from(lo[0]), f64::from(lo[1])],
            [f64::from(hi[0]), f64::from(hi[1])],
        )
    }
}

/// Entries are the same when they are the same literal.
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
    }
}

/// What a slot stands for, besides its term id: its literal and geometry once read. On the
/// tripletrail store only the literal's id is known when the index is built (from bounding boxes
/// alone); the literal and its geometry are read from the store when a query first asks for
/// them, and kept in chunks of [`CACHE_CHUNK`] slots made on first use, so a slot no query
/// asked for costs only its id.
#[derive(Clone, Default)]
struct Cached {
    literal: OnceLock<Box<Literal>>,
    geom: OnceLock<Arc<Geom>>,
}

const CACHE_CHUNK: usize = 1024;

/// The slots of the entries: term ids (`TermId::DEFAULT_GRAPH` when not known, which no
/// geometry has) and what has been read for them.
#[derive(Clone, Default)]
struct Slots {
    /// Term ids, as `u64`; on the heap, or mapped from `spatial-*.idx` (#491) with those
    /// added since on the heap (#702).
    ids: mapped::Appended<u64>,
    /// The source CRS of each slot's geometry, by tag (see [`SpatialIndex::crss`]).
    tags: mapped::Appended<u8>,
    cache: Vec<OnceLock<Box<[Cached]>>>,
    /// Roughly the heap bytes of the literals read into `cache` (#225).
    literal_bytes: Bytes,
}

/// A byte count that a clone copies.
#[derive(Default)]
struct Bytes(AtomicUsize);

impl Clone for Bytes {
    fn clone(&self) -> Self {
        Self(AtomicUsize::new(self.0.load(Ordering::Relaxed)))
    }
}

/// Roughly the heap bytes of a literal: its struct, lexical form and datatype or language.
fn literal_size(l: &Literal) -> usize {
    size_of::<Literal>()
        + l.value().len()
        + l.language().map_or(l.datatype().as_str().len(), str::len)
}

impl Slots {
    /// A new slot; `known`: its literal and geometry, when read already.
    fn push(&mut self, id: Option<TermId>, tag: u8, known: Option<(&Literal, Arc<Geom>)>) -> u32 {
        #[allow(
            clippy::expect_used,
            reason = "slots are 32 bits, as the store's term ids: a store holds fewer geometries"
        )]
        let slot = u32::try_from(self.ids.len()).expect("fewer than 2^32 geometries");
        self.ids.push(id.unwrap_or(TermId::DEFAULT_GRAPH).0);
        self.tags.push(tag);
        let chunks = self.ids.len().div_ceil(CACHE_CHUNK);
        self.cache.resize_with(chunks, OnceLock::new);
        if let Some((literal, geom)) = known {
            let c = self.cached(slot);
            if c.literal.set(Box::new(literal.clone())).is_ok() {
                self.literal_bytes
                    .0
                    .fetch_add(literal_size(literal), Ordering::Relaxed);
            }
            let _ = c.geom.set(geom);
        }
        slot
    }

    fn id(&self, slot: u32) -> Option<TermId> {
        Some(TermId(self.ids[slot as usize])).filter(|&id| id != TermId::DEFAULT_GRAPH)
    }

    fn cached(&self, slot: u32) -> &Cached {
        let slot = slot as usize;
        let chunk = self.cache[slot / CACHE_CHUNK].get_or_init(|| {
            std::iter::repeat_with(Cached::default)
                .take(CACHE_CHUNK)
                .collect()
        });
        &chunk[slot % CACHE_CHUNK]
    }

    fn literal(&self, slot: u32, store: &Dataset) -> &Literal {
        self.cached(slot).literal.get_or_init(|| {
            let literal = match (store, self.id(slot)) {
                (Dataset::TripleTrail(s), Some(id)) => match s.dictionary_term(id) {
                    Some(Term::Literal(l)) => Some(l),
                    _ => None,
                },
                _ => None,
            };
            // Not reached: ids come from the store, which never drops a term.
            let literal = literal.unwrap_or_else(|| Literal::new_simple_literal(""));
            self.literal_bytes
                .0
                .fetch_add(literal_size(&literal), Ordering::Relaxed);
            Box::new(literal)
        })
    }

    fn geom(&self, slot: u32, store: &Dataset) -> &Arc<Geom> {
        self.cached(slot).geom.get_or_init(|| {
            match (store, self.id(slot)) {
                (Dataset::TripleTrail(s), Some(id)) => s.geometry_of(id),
                _ => None,
            }
            // Not reached: the box was read from this geometry.
            .unwrap_or_else(|| {
                Arc::new(Geom::new(
                    geo::Geometry::GeometryCollection(geo::GeometryCollection(Vec::new())),
                    Crs::Crs84,
                ))
            })
        })
    }

    fn is(&self, slot: u32, id: Option<TermId>, literal: &Literal) -> bool {
        match (self.id(slot), id) {
            (Some(a), Some(b)) => a == b,
            _ => self
                .cached(slot)
                .literal
                .get()
                .is_some_and(|l| **l == *literal),
        }
    }
}

impl RTreeObject for Entry {
    type Envelope = AABB<[f32; 2]>;

    fn envelope(&self) -> Self::Envelope {
        Entry::envelope(self)
    }
}

/// Distance to the bounding box, for nearest-entry searches.
impl rstar::PointDistance for Entry {
    fn distance_2(&self, point: &[f32; 2]) -> f32 {
        Entry::envelope(self).distance_2(point)
    }
}

/// Which predicates' geometry literals the index holds: all of them by default. A store with
/// large geometries no query tests spatially (schematic drawings, say) can leave them out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexedPredicates {
    /// Only these predicates, if set.
    pub only: Option<HashSet<String>>,
    /// Never these predicates.
    pub except: HashSet<String>,
}

impl IndexedPredicates {
    /// Whether the geometry literals of `predicate` are indexed.
    pub fn covers(&self, predicate: &str) -> bool {
        self.only.as_ref().is_none_or(|o| o.contains(predicate)) && !self.except.contains(predicate)
    }

    /// Whether every predicate is covered, so a pattern with a variable predicate is too.
    pub fn covers_all(&self) -> bool {
        self.only.is_none() && self.except.is_empty()
    }
}

/// Whether `term` is a literal of a geometry datatype (`geo:wktLiteral`, GeoJSON, GML, KML,
/// H3), the literals the index holds.
pub(crate) fn is_geometry_literal(term: &Term) -> bool {
    matches!(term, Term::Literal(l) if tripletrail_geo::is_geometry_datatype(l.datatype().as_str()))
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IndexStats {
    pub geometries: usize,
    /// Geometry literals that are invalid or empty, and `geo:asWKT` objects that are not
    /// geometry literals: they are not in the R-trees.
    pub skipped: usize,
    pub build: Duration,
}

/// R-trees over the distinct geometry literals of the store, whatever predicate carries them
/// (see [`IndexedPredicates`]). One tree in the lon/lat frame (#669, decision record 0011)
/// holds every geometry in a geographic CRS (CRS84/EPSG:4326, as longitude/latitude) by its
/// own box and every projected one that transforms to CRS84 by its frame box (see
/// [`tripletrail_geo::frame_box`]); each entry's slot keeps the tag of its source CRS. One
/// tree per other CRS holds the geometries without a frame box (no transform, or a box that
/// leaves the globe or spans more than 180 degrees), in their own coordinates.
#[derive(Clone)]
pub struct SpatialIndex {
    frame: Tree,
    projected: Vec<(String, Tree)>,
    /// The projected CRSs of the frame tree's entries: tag `t` (from 1) is `crss[t - 1]`; tag
    /// 0 is the geographic CRSs.
    crss: Vec<String>,
    /// The frame tree's entries by tag.
    counts: Vec<usize>,
    /// Literals that are not in a tree: invalid, or empty geometries.
    unindexed: Vec<Literal>,
    /// `geo:asWKT` objects that are not geometry literals.
    non_literals: usize,
    /// The predicates whose geometry literals are indexed.
    predicates: IndexedPredicates,
    /// What each entry stands for, by [`Entry::slot`]; a removed entry leaves its slot.
    slots: Slots,
    /// The store the index was built on, which slots read their literal and geometry from.
    store: Dataset,
    stats: IndexStats,
    /// Histograms of the trees (the frame tree first, then `projected` in order), built on the
    /// first estimate and dropped by [`SpatialIndex::apply`].
    histograms: OnceLock<Vec<Histogram>>,
    /// The geometries that recent tests against a constant passed, dropped by
    /// [`SpatialIndex::apply`]: see [`SpatialIndex::tested`].
    tested: Tested,
    /// The saved files the index was opened from (#702), for the engine's next save.
    opened: Option<saved::SavedIndex>,
}

/// Results of [`SpatialIndex::tested`]: the slots of the passing entries by the test's key,
/// and the bytes they and the keys take.
#[derive(Default)]
struct Tested(std::sync::Mutex<(TestedSlots, usize)>);

type TestedSlots = HashMap<String, Arc<[u32]>>;

/// A copy of the index starts without them.
impl Clone for Tested {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The bytes of keys and slots that a [`SpatialIndex`] keeps for tests against a constant at
/// most: when the next would pass it, all are dropped.
const TESTED_BYTES: usize = 64 << 20;

/// Cells per side of a [`Histogram`].
const GRID: usize = 64;
/// Estimates below this many candidates are replaced by an exact count of the R-tree entries
/// whose bounding box meets the envelope (no geometry test), which is cheap at that size.
const EXACT_BELOW: f64 = 4096.0;
/// Entries a [`Histogram`] reads for the quantiles of its extent and size, at most.
const SAMPLE: usize = 1 << 16;
/// The share of entries at either end of an axis that a [`Histogram`]'s extent leaves to its
/// edge cells, and of the largest that its mean size leaves out.
const OUTLIERS: f64 = 0.005;

/// A coarse grid over a tree's extent counting the entries whose bounding-box centre falls in
/// each cell, with the mean bounding-box size: enough to estimate how many entries meet an
/// envelope in time independent of the answer.
#[derive(Clone, Debug)]
struct Histogram {
    min: [f64; 2],
    cell: [f64; 2],
    counts: Vec<u32>,
    /// Mean half width and half height of the entries' bounding boxes.
    half: [f64; 2],
}

impl Histogram {
    /// The grid spans the bulk of the entries' centres, from the [`OUTLIERS`] share at
    /// either end of each axis: a few geometries far from the others (#436: RINF's schematic
    /// drawings in pixel units, at x = 138,448, and a point at -100,000,000) would otherwise
    /// stretch it so far that every box falls in one cell and is estimated at the whole tree,
    /// and the index is left unused. Those beyond it are counted in the edge cells. The mean
    /// size leaves out the largest [`OUTLIERS`] share for the same reason.
    fn build(tree: &Tree) -> Self {
        let n = tree.size();
        let extent = tree.envelope();
        let (mut lo, mut hi) = (extent.lower().map(f64::from), extent.upper().map(f64::from));
        // A sample spread over the tree, enough for the quantiles at any size.
        let step = n.div_ceil(SAMPLE).max(1);
        let mut centres: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
        let mut halves: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
        for e in tree.iter().step_by(step) {
            let (l, u) = e.bbox();
            for axis in 0..2 {
                centres[axis].push((l[axis] + u[axis]) / 2.0);
                halves[axis].push((u[axis] - l[axis]) / 2.0);
            }
        }
        let mut half = [0.0; 2];
        for axis in 0..2 {
            let (c, h) = (&mut centres[axis], &mut halves[axis]);
            if c.is_empty() {
                continue;
            }
            c.sort_unstable_by(f64::total_cmp);
            h.sort_unstable_by(f64::total_cmp);
            let cut = ((c.len() as f64 * OUTLIERS) as usize).min((c.len() - 1) / 2);
            let (a, b) = (c[cut], c[c.len() - 1 - cut]);
            if a < b {
                (lo[axis], hi[axis]) = (a, b);
            }
            let kept = &h[..h.len() - cut];
            half[axis] = kept.iter().sum::<f64>() / kept.len() as f64;
        }
        let cell = [
            ((hi[0] - lo[0]) / GRID as f64).max(f64::MIN_POSITIVE),
            ((hi[1] - lo[1]) / GRID as f64).max(f64::MIN_POSITIVE),
        ];
        let mut h = Self {
            min: lo,
            cell,
            counts: vec![0; GRID * GRID],
            half,
        };
        for e in tree.iter() {
            let (l, u) = e.bbox();
            let c = [(l[0] + u[0]) / 2.0, (l[1] + u[1]) / 2.0];
            let (i, j) = (h.column(c[0], 0), h.column(c[1], 1));
            h.counts[j * GRID + i] += 1;
        }
        h
    }

    fn column(&self, v: f64, axis: usize) -> usize {
        (((v - self.min[axis]) / self.cell[axis]).floor().max(0.0) as usize).min(GRID - 1)
    }

    /// About how many entries have a bounding box meeting `envelope`: those whose centre lies
    /// within `envelope` grown by the mean half size, counting cells by the share they overlap.
    fn estimate(&self, envelope: &AABB<[f64; 2]>) -> f64 {
        let lo = [
            envelope.lower()[0] - self.half[0],
            envelope.lower()[1] - self.half[1],
        ];
        let hi = [
            envelope.upper()[0] + self.half[0],
            envelope.upper()[1] + self.half[1],
        ];
        let share = |axis: usize, k: usize| {
            let start = self.min[axis] + k as f64 * self.cell[axis];
            let end = start + self.cell[axis];
            // The last cell also holds the entries on the extent's upper edge.
            let end = if k == GRID - 1 { f64::INFINITY } else { end };
            let start = if k == 0 { f64::NEG_INFINITY } else { start };
            let overlap = hi[axis].min(end) - lo[axis].max(start);
            if overlap < 0.0 {
                0.0
            } else if start.is_infinite() || end.is_infinite() {
                // Open-ended edge cells: counted whole once the envelope reaches them.
                1.0
            } else {
                (overlap / self.cell[axis]).min(1.0)
            }
        };
        let columns: Vec<(usize, f64)> = (0..GRID)
            .map(|i| (i, share(0, i)))
            .filter(|(_, s)| *s > 0.0)
            .collect();
        let mut total = 0.0;
        for j in 0..GRID {
            let sy = share(1, j);
            if sy == 0.0 {
                continue;
            }
            for &(i, sx) in &columns {
                total += f64::from(self.counts[j * GRID + i]) * sx * sy;
            }
        }
        total
    }
}

impl SpatialIndex {
    /// Indexes every geometry literal in the store, whatever predicate carries it.
    pub fn build(store: &Dataset) -> Result<Self, DatasetError> {
        Self::build_with(store, IndexedPredicates::default())
    }

    /// Indexes the geometry literals that are the object of a predicate `predicates` covers.
    pub fn build_with(
        store: &Dataset,
        predicates: IndexedPredicates,
    ) -> Result<Self, DatasetError> {
        let start = Instant::now();
        // `geo:asWKT` objects that are not geometry literals: the nearest-neighbour rewrite
        // needs every `geo:asWKT` value in the index (see `Knn::bounded`).
        let non_literals = if predicates.covers(AS_WKT.as_str()) {
            store.non_geometry_objects(AS_WKT)?
        } else {
            0
        };
        let mut skipped = non_literals;
        let mut frame = Vec::new();
        let mut projected: Vec<(String, Vec<Entry>)> = Vec::new();
        let mut unindexed = Vec::new();
        let mut slots = Slots::default();
        let mut crss = Vec::new();
        let mut counts = vec![0];
        let mut place = |crs: &Crs,
                         envelope: AABB<[f64; 2]>,
                         framed: Option<AABB<[f64; 2]>>,
                         id: Option<TermId>,
                         known: Option<(&Literal, Arc<Geom>)>| {
            match placing(&mut crss, crs, envelope, framed) {
                Place::Frame(tag, envelope) => {
                    let slot = slots.push(id, tag, known);
                    counts.resize(counts.len().max(usize::from(tag) + 1), 0);
                    counts[usize::from(tag)] += 1;
                    frame.push(Entry::new(widen(&envelope), slot));
                }
                Place::Own(iri, envelope) => {
                    let entry = Entry::new(widen(&envelope), slots.push(id, OWN, known));
                    match projected.iter_mut().find(|(i, _)| *i == iri) {
                        Some((_, v)) => v.push(entry),
                        None => projected.push((iri, vec![entry])),
                    }
                }
            }
        };
        // Reading boxes (the tripletrail store) or parsing (Oxigraph's) is spread over the cores.
        let threads = tripletrail_store::par::cores();
        if let (Dataset::TripleTrail(s), Some(ids)) =
            (store, store.geometry_ids(&|p| predicates.covers(p))?)
        {
            // The tripletrail store: bounding boxes alone, read from the saved records (or the
            // geometries parsed already); no geometry is decoded.
            let chunk = ids.len().div_ceil(threads).max(4096);
            let boxes: Vec<Vec<_>> = std::thread::scope(|scope| {
                let workers: Vec<_> = ids
                    .chunks(chunk)
                    .map(|part| {
                        scope.spawn(move || {
                            part.iter()
                                .map(|&id| {
                                    let bbox = s.geometry_bbox(id);
                                    // The frame box the checkpoint saved, of a projected one.
                                    let framed = match &bbox {
                                        Some((crs, Some(_))) if !crs.is_geographic() => {
                                            s.geometry_frame_box(id)
                                        }
                                        _ => None,
                                    };
                                    (bbox, framed)
                                })
                                .collect()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            });
            for ((bbox, framed), &id) in boxes.into_iter().flatten().zip(&ids) {
                match bbox {
                    Some((crs, Some(b))) => place(
                        &crs,
                        AABB::from_corners([b[0], b[1]], [b[2], b[3]]),
                        framed.map(frame_envelope),
                        Some(id),
                        None,
                    ),
                    // Not valid, or empty (intersects nothing).
                    _ => {
                        skipped += 1;
                        if let Some(Term::Literal(l)) = s.dictionary_term(id) {
                            unindexed.push(l);
                        }
                    }
                }
            }
        } else {
            let literals = store.geometry_literals(&|p| predicates.covers(p))?;
            let chunk = literals.len().div_ceil(threads).max(1024);
            let parsed: Vec<Vec<Option<Parsed>>> = std::thread::scope(|scope| {
                let workers: Vec<_> = literals
                    .chunks(chunk)
                    .map(|part| {
                        scope.spawn(move || part.iter().map(|(l, g)| parse(store, l, g)).collect())
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            });
            for (parsed, (literal, _)) in parsed.into_iter().flatten().zip(&literals) {
                let Some((envelope, geom)) = parsed else {
                    skipped += 1; // not WKT, or empty geometry (intersects nothing)
                    unindexed.push(literal.clone());
                    continue;
                };
                let framed = framed_box(&geom);
                place(
                    &geom.crs.clone(),
                    envelope,
                    framed,
                    None,
                    Some((literal, geom)),
                );
            }
        }
        slots.ids.shrink_to_fit();
        slots.tags.shrink_to_fit();
        let frame = Tree::bulk_load(frame);
        let geometries = frame.size() + projected.iter().map(|(_, v)| v.len()).sum::<usize>();
        Ok(Self {
            frame,
            projected: projected
                .into_iter()
                .map(|(iri, v)| (iri, Tree::bulk_load(v)))
                .collect(),
            crss,
            counts,
            unindexed,
            non_literals,
            predicates,
            slots,
            store: store.clone(),
            stats: IndexStats {
                geometries,
                skipped,
                build: start.elapsed(),
            },
            histograms: OnceLock::new(),
            tested: Tested::default(),
            opened: None,
        })
    }

    /// The index of the entries whose literal `keep` accepts (its term id on the tripletrail
    /// store, and the literal): what a caller who may read some graphs only sees (#203). The
    /// slots are shared, so no geometry is read again; the trees are built anew.
    pub fn retain(&self, keep: &(dyn Fn(Option<TermId>, &Literal) -> bool + Sync)) -> Self {
        let start = Instant::now();
        let visible = |e: &&Entry| keep(self.slots.id(e.slot), self.literal(e));
        let frame = Tree::bulk_load(self.frame.iter().filter(visible).cloned().collect());
        let mut counts = vec![0; self.counts.len()];
        for e in frame.iter() {
            counts[usize::from(self.slots.tags[e.slot as usize])] += 1;
        }
        let projected: Vec<(String, Tree)> = self
            .projected
            .iter()
            .map(|(iri, tree)| {
                let entries = tree.iter().filter(visible).cloned().collect();
                (iri.clone(), Tree::bulk_load(entries))
            })
            .collect();
        let unindexed: Vec<Literal> = self
            .unindexed
            .iter()
            .filter(|l| keep(None, l))
            .cloned()
            .collect();
        let geometries = frame.size() + projected.iter().map(|(_, t)| t.size()).sum::<usize>();
        Self {
            frame,
            projected,
            crss: self.crss.clone(),
            counts,
            stats: IndexStats {
                geometries,
                skipped: unindexed.len(),
                build: start.elapsed(),
            },
            unindexed,
            non_literals: self.non_literals,
            predicates: self.predicates.clone(),
            slots: self.slots.clone(),
            store: self.store.clone(),
            histograms: OnceLock::new(),
            tested: Tested::default(),
            opened: None,
        }
    }

    /// Brings the index up to date after writes to the store. `changes` are the quads that
    /// were added (`true`) or removed (`false`), in order, as predicate and object; `store` is
    /// the store after the writes. Only the objects named in `changes` are looked at.
    pub fn apply<'a>(
        &mut self,
        store: &Dataset,
        changes: impl IntoIterator<Item = (bool, NamedNodeRef<'a>, &'a Term)>,
    ) -> Result<(), DatasetError> {
        let start = Instant::now();
        // Dropped first, so that a change failing halfway leaves none of them stale.
        self.tested = Tested::default();
        let mut touched = Vec::new();
        // Per literal: whether a quad with it was removed (else it was only added, so a quad
        // with it is still in the store and it needs no lookup).
        let mut seen: HashMap<&Literal, bool> = HashMap::new();
        for (added, predicate, object) in changes {
            if !self.predicates.covers(predicate.as_str()) {
                continue;
            }
            match object {
                Term::Literal(l) if is_geometry_literal(object) => match seen.entry(l) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(!added);
                        touched.push(l);
                    }
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        *e.get_mut() |= !added;
                    }
                },
                // Each change is one quad, so this keeps the count of other objects.
                _ if predicate != AS_WKT => {}
                _ if added => self.non_literals += 1,
                _ => self.non_literals = self.non_literals.saturating_sub(1),
            }
        }
        // Whether each literal is wanted, its geometry and whether it is in the index already:
        // read-only, so spread over the cores (a big update touches many literals, and each
        // search of the tree for a point visits every long line whose box holds it).
        let threads = tripletrail_store::par::cores();
        let chunk = touched.len().div_ceil(threads).max(4096);
        let this = &*self;
        let seen = &seen;
        let looked_up: Vec<Vec<Result<Looked<'_>, DatasetError>>> = std::thread::scope(|scope| {
            let workers: Vec<_> = touched
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|&literal| this.look_up(store, literal, !seen[literal]))
                            .collect()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .collect()
        });
        // New entries, put in their trees at the end: in bulk when they are many.
        let mut new: Vec<(Option<String>, Entry)> = Vec::new();
        for looked in looked_up.into_iter().flatten() {
            let (literal, wanted, parsed) = looked?;
            match parsed {
                Some((envelope, geom, id, framed, present)) => {
                    if wanted && present.is_none() {
                        let crs = geom.crs.clone();
                        new.push(self.new_entry(&crs, envelope, framed, id, Some((literal, geom))));
                    } else if let Some(present) = present.filter(|_| !wanted) {
                        self.remove_entry(present);
                    }
                }
                None => self.set_unindexed(literal, wanted),
            }
        }
        self.finish_apply(new, start);
        Ok(())
    }

    /// What a commit of the tripletrail store changes in this index, from the objects it added
    /// (`true`) or removed by predicate, as term ids: nothing is read or decoded (#1595). A
    /// literal that some quads lost and others gained is in the index before and after, so
    /// moving a graph changes nothing.
    pub fn net_changes(&self, changes: &[(NamedNode, Vec<(bool, TermId)>)]) -> NetChanges {
        let mut net = NetChanges::default();
        let mut objects: Vec<(u64, bool)> = Vec::new();
        for (predicate, of) in changes {
            if !self.predicates.covers(predicate.as_str()) {
                continue;
            }
            for &(added, object) in of {
                if object.kind() == Kind::Geometry {
                    objects.push((object.0, added));
                } else if predicate.as_ref() == AS_WKT {
                    // Each change is one quad, so this keeps the count of other objects.
                    net.non_literals += if added { 1 } else { -1 };
                }
            }
        }
        tripletrail_store::par::sort_unstable(&mut objects);
        for of in objects.chunk_by(|a, b| a.0 == b.0) {
            // Sorted: the removed ones first.
            let (removed, added) = (!of[0].1, of[of.len() - 1].1);
            if removed != added {
                net.literals.push((TermId(of[0].0), added));
            }
        }
        net
    }

    /// What several commits change in an index that may have been built before, between or after
    /// them (#2434), from the objects of [`SpatialIndex::net_changes`] of each: a literal that
    /// any of them removed is looked up in the store, whatever the others did with it. The count
    /// of the objects that are no geometry literals is left out: see
    /// [`SpatialIndex::recount_others`].
    pub fn net_changes_of_commits<'a>(
        &self,
        commits: impl IntoIterator<Item = &'a (NamedNode, Vec<(bool, TermId)>)>,
    ) -> NetChanges {
        let mut objects: Vec<(u64, bool)> = commits
            .into_iter()
            .filter(|(predicate, _)| self.predicates.covers(predicate.as_str()))
            .flat_map(|(_, of)| of)
            .filter(|(_, object)| object.kind() == Kind::Geometry)
            .map(|&(added, object)| (object.0, added))
            .collect();
        tripletrail_store::par::sort_unstable(&mut objects);
        NetChanges {
            // Sorted: a removal comes first.
            literals: objects
                .chunk_by(|a, b| a.0 == b.0)
                .map(|of| (TermId(of[0].0), of[0].1))
                .collect(),
            ..NetChanges::default()
        }
    }

    /// Brings the index up to date with [`SpatialIndex::net_changes`]; `store` is the store
    /// after the writes. Boxes are read by term id, a part of the literals at a time, so no
    /// text of a valid geometry is held.
    pub fn apply_net(
        &mut self,
        store: &tripletrail_store::Store,
        net: &NetChanges,
    ) -> Result<(), DatasetError> {
        let start = Instant::now();
        // Dropped first, so that a change failing halfway leaves none of them stale.
        self.tested = Tested::default();
        self.non_literals = self.non_literals.saturating_add_signed(net.non_literals);
        let snapshot = store.snapshot();
        let mut new: Vec<(Option<String>, Entry)> = Vec::new();
        for part in net.literals.chunks(NET_PART) {
            // Read-only, so spread over the cores, as in `apply`.
            let this = &*self;
            let chunk = part.len().div_ceil(tripletrail_store::par::cores());
            let looked_up: Vec<Vec<Result<LookedId, DatasetError>>> = std::thread::scope(|scope| {
                let workers: Vec<_> = part
                    .chunks(chunk.max(4096))
                    .map(|part| {
                        let snapshot = &snapshot;
                        scope.spawn(move || {
                            part.iter()
                                .map(|&(id, added)| this.look_up_id(store, snapshot, id, added))
                                .collect()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            });
            for looked in looked_up.into_iter().flatten() {
                let (id, wanted, boxed) = looked?;
                let Some((crs, envelope, framed, present)) = boxed else {
                    if let Some(Term::Literal(l)) = store.dictionary_term(id) {
                        self.set_unindexed(&l, wanted);
                    }
                    continue;
                };
                if wanted && present.is_none() {
                    new.push(self.new_entry(&crs, envelope, framed, Some(id), None));
                } else if let Some(present) = present.filter(|_| !wanted) {
                    self.remove_entry(present);
                }
            }
        }
        self.finish_apply(new, start);
        Ok(())
    }

    /// Counts the `geo:asWKT` objects that are not geometry literals again: for an index that
    /// may have been given a change it had from the store already (#2434).
    pub fn recount_others(&mut self, store: &Dataset) -> Result<(), DatasetError> {
        if self.predicates.covers(AS_WKT.as_str()) {
            self.non_literals = store.non_geometry_objects(AS_WKT)?;
            self.stats.skipped = self.unindexed.len() + self.non_literals;
        }
        Ok(())
    }

    /// [`SpatialIndex::look_up`] by term id: whether the literal is wanted, and unless it is
    /// invalid or empty, its CRS, box, frame box and entry in the index, if it has one.
    fn look_up_id(
        &self,
        store: &tripletrail_store::Store,
        snapshot: &tripletrail_store::Snapshot,
        id: TermId,
        added: bool,
    ) -> Result<LookedId, DatasetError> {
        let mut wanted = added;
        if !wanted {
            let all = tripletrail_store::GraphSelector::All;
            for [_, p, _, _] in snapshot.quad_ids_for_pattern(None, None, Some(id), all) {
                if matches!(snapshot.term(p)?, Term::NamedNode(p) if self.predicates.covers(p.as_str()))
                {
                    wanted = true;
                    break;
                }
            }
        }
        let boxed = match store.geometry_bbox(id) {
            Some((crs, Some(b))) => {
                let envelope = AABB::from_corners([b[0], b[1]], [b[2], b[3]]);
                let framed = if crs.is_geographic() {
                    None
                } else {
                    store.geometry_frame_box(id).map(frame_envelope)
                };
                let present = self.present(&crs, envelope, framed, |slot| {
                    self.slots.id(slot) == Some(id)
                });
                Some((crs, envelope, framed, present))
            }
            _ => None,
        };
        Ok((id, wanted, boxed))
    }

    /// The entry of a geometry, and its tree (`None`: the frame tree), if the index has it:
    /// the one whose slot `is` it among those that meet its box.
    fn present(
        &self,
        crs: &Crs,
        envelope: AABB<[f64; 2]>,
        framed: Option<AABB<[f64; 2]>>,
        is: impl Fn(u32) -> bool,
    ) -> Option<(Entry, Option<String>)> {
        // In the frame tree, or the tree of its CRS.
        let in_frame = match crs {
            Crs::Other(_) => framed.map(|f| (None, f)),
            _ => Some((None, envelope)),
        };
        let own = match crs {
            Crs::Other(iri) => Some((Some(iri.clone()), envelope)),
            _ => None,
        };
        in_frame
            .into_iter()
            .chain(own)
            .find_map(|(tree, envelope)| {
                let found = match &tree {
                    None => self.frame.locate_in_envelope_intersecting(widen(&envelope)),
                    Some(iri) => self
                        .projected
                        .iter()
                        .find(|(i, _)| i == iri)?
                        .1
                        .locate_in_envelope_intersecting(widen(&envelope)),
                };
                found
                    .filter(|e| is(e.slot))
                    .copied()
                    .next()
                    .map(|e| (e, tree))
            })
    }

    /// A slot and an entry for a geometry the index does not have, to be put in the tree
    /// given with it by [`SpatialIndex::finish_apply`].
    fn new_entry(
        &mut self,
        crs: &Crs,
        envelope: AABB<[f64; 2]>,
        framed: Option<AABB<[f64; 2]>>,
        id: Option<TermId>,
        known: Option<(&Literal, Arc<Geom>)>,
    ) -> (Option<String>, Entry) {
        let (tree, tag, envelope) = match placing(&mut self.crss, crs, envelope, framed) {
            Place::Frame(tag, envelope) => {
                let t = usize::from(tag);
                self.counts.resize(self.counts.len().max(t + 1), 0);
                self.counts[t] += 1;
                (None, tag, envelope)
            }
            Place::Own(iri, envelope) => (Some(iri), OWN, envelope),
        };
        let slot = self.slots.push(id, tag, known);
        self.stats.geometries += 1;
        (tree, Entry::new(widen(&envelope), slot))
    }

    fn remove_entry(&mut self, (e, tree): (Entry, Option<String>)) {
        if tree.is_none() {
            self.counts[usize::from(self.slots.tags[e.slot as usize])] -= 1;
        }
        self.tree_mut(tree.as_deref()).remove(&e);
        self.stats.geometries -= 1;
    }

    /// Keeps a literal that is invalid or empty among the ones not in a tree, or drops it.
    fn set_unindexed(&mut self, literal: &Literal, wanted: bool) {
        let position = self.unindexed.iter().position(|l| l == literal);
        match (wanted, position) {
            (true, None) => self.unindexed.push(literal.clone()),
            (false, Some(p)) => {
                self.unindexed.swap_remove(p);
            }
            _ => {}
        }
    }

    /// Puts the new entries in their trees, in bulk when they are many, and drops what was
    /// made from the index as it was.
    fn finish_apply(&mut self, new: Vec<(Option<String>, Entry)>, start: Instant) {
        self.insert_all(new);
        self.projected.retain(|(_, t)| t.size() > 0);
        self.histograms = OnceLock::new();
        self.tested = Tested::default();
        self.stats.skipped = self.unindexed.len() + self.non_literals;
        self.stats.build += start.elapsed();
    }

    /// The predicates whose geometry literals are indexed.
    pub fn predicates(&self) -> &IndexedPredicates {
        &self.predicates
    }

    /// For [`SpatialIndex::apply`]: whether a literal is wanted in the index (`known`: a quad
    /// with it was added and none removed, so it is; else the store is asked), and if it is a
    /// geometry, its box, geometry, term id and entry in the index, if it has one.
    fn look_up<'l>(
        &self,
        store: &Dataset,
        literal: &'l Literal,
        known: bool,
    ) -> Result<Looked<'l>, DatasetError> {
        let term = Term::Literal(literal.clone());
        let mut wanted = known;
        if !wanted {
            for quad in store.quads_for_pattern(None, None, Some(term.as_ref()), None) {
                if self.predicates.covers(quad?.predicate.as_str()) {
                    wanted = true;
                    break;
                }
            }
        }
        let parsed = parse(store, literal, &None).map(|(envelope, geom)| {
            let id = match store {
                Dataset::TripleTrail(s) => s.term_id(term.as_ref()),
                Dataset::Oxigraph(_) => None,
            };
            // The frame box as the build read it: the store's, else made from the geometry.
            let framed = match (store, id) {
                _ if geom.crs.is_geographic() => None,
                (Dataset::TripleTrail(s), Some(id)) => s.geometry_frame_box(id).map(frame_envelope),
                _ => framed_box(&geom),
            };
            let present = self.present(&geom.crs, envelope, framed, |slot| {
                self.slots.is(slot, id, literal)
            });
            (envelope, geom, id, framed, present)
        });
        Ok((literal, wanted, parsed))
    }

    /// Puts new entries in their trees (`None`: the frame tree, else the tree of that CRS):
    /// one by one when they are few next to the tree, else by loading the tree again in bulk,
    /// which is quicker than as many inserts.
    fn insert_all(&mut self, mut new: Vec<(Option<String>, Entry)>) {
        while let Some((key, _)) = new.first() {
            let key = key.clone();
            let (these, rest): (Vec<_>, Vec<_>) = new.into_iter().partition(|(c, _)| *c == key);
            new = rest;
            let tree = self.tree_mut(key.as_deref());
            if these.len() < 1024 || these.len() < tree.size() / 8 {
                for (_, e) in these {
                    tree.insert(e);
                }
            } else {
                let all = std::mem::take(tree)
                    .into_entries()
                    .into_iter()
                    .chain(these.into_iter().map(|(_, e)| e))
                    .collect();
                *tree = Tree::bulk_load(all);
            }
        }
    }

    fn tree_mut(&mut self, tree: Option<&str>) -> &mut Tree {
        let Some(iri) = tree else {
            return &mut self.frame;
        };
        let i = match self.projected.iter().position(|(i, _)| i == iri) {
            Some(i) => i,
            None => {
                self.projected.push((iri.to_owned(), Tree::new()));
                self.projected.len() - 1
            }
        };
        &mut self.projected[i].1
    }

    pub fn stats(&self) -> IndexStats {
        self.stats
    }

    /// Roughly the heap bytes of the index: its trees, slots, the literals read into them,
    /// its histograms and the results of recent tests against a constant. The parsed geometries are the store's, and not counted here
    /// (#225).
    pub fn heap_size(&self) -> usize {
        let trees = self.frame.heap_size()
            + self
                .projected
                .iter()
                .map(|(_, t)| t.heap_size())
                .sum::<usize>();
        let slots = &self.slots;
        let chunks = slots.cache.iter().filter(|c| c.get().is_some()).count();
        let slots = slots.ids.heap_size()
            + slots.tags.heap_size()
            + slots.cache.capacity() * size_of::<OnceLock<Box<[Cached]>>>()
            + chunks * CACHE_CHUNK * size_of::<Cached>()
            + slots.literal_bytes.0.load(Ordering::Relaxed);
        let unindexed: usize = self.unindexed.iter().map(literal_size).sum();
        let histograms = self.histograms.get().map_or(0, |h| {
            h.iter()
                .map(|h| size_of::<Histogram>() + h.counts.capacity() * size_of::<u32>())
                .sum()
        });
        let tested = self.tested.0.lock().unwrap_or_else(|e| e.into_inner()).1;
        trees + slots + unindexed + histograms + tested
    }

    /// The geometry literal of an entry.
    pub(crate) fn literal(&self, e: &Entry) -> &Literal {
        self.slots.literal(e.slot, &self.store)
    }

    /// The parsed geometry of an entry.
    pub(crate) fn geom(&self, e: &Entry) -> &Arc<Geom> {
        self.slots.geom(e.slot, &self.store)
    }

    /// The tag of the frame tree's entries in `crs` (0 for a geographic CRS); `None` when
    /// it has none.
    fn tag(&self, crs: &Crs) -> Option<u8> {
        match crs {
            Crs::Other(iri) => {
                let t = self.crss.iter().position(|c| c == iri)? + 1;
                u8::try_from(t).ok()
            }
            _ => Some(0),
        }
    }

    fn own_tree(&self, iri: &str) -> Option<&Tree> {
        self.projected
            .iter()
            .find(|(i, _)| i == iri)
            .map(|(_, t)| t)
    }

    /// The CRSs with a tree of their own (geometries without a frame box).
    pub(crate) fn own_trees(&self) -> impl Iterator<Item = &str> {
        self.projected
            .iter()
            .filter(|(_, t)| t.size() > 0)
            .map(|(iri, _)| iri.as_str())
    }

    /// Every indexed entry whose geometry is in `crs` (any geographic CRS for a geographic
    /// one): those of the frame tree with its tag, then those of its own tree.
    pub(crate) fn entries_in<'a>(&'a self, crs: &Crs) -> Box<dyn Iterator<Item = &'a Entry> + 'a> {
        let framed: Box<dyn Iterator<Item = &'a Entry> + 'a> = match self.tag(crs) {
            Some(t) if self.counts.get(usize::from(t)).is_some_and(|&n| n > 0) => Box::new(
                self.frame
                    .iter()
                    .filter(move |e| self.slots.tags[e.slot as usize] == t),
            ),
            _ => Box::new(std::iter::empty()),
        };
        let own = match crs {
            Crs::Other(iri) => self.own_tree(iri),
            _ => None,
        };
        Box::new(framed.chain(own.into_iter().flat_map(|t| t.iter())))
    }

    /// The CRSs the index has geometries in (CRS84 for every geographic one), with their
    /// number of entries.
    pub(crate) fn spaces(&self) -> Vec<(Crs, usize)> {
        let mut out: Vec<(Crs, usize)> = vec![(Crs::Crs84, self.counts[0])];
        for (t, iri) in self.crss.iter().enumerate() {
            let n = self.counts.get(t + 1).copied().unwrap_or(0);
            out.push((Crs::Other(iri.clone()), n));
        }
        for (iri, t) in &self.projected {
            match out
                .iter_mut()
                .find(|(c, _)| matches!(c, Crs::Other(i) if i == iri))
            {
                Some((_, n)) => *n += t.size(),
                None => out.push((Crs::Other(iri.clone()), t.size())),
            }
        }
        out.retain(|(_, n)| *n > 0);
        out
    }

    /// The CRSs of the frame tree's entries (CRS84 for the geographic ones), each once.
    pub(crate) fn frame_spaces(&self) -> Vec<Crs> {
        let mut out = Vec::new();
        if self.counts.first().is_some_and(|n| *n > 0) {
            out.push(Crs::Crs84);
        }
        for (t, iri) in self.crss.iter().enumerate() {
            if self.counts.get(t + 1).is_some_and(|n| *n > 0) {
                out.push(Crs::Other(iri.clone()));
            }
        }
        out
    }

    /// Every indexed entry.
    pub(crate) fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.frame
            .iter()
            .chain(self.projected.iter().flat_map(|(_, t)| t.iter()))
    }

    /// The entries of the frame tree (of those whose source CRS is `only`, if set), by their
    /// boxes in the frame.
    pub(crate) fn frame_entries<'a>(
        &'a self,
        only: Option<&Crs>,
    ) -> Box<dyn Iterator<Item = &'a Entry> + 'a> {
        match only.map(|crs| self.tag(crs)) {
            None => Box::new(self.frame.iter()),
            Some(Some(t)) => Box::new(
                self.frame
                    .iter()
                    .filter(move |e| self.slots.tags[e.slot as usize] == t),
            ),
            Some(None) => Box::new(std::iter::empty()),
        }
    }

    /// Whether an entry is in the frame tree, by its box in the frame.
    pub(crate) fn in_frame(&self, e: &Entry) -> bool {
        self.slots.tags[e.slot as usize] != OWN
    }

    /// The entries of the tree of the CRS `iri`, by their own boxes.
    pub(crate) fn own_entries(&self, iri: &str) -> impl Iterator<Item = &Entry> {
        self.own_tree(iri).into_iter().flat_map(|t| t.iter())
    }

    /// Whether every `geo:asWKT` value is in the index: the predicate is indexed and all its
    /// objects are geometry literals.
    pub(crate) fn has_every_wkt_value(&self) -> bool {
        self.non_literals == 0 && self.predicates.covers(AS_WKT.as_str())
    }

    /// The distance, in degrees, from `point` (lon/lat) to the box in the frame of the
    /// `n`-th nearest entry of the frame tree whose source CRS is `only` (any if `None`), or
    /// of the farthest if there are fewer.
    pub(crate) fn nth_nearest_in_frame(
        &self,
        only: Option<&Crs>,
        point: [f64; 2],
        n: usize,
    ) -> Option<f64> {
        let tag = match only {
            Some(crs) => Some(self.tag(crs)?),
            None => None,
        };
        self.frame
            .nearest_neighbor_iter_with_distance_2([point[0] as f32, point[1] as f32])
            .filter(|(e, _)| tag.is_none_or(|t| self.slots.tags[e.slot as usize] == t))
            .take(n.max(1))
            .last()
            .map(|(_, d2)| f64::from(d2).sqrt())
    }

    /// The distance, in the coordinates of the CRS `iri`, from `point` to the box of the
    /// `n`-th nearest entry of its own tree (of the farthest if there are fewer).
    pub(crate) fn nth_nearest_in_own(&self, iri: &str, point: [f64; 2], n: usize) -> Option<f64> {
        self.own_tree(iri)?
            .nearest_neighbor_iter_with_distance_2([point[0] as f32, point[1] as f32])
            .take(n.max(1))
            .last()
            .map(|(_, d2)| f64::from(d2).sqrt())
    }

    /// The geometry literals the index could not read: invalid, or empty.
    pub(crate) fn unreadable(&self) -> &[Literal] {
        &self.unindexed
    }

    /// About how many entries `search` finds (the candidates [`SpatialIndex::candidates`]
    /// would return, before any exact test). Read from a coarse grid histogram of the tree,
    /// so it costs the same however many entries match (in the frame tree, the share of the
    /// entries in the CRS searched); small answers are counted exactly in the R-tree instead.
    pub(crate) fn estimate_candidates(&self, search: &Search) -> usize {
        let (position, envelope, tag) = match search {
            Search::Frame { only, envelope, .. } => {
                let tag = match only {
                    Some(crs) => match self.tag(crs) {
                        Some(t) => Some(t),
                        None => return 0,
                    },
                    None => None,
                };
                (0, *envelope, tag)
            }
            Search::Own { iri, envelope } => {
                match self.projected.iter().position(|(i, _)| i == iri) {
                    Some(p) => (p + 1, *envelope, None),
                    None => return 0,
                }
            }
        };
        let tree = if position == 0 {
            &self.frame
        } else {
            &self.projected[position - 1].1
        };
        let share = match tag {
            Some(t) => {
                let n = self.counts.get(usize::from(t)).copied().unwrap_or(0);
                if n == 0 {
                    return 0;
                }
                n as f64 / tree.size().max(1) as f64
            }
            None => 1.0,
        };
        if tree.size() == 0 {
            return 0;
        }
        let histograms = self.histograms.get_or_init(|| {
            std::iter::once(&self.frame)
                .chain(self.projected.iter().map(|(_, t)| t))
                .map(Histogram::build)
                .collect()
        });
        let estimate = histograms[position].estimate(&envelope) * share;
        if estimate < EXACT_BELOW {
            return self
                .candidates(search)
                .take(4 * EXACT_BELOW as usize)
                .count();
        }
        (estimate.round() as usize).min(tree.size())
    }

    /// The slots of the entries that passed the test named `key` (the test and its constant),
    /// as `test` finds them the first time: the map asks for the facets of every collection in
    /// one box, a few queries each with a test per geometry path, all against that box (#436:
    /// 90 ms each on RINF). `None` when `test` gives none (cancelled). Kept until the index
    /// changes, 4 bytes per entry and the key's, all dropped when they would pass
    /// [`TESTED_BYTES`]; read the literals with [`SpatialIndex::slot_literal`].
    pub(crate) fn tested<'a>(
        &'a self,
        key: String,
        test: impl FnOnce() -> Option<Vec<&'a Entry>>,
    ) -> Option<Arc<[u32]>> {
        if let Some(found) = self
            .tested
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .get(&key)
        {
            return Some(found.clone());
        }
        let found: Arc<[u32]> = test()?.into_iter().map(|e| e.slot).collect();
        let bytes = key.len() + found.len() * size_of::<u32>();
        if bytes <= TESTED_BYTES {
            let mut kept = self.tested.0.lock().unwrap_or_else(|e| e.into_inner());
            let (map, total) = &mut *kept;
            if *total + bytes > TESTED_BYTES {
                map.clear();
                *total = 0;
            }
            if map.insert(key, found.clone()).is_none() {
                *total += bytes;
            }
        }
        Some(found)
    }

    /// The term id of a slot's literal in the store, if the store gives ids (#1556).
    pub(crate) fn slot_id(&self, slot: u32) -> Option<TermId> {
        match &self.store {
            Dataset::TripleTrail(_) => self.slots.id(slot),
            _ => None,
        }
    }

    /// The geometry literal of a slot that [`SpatialIndex::tested`] gave.
    pub(crate) fn slot_literal(&self, slot: u32) -> &Literal {
        self.slots.literal(slot, &self.store)
    }

    /// The entries `search` finds: those whose box meets its envelope, in its tree.
    pub(crate) fn candidates<'a>(
        &'a self,
        search: &Search,
    ) -> Box<dyn Iterator<Item = &'a Entry> + 'a> {
        match search {
            Search::Frame {
                only,
                envelope,
                wide,
            } => {
                let found = widen(envelope);
                let all = self.frame.envelope();
                // All of them hold longitude 0.
                let across = (*wide && all.upper()[0] - all.lower()[0] > 180.0).then(|| {
                    let (lo, hi) = (found.lower(), found.upper());
                    let middle = AABB::from_corners([0.0, lo[1]], [0.0, hi[1]]);
                    self.frame
                        .locate_in_envelope_intersecting(middle)
                        .filter(move |e| {
                            e.upper[0] - e.lower[0] > 180.0
                                && !(e.lower[0] <= hi[0] && lo[0] <= e.upper[0])
                        })
                });
                let found = self
                    .frame
                    .locate_in_envelope_intersecting(found)
                    .chain(across.into_iter().flatten());
                match only {
                    None => Box::new(found),
                    Some(crs) => match self.tag(crs) {
                        Some(t) => {
                            Box::new(found.filter(move |e| self.slots.tags[e.slot as usize] == t))
                        }
                        None => Box::new(std::iter::empty()),
                    },
                }
            }
            Search::Own { iri, envelope } => match self.own_tree(iri) {
                Some(t) => Box::new(t.locate_in_envelope_intersecting(widen(envelope))),
                None => Box::new(std::iter::empty()),
            },
        }
    }
}

type Parsed = (AABB<[f64; 2]>, Arc<Geom>);

/// The tag of a slot whose entry is in a projected tree, in its own coordinates.
const OWN: u8 = u8::MAX;

/// Where an entry goes: the frame tree, with its source CRS's tag and its box in the frame,
/// or the tree of its own CRS, with its own box.
enum Place {
    Frame(u8, AABB<[f64; 2]>),
    Own(String, AABB<[f64; 2]>),
}

/// Where a geometry in `crs` with the box `envelope` and the frame box `framed` goes: a
/// geographic one in the frame tree by its own box (tag 0), a projected one by its frame box
/// under its CRS's tag (one added to `crss` if it has none yet), and the others, or those of
/// a CRS past the 254 the tags can name, in their own CRS's tree.
fn placing(
    crss: &mut Vec<String>,
    crs: &Crs,
    envelope: AABB<[f64; 2]>,
    framed: Option<AABB<[f64; 2]>>,
) -> Place {
    let Crs::Other(iri) = crs else {
        return Place::Frame(0, envelope);
    };
    let Some(framed) = framed else {
        return Place::Own(iri.clone(), envelope);
    };
    let tag = match crss.iter().position(|c| c == iri) {
        Some(i) => i + 1,
        None if crss.len() + 1 < usize::from(OWN) => {
            crss.push(iri.clone());
            crss.len()
        }
        None => return Place::Own(iri.clone(), envelope),
    };
    match u8::try_from(tag) {
        Ok(tag) => Place::Frame(tag, framed),
        Err(_) => Place::Own(iri.clone(), envelope),
    }
}

/// A frame box as the store keeps it, `[min lon, min lat, max lon, max lat]`.
fn frame_envelope(b: [f32; 4]) -> AABB<[f64; 2]> {
    AABB::from_corners(
        [f64::from(b[0]), f64::from(b[1])],
        [f64::from(b[2]), f64::from(b[3])],
    )
}

/// The frame box of a projected geometry (`None` for a geographic one, whose own box is its
/// place in the frame, and for one without a frame box).
fn framed_box(geom: &Geom) -> Option<AABB<[f64; 2]>> {
    if geom.crs.is_geographic() {
        return None;
    }
    let b = tripletrail_geo::frame_box(&geom.geometry, &geom.crs)?;
    Some(AABB::from_corners([b[0], b[1]], [b[2], b[3]]))
}

/// What a search of the index looks in: the frame tree, for the entries of the source CRS
/// `only` (any, if `None`) whose box meets `envelope` (lon/lat), or the tree of the CRS
/// `iri`, for those whose own box meets `envelope`.
#[derive(Clone, Debug)]
pub(crate) enum Search {
    Frame {
        only: Option<Crs>,
        envelope: AABB<[f64; 2]>,
        /// Also those wider than half the world at the latitudes of `envelope`: in metres, they
        /// may be a narrow one across the 180 degree meridian (#2348).
        wide: bool,
    },
    Own {
        iri: String,
        envelope: AABB<[f64; 2]>,
    },
}

/// A literal an update touched, whether the index wants it, and if it is a geometry: its box,
/// geometry, term id, frame box and present entry with its tree (`None`: the frame tree).
type Looked<'l> = (
    &'l Literal,
    bool,
    Option<(
        AABB<[f64; 2]>,
        Arc<Geom>,
        Option<TermId>,
        Option<AABB<[f64; 2]>>,
        Option<(Entry, Option<String>)>,
    )>,
);

/// [`Looked`] by term id: the CRS and box instead of the geometry.
type LookedId = (
    TermId,
    bool,
    Option<(
        Crs,
        AABB<[f64; 2]>,
        Option<AABB<[f64; 2]>>,
        Option<(Entry, Option<String>)>,
    )>,
);

/// The literals [`SpatialIndex::apply_net`] looks up before it puts them in the index.
const NET_PART: usize = 1 << 16;

/// See [`SpatialIndex::net_changes`].
#[derive(Debug, Default)]
pub struct NetChanges {
    /// Each geometry literal once, with whether quads with it were added (else removed).
    literals: Vec<(TermId, bool)>,
    /// By how many the `geo:asWKT` objects that are not geometry literals changed.
    non_literals: isize,
}

impl NetChanges {
    /// Whether the index stays as it is.
    pub fn is_empty(&self) -> bool {
        self.literals.is_empty() && self.non_literals == 0
    }
}

/// The bounding box and parsed geometry of a literal (`stored`: parsed by the store already);
/// `None` if it is not a valid geometry, or empty.
fn parse(store: &Dataset, literal: &Literal, stored: &Option<Arc<Geom>>) -> Option<Parsed> {
    let term = Term::Literal(literal.clone());
    let geom = match stored {
        Some(g) => Arc::clone(g),
        None => store
            .geometry(term.as_ref())
            .or_else(|| parse_wkt_literal(&term))?,
    };
    let rect = geom.geometry.bounding_rect()?;
    let envelope = AABB::from_corners([rect.min().x, rect.min().y], [rect.max().x, rect.max().y]);
    Some((envelope, geom))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::{GraphName, NamedNode, Quad};

    fn wkt_literal(wkt: String) -> Literal {
        Literal::new_typed_literal(
            wkt,
            NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral"),
        )
    }

    fn geometry(i: usize, wkt: String) -> Quad {
        Quad::new(
            NamedNode::new_unchecked(format!("http://example.com/g{i}")),
            AS_WKT,
            wkt_literal(wkt),
            GraphName::DefaultGraph,
        )
    }

    fn exact(index: &SpatialIndex, envelope: AABB<[f64; 2]>) -> usize {
        index.candidates(&wgs(envelope)).count()
    }

    /// The geographic geometries whose boxes meet `envelope`.
    fn wgs(envelope: AABB<[f64; 2]>) -> Search {
        Search::Frame {
            only: Some(Crs::Crs84),
            envelope,
            wide: false,
        }
    }

    fn close(estimate: usize, exact: usize) -> bool {
        (estimate as f64 - exact as f64).abs() <= 0.15 * exact as f64
    }

    #[test]
    fn a_test_against_a_constant_is_kept_as_slots_until_a_write() {
        let store: Dataset = tripletrail_store::Store::new().into();
        store
            .load_quads((0..10).map(|i| geometry(i, format!("POINT({i} {i})"))))
            .unwrap();
        let mut index = SpatialIndex::build(&store).unwrap();
        let near = AABB::from_corners([1.5, 1.5], [4.5, 4.5]);
        let first = index
            .tested("near".to_owned(), || {
                Some(index.candidates(&wgs(near)).collect())
            })
            .unwrap();
        let mut found: Vec<String> = first
            .iter()
            .map(|&s| index.slot_literal(s).value().to_owned())
            .collect();
        found.sort();
        assert_eq!(found, ["POINT(2 2)", "POINT(3 3)", "POINT(4 4)"]);
        // Kept: the same slots, without testing again; and counted in the index's memory.
        let again = index
            .tested("near".to_owned(), || panic!("tested again"))
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(index.tested.0.lock().unwrap().1 >= 3 * size_of::<u32>());
        // A write drops them.
        let added = geometry(100, "POINT(3.5 3.5)".to_owned());
        store.insert(&added).unwrap();
        index
            .apply(&store, [(true, added.predicate.as_ref(), &added.object)])
            .unwrap();
        let after = index
            .tested("near".to_owned(), || {
                Some(index.candidates(&wgs(near)).collect())
            })
            .unwrap();
        assert_eq!(after.len(), 4);
    }

    #[test]
    fn a_few_geometries_far_away_leave_the_estimates_alone() {
        // 200 x 200 points, and 30 far off the map as RINF has them (#436): schematic
        // drawings in pixel units and a point at -100,000,000.
        let mut wkts: Vec<String> = (0..40_000)
            .map(|i| {
                let (x, y) = ((i % 200) as f64 * 0.05, (i / 200) as f64 * 0.05);
                format!("POINT({x} {y})")
            })
            .collect();
        wkts.extend((0..29).map(|i| {
            let x = 360.0 + i as f64 * 4_000.0;
            format!("LINESTRING({x} 45, {} 17296)", x + 20_000.0)
        }));
        wkts.push("POINT(-100000000 -100000000)".to_owned());
        let store: Dataset = tripletrail_store::Store::new().into();
        store
            .load_quads(wkts.into_iter().enumerate().map(|(i, w)| geometry(i, w)))
            .unwrap();
        let index = SpatialIndex::build(&store).unwrap();
        // Small: counted exactly, where the stretched grid had estimated the whole tree.
        let small = AABB::from_corners([4.0, 4.0], [4.5, 4.5]);
        assert_eq!(index.estimate_candidates(&wgs(small)), exact(&index, small));
        for (lo, hi) in [([0.0, 0.0], [4.0, 4.0]), ([2.0, 3.0], [9.0, 6.5])] {
            let envelope = AABB::from_corners(lo, hi);
            let estimate = index.estimate_candidates(&wgs(envelope));
            let exact = exact(&index, envelope);
            assert!(
                close(estimate, exact),
                "{lo:?} {hi:?}: estimate {estimate}, exact {exact}"
            );
        }
        // The far ones are still counted, in the edge cells.
        let all = AABB::from_corners([-2.0e8, -2.0e8], [2.0e5, 2.0e5]);
        assert!(index.estimate_candidates(&wgs(all)) >= 40_000);
    }

    #[test]
    fn candidate_estimates_follow_the_data() {
        // 200 x 200 points, 100 x 100 more in the south-west quarter, and short lines.
        let mut wkts: Vec<String> = (0..40_000)
            .map(|i| {
                let (x, y) = ((i % 200) as f64 * 0.05, (i / 200) as f64 * 0.05);
                format!("POINT({x} {y})")
            })
            .collect();
        wkts.extend((0..10_000).map(|i| {
            let (x, y) = (
                0.01 + (i % 100) as f64 * 0.04,
                0.01 + (i / 100) as f64 * 0.04,
            );
            format!("POINT({x} {y})")
        }));
        wkts.extend((0..5_000).map(|i| {
            let (x, y) = ((i % 100) as f64 * 0.1, (i / 100) as f64 * 0.2);
            format!("LINESTRING({x} {y}, {} {})", x + 0.03, y + 0.04)
        }));
        let store: Dataset = tripletrail_store::Store::new().into();
        store
            .load_quads(wkts.into_iter().enumerate().map(|(i, w)| geometry(i, w)))
            .unwrap();
        let mut index = SpatialIndex::build(&store).unwrap();
        for (lo, hi) in [
            ([-1.0, -1.0], [20.0, 20.0]),
            ([0.0, 0.0], [4.0, 4.0]),
            ([2.0, 3.0], [9.0, 6.5]),
            ([5.0, 5.0], [9.95, 9.95]),
        ] {
            let envelope = AABB::from_corners(lo, hi);
            let estimate = index.estimate_candidates(&wgs(envelope));
            let exact = exact(&index, envelope);
            assert!(
                exact > EXACT_BELOW as usize && close(estimate, exact),
                "{lo:?} {hi:?}: estimate {estimate}, exact {exact}"
            );
        }
        // Small answers are exact.
        let small = AABB::from_corners([1.0, 1.0], [1.5, 1.2]);
        assert_eq!(index.estimate_candidates(&wgs(small)), exact(&index, small));
        let away = AABB::from_corners([50.0, 50.0], [60.0, 60.0]);
        assert_eq!(index.estimate_candidates(&wgs(away)), 0);
        // Another CRS has its own tree.
        let other = Crs::Other("http://www.opengis.net/def/crs/EPSG/0/25833".into());
        assert_eq!(
            index.estimate_candidates(&Search::Frame {
                only: Some(other),
                envelope: small,
                wide: false,
            }),
            0
        );

        // 5000 points in one corner: the histogram is rebuilt after the write.
        let corner = AABB::from_corners([8.9, 8.9], [9.2, 9.2]);
        let before = index.estimate_candidates(&wgs(corner));
        let added: Vec<Quad> = (0..5_000)
            .map(|i| {
                let (x, y) = (9.0 + (i % 50) as f64 * 0.001, 9.0 + (i / 50) as f64 * 0.001);
                geometry(100_000 + i, format!("POINT({x} {y})"))
            })
            .collect();
        for q in &added {
            store.insert(q).unwrap();
        }
        index
            .apply(
                &store,
                added
                    .iter()
                    .map(|q| (true, q.predicate.as_ref(), &q.object)),
            )
            .unwrap();
        let after = index.estimate_candidates(&wgs(corner));
        let exact = exact(&index, corner);
        assert!(after > before + 4_000, "{before} -> {after}");
        assert!(close(after, exact), "{after} vs {exact}");
    }
}
