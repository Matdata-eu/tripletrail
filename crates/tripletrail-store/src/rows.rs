//! Row filters (#202): a view of the store without some resources and properties, as
//! shape-level access rules (`sg:visibleIf`, `sg:hideProperties`) hide them. The filter
//! works on term ids at the quad scans, so everything a query reads (joins, `OPTIONAL`,
//! `MINUS`, `EXISTS`, paths, aggregates) sees the restricted view without the algebra being
//! touched. A view without a filter reads the store as before: the scans test one flag they
//! already tested.

use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Mutex, OnceLock};
use tripletrail_geo::sync::LockUnpoisoned;

/// A set of resources that many filters hide, shared rather than copied: the targets of an
/// "own records" rule (`sh:hasValue sg:requestingAgent`), which each agent's filter hides
/// except for that agent's own (enterprise #7). Made once per store generation, it keeps a
/// thousand agents' filters from each holding every target.
#[derive(Debug)]
pub struct SharedHidden {
    ids: Ids,
    len: usize,
    /// A key for the ids, made once.
    key: u64,
}

/// The ids of a [`SharedHidden`]: a bitmap over their range when they are dense enough (term
/// ids of one kind are numbered in order, so the targets of a class usually are), else a set.
#[derive(Debug, PartialEq)]
enum Ids {
    Bits { base: u64, words: Vec<u64> },
    Set(FxHashSet<u64>),
}

impl SharedHidden {
    pub fn new(ids: impl IntoIterator<Item = u64>) -> Self {
        use std::hash::{Hash, Hasher};
        let mut sorted: Vec<u64> = ids.into_iter().collect();
        sorted.sort_unstable();
        sorted.dedup();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        sorted.hash(&mut h);
        let len = sorted.len();
        let ids = match (sorted.first(), sorted.last()) {
            // At most 64 bits per id: no larger than the set's 16 bytes.
            (Some(&lo), Some(&hi)) if (hi - lo) / 64 <= len as u64 * 2 => {
                let mut words = vec![0u64; ((hi - lo) / 64 + 1) as usize];
                for id in sorted {
                    let d = id - lo;
                    words[(d / 64) as usize] |= 1 << (d % 64);
                }
                Ids::Bits { base: lo, words }
            }
            _ => Ids::Set(sorted.into_iter().collect()),
        };
        Self {
            ids,
            len,
            key: h.finish(),
        }
    }

    #[inline]
    pub fn contains(&self, id: u64) -> bool {
        match &self.ids {
            Ids::Bits { base, words } => id
                .checked_sub(*base)
                .and_then(|d| words.get((d / 64) as usize).map(|w| w >> (d % 64) & 1 == 1))
                .unwrap_or(false),
            Ids::Set(set) => set.contains(&id),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Roughly the heap bytes of the ids.
    pub fn heap_size(&self) -> usize {
        match &self.ids {
            Ids::Bits { words, .. } => words.capacity() * 8,
            Ids::Set(set) => set.capacity() * 16,
        }
    }
}

/// Whether two shared sets hold the same ids: the same set, or equal ids, never their keys
/// alone, so that two filters are equal (and share what is cached for them) only when they
/// hide the same.
fn same_ids(a: &Arc<SharedHidden>, b: &Arc<SharedHidden>) -> bool {
    Arc::ptr_eq(a, b) || (a.len == b.len && a.key == b.key && a.ids == b.ids)
}

/// A shared set hidden but for some of its resources ([`RowFilter::hide_shared`]).
#[derive(Clone, Debug)]
struct Shared {
    hidden: Arc<SharedHidden>,
    /// Sorted.
    shown: Vec<u64>,
    /// `shown` as bits aligned with the hidden bitmap, when there are more than a few: almost
    /// every quad of the targets asks, and a search of a list for each was half the scan.
    /// Only the words that hold a shown id are kept (enterprise #139): a mask as wide as the
    /// bitmap took as much memory as the shared set itself, in every agent's filter.
    mask: Option<Mask>,
    references: bool,
}

/// Bits of the shown resources, kept only in the 64-bit words that hold one: a bit per word
/// says whether the word is kept, and the kept words are found by rank. A lookup is two reads
/// and a population count, and an agent's mask takes 1/64 of the hidden bitmap's width plus its
/// own words.
#[derive(Clone, Debug)]
struct Mask {
    /// Bit `w` is set when word `w` holds a shown resource.
    kept: Vec<u64>,
    /// The kept words before each word of `kept`.
    ranks: Vec<u32>,
    /// The kept words, in order.
    words: Vec<u64>,
}

impl Mask {
    /// `d` are offsets from the bitmap's base, sorted, all below `width` words.
    fn new(offsets: impl Iterator<Item = u64>, width: usize) -> Self {
        let mut kept = vec![0u64; width.div_ceil(64)];
        let mut words: Vec<u64> = Vec::new();
        let mut last = u64::MAX;
        for d in offsets {
            let w = d / 64;
            if w != last {
                kept[(w / 64) as usize] |= 1 << (w % 64);
                words.push(0);
                last = w;
            }
            if let Some(word) = words.last_mut() {
                *word |= 1 << (d % 64);
            }
        }
        let mut ranks = Vec::with_capacity(kept.len());
        let mut n = 0u32;
        for k in &kept {
            ranks.push(n);
            n += k.count_ones();
        }
        words.shrink_to_fit();
        Self { kept, ranks, words }
    }

    #[inline]
    fn contains(&self, d: u64) -> bool {
        let w = d / 64;
        let (i, bit) = ((w / 64) as usize, w % 64);
        let Some(&k) = self.kept.get(i) else {
            return false;
        };
        if k >> bit & 1 == 0 {
            return false;
        }
        let rank = self.ranks[i] as usize + (k & ((1u64 << bit) - 1)).count_ones() as usize;
        self.words[rank] >> (d % 64) & 1 == 1
    }

    fn heap_size(&self) -> usize {
        self.kept.capacity() * 8 + self.ranks.capacity() * 4 + self.words.capacity() * 8
    }
}

/// Shown resources up to this many are looked for in their list; more get a bitmap.
const FEW_SHOWN: usize = 16;

impl Shared {
    fn new(hidden: Arc<SharedHidden>, mut shown: Vec<u64>, references: bool) -> Self {
        shown.retain(|&id| hidden.contains(id));
        shown.sort_unstable();
        shown.dedup();
        let mut shared = Self {
            hidden,
            shown,
            mask: None,
            references,
        };
        shared.index();
        shared
    }

    fn index(&mut self) {
        self.mask = None;
        if self.shown.len() > FEW_SHOWN
            && let Ids::Bits { base, words } = &self.hidden.ids
        {
            let base = *base;
            self.mask = Some(Mask::new(
                self.shown.iter().map(|&id| id - base),
                words.len(),
            ));
        }
    }

    #[inline]
    fn hides(&self, id: u64) -> bool {
        if !self.hidden.contains(id) {
            return false;
        }
        match &self.mask {
            Some(mask) => {
                let Ids::Bits { base, .. } = &self.hidden.ids else {
                    unreachable!("a mask is made for a bitmap only")
                };
                !mask.contains(id - base)
            }
            None if self.shown.len() <= FEW_SHOWN => !self.shown.contains(&id),
            None => self.shown.binary_search(&id).is_err(),
        }
    }
}

/// What a view hides, by term id.
#[derive(Clone, Debug, Default)]
pub struct RowFilter {
    /// Quads with these subjects are hidden.
    subjects: IdSet,
    /// Quads with these objects are hidden (references to hidden resources), when
    /// `own_objects`; otherwise they are `subjects`, as when every hidden resource is hidden
    /// with its references, and this is empty.
    objects: IdSet,
    own_objects: bool,
    /// Quads with these predicates are hidden.
    predicates: FxHashSet<u64>,
    /// Quads with these (subject, predicate) are hidden.
    subject_predicates: FxHashSet<(u64, u64)>,
    /// These quads are hidden: the copies of a triple in graphs after the first that holds
    /// it, for reading the union of all graphs as each triple once (#808).
    quads: FxHashSet<[u64; 4]>,
    /// When set, quads in graphs outside these (the default graph is 0) are hidden: a caller
    /// who reads some graphs only, as the union of all graphs (#204).
    graphs: Option<FxHashSet<u64>>,
    /// Quads in these graphs are hidden ([`RowFilter::hide_graph`]).
    hidden_graphs: FxHashSet<u64>,
    /// Shared sets hidden but for a few of their resources each ([`RowFilter::hide_shared`]).
    shared: Vec<Shared>,
    /// [`RowFilter::fingerprint`], made once (#708): a filter is shared by every query on a
    /// store version, and each would otherwise sort and hash the whole hidden set again.
    /// Every change takes it.
    fingerprint: OnceLock<u64>,
    /// Counts of patterns through this filter ([`RowFilter::kept_count`]).
    counts: KeptCounts,
    /// The predicates of the quads this filter can hide, per version of the data
    /// ([`RowFilter::kept_touched`]).
    touched: KeptTouched,
    /// Counts of each value of patterns through this filter ([`RowFilter::kept_groups`]).
    groups: KeptGroups,
}

/// The predicates of the quads a filter hides, for one version of one store's data (#889):
/// a scan of a predicate none of them has needs no filter, as the star joins over classes no
/// rule targets, and a count per predicate is the store's less the hidden. `None` within:
/// not worked out (too many hidden resources, shared sets or a graph restriction).
#[derive(Debug, Default)]
struct KeptTouched(Mutex<Option<(CountVersion, Touched)>>);

/// See [`KeptTouched`].
pub(crate) type Touched = Option<Arc<Hidden>>;

/// The quads a filter hides, by predicate ([`KeptTouched`]).
#[derive(Debug, Default)]
pub(crate) struct Hidden {
    /// How many quads of each predicate are hidden, each quad once. Every predicate of a
    /// hidden quad is a key, but for those the filter hides wholly.
    pub(crate) counts: FxHashMap<u64, u64>,
    /// Whether the counts are exact: not when some quads are hidden one by one (the copies of
    /// a triple in several graphs), whose predicates are keys without being counted, nor when
    /// whole graphs are hidden, whose quads are not read
    /// ([`RowFilter::hides_none_on`] tests the graph).
    pub(crate) exact: bool,
    /// The geometry literals that hidden quads have as their object, sorted, each once: the
    /// only ones a view through the filter can lose (#925). `None` when the filter hides
    /// whole predicates or graphs, whose quads are not read.
    pub(crate) geometries: Option<Vec<u64>>,
}

/// A copy of a filter starts without them.
impl Clone for KeptTouched {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The counts of patterns through a filter, for one version of one store's data (enterprise
/// #140): without a filter a pattern's count is read from the block index, but through one
/// the hidden quads have to be read and left out, 200,000 offers in 4 ms instead of 0.03.
/// The filter is shared by every query on a store version (#708), so its counts are too.
/// Kept on the filter rather than by its fingerprint, so that two filters never share one.
#[derive(Debug, Default)]
struct KeptCounts(Mutex<(Option<CountVersion>, FxHashMap<CountKey, u64>)>);

/// A copy of a filter starts with no counts.
impl Clone for KeptCounts {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The counts of each value of patterns through a filter ([`crate::Snapshot::value_counts`]),
/// for one version of one store's data, as [`KeptCounts`] (#889): through a filter every quad
/// of the pattern is read, 80 ms for the classes of 10 million quads instead of 1.
#[derive(Debug, Default)]
struct KeptGroups(Mutex<KeptGroupsInner>);

type KeptGroupsInner = (
    Option<CountVersion>,
    FxHashMap<(CountKey, usize), Arc<[(crate::TermId, u64)]>>,
    usize,
);

/// A copy of a filter starts with none.
impl Clone for KeptGroups {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// The most values a filter keeps the counts of ([`KeptGroups`]), all patterns together;
/// past it, it starts over. The counts of a pattern with more values are not kept.
const KEPT_GROUP_VALUES: usize = 65_536;

/// What a kept count is of: the store's id, its write generation and its data epoch.
pub(crate) type CountVersion = (u64, u64, u64);

/// A pattern counted through a filter: its subject, predicate and object (`None`: a
/// variable), and its graphs.
pub(crate) type CountKey = ([Option<u64>; 3], crate::GraphSelector);

/// The most counts a filter keeps; past it, it starts over.
const KEPT_COUNTS: usize = 1_024;

impl PartialEq for RowFilter {
    fn eq(&self, other: &Self) -> bool {
        self.subjects == other.subjects
            && self.objects() == other.objects()
            && self.predicates == other.predicates
            && self.subject_predicates == other.subject_predicates
            && self.quads == other.quads
            && self.graphs == other.graphs
            && self.hidden_graphs == other.hidden_graphs
            && self.shared.len() == other.shared.len()
            && self.shared.iter().zip(&other.shared).all(|(a, b)| {
                same_ids(&a.hidden, &b.hidden) && a.shown == b.shown && a.references == b.references
            })
    }
}

impl Eq for RowFilter {}

impl RowFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes what was made from the filter as it was: its fingerprint and kept counts.
    fn changed(&mut self) {
        self.fingerprint.take();
        *self
            .touched
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        *self
            .groups
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Default::default();
        *self
            .counts
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Default::default();
    }

    /// The count of `key` through this filter kept for `version`, if one is.
    pub(crate) fn kept_count(&self, version: CountVersion, key: &CountKey) -> Option<u64> {
        let kept = self.counts.0.lock_unpoisoned();
        (kept.0 == Some(version)).then(|| kept.1.get(key).copied())?
    }

    /// Keeps `n` as the count of `key` through this filter for `version`, dropping the counts
    /// kept for another version.
    pub(crate) fn keep_count(&self, version: CountVersion, key: CountKey, n: u64) {
        let mut kept = self.counts.0.lock_unpoisoned();
        if kept.0 != Some(version) {
            *kept = (Some(version), FxHashMap::default());
        }
        if kept.1.len() >= KEPT_COUNTS {
            kept.1.clear();
        }
        kept.1.insert(key, n);
    }

    /// The counts of each value at `by` of `key` through this filter kept for `version`, if
    /// they are.
    pub(crate) fn kept_groups(
        &self,
        version: CountVersion,
        key: &CountKey,
        by: usize,
    ) -> Option<Arc<[(crate::TermId, u64)]>> {
        let kept = self.groups.0.lock_unpoisoned();
        (kept.0 == Some(version)).then(|| kept.1.get(&(*key, by)).cloned())?
    }

    /// Keeps `groups` as the counts of each value at `by` of `key` through this filter for
    /// `version`, dropping those kept for another version.
    pub(crate) fn keep_groups(
        &self,
        version: CountVersion,
        key: CountKey,
        by: usize,
        groups: Arc<[(crate::TermId, u64)]>,
    ) {
        if groups.len() > KEPT_GROUP_VALUES {
            return;
        }
        let mut kept = self.groups.0.lock_unpoisoned();
        if kept.0 != Some(version) || kept.2 + groups.len() > KEPT_GROUP_VALUES {
            *kept = (Some(version), FxHashMap::default(), 0);
        }
        kept.2 += groups.len();
        if let Some(old) = kept.1.insert((key, by), groups) {
            kept.2 -= old.len();
        }
    }

    /// The predicates of the quads this filter can hide, kept for `version`, if they are.
    pub(crate) fn kept_touched(&self, version: CountVersion) -> Option<Touched> {
        match &*self.touched.0.lock_unpoisoned() {
            Some((at, touched)) if *at == version => Some(touched.clone()),
            _ => None,
        }
    }

    /// Keeps `touched` as the predicates of the quads this filter can hide in `version`.
    pub(crate) fn keep_touched(&self, version: CountVersion, touched: Touched) {
        *self.touched.0.lock_unpoisoned() = Some((version, touched));
    }

    /// What the quads this filter hides are found from ([`Hidden`]): the hidden subjects,
    /// the hidden references (objects), the predicates hidden on some subjects, and the
    /// predicates of the quads hidden one by one. None when it has shared sets (each agent's
    /// filter would read all of their targets) or a graph restriction.
    #[allow(clippy::type_complexity)]
    pub(crate) fn touched_from(&self) -> Option<(Vec<u64>, Vec<u64>, Vec<(u64, u64)>, Vec<u64>)> {
        if !self.shared.is_empty() || self.graphs.is_some() {
            return None;
        }
        let subjects: Vec<u64> = self.subjects.iter().collect();
        let objects: Vec<u64> = if self.own_objects {
            self.objects.iter().collect()
        } else {
            subjects.clone()
        };
        let pairs: Vec<(u64, u64)> = self.subject_predicates.iter().copied().collect();
        let quads: Vec<u64> = self.quads.iter().map(|q| q[1]).collect();
        Some((subjects, objects, pairs, quads))
    }

    /// Whether quads with subject `s` are hidden, as a hidden resource.
    pub(crate) fn hides_subject(&self, s: u64) -> bool {
        self.subjects.contains(s)
    }

    /// Whether quads with object `o` are hidden, as a reference to a hidden resource.
    pub(crate) fn hides_object(&self, o: u64) -> bool {
        self.objects().contains(o)
    }

    /// Whether `predicate` is hidden on every subject.
    pub(crate) fn hides_predicate(&self, predicate: u64) -> bool {
        self.predicates.contains(&predicate)
    }

    /// Whether some predicate is hidden on every subject.
    pub(crate) fn hides_some_predicate(&self) -> bool {
        !self.predicates.is_empty()
    }

    /// Whether no quad of predicate `predicate` in `graph` can be hidden, given `touched`,
    /// the predicates of the quads the hidden resources are in ([`RowFilter::touched_from`]).
    pub(crate) fn hides_none_on(
        &self,
        predicate: u64,
        graph: crate::GraphSelector,
        touched: &Hidden,
    ) -> bool {
        !touched.counts.contains_key(&predicate)
            && !self.predicates.contains(&predicate)
            && self.shared.is_empty()
            && self.graphs.is_none()
            && !matches!(graph, crate::GraphSelector::AnyNamed)
            && self.hides_no_graph_of(graph)
    }

    /// Whether none of the graphs `graph` reads is hidden as a whole.
    fn hides_no_graph_of(&self, graph: crate::GraphSelector) -> bool {
        use crate::GraphSelector;
        self.hidden_graphs.is_empty()
            || match graph {
                GraphSelector::Default => !self.hidden_graphs.contains(&0),
                GraphSelector::Graph(id) => !self.hidden_graphs.contains(&id.0),
                GraphSelector::All | GraphSelector::AnyNamed => false,
            }
    }

    /// The graphs hidden as a whole ([`RowFilter::hide_graph`]).
    pub fn hidden_graphs(&self) -> &FxHashSet<u64> {
        &self.hidden_graphs
    }

    /// Whether no quad with this subject, predicate and object (any of them `None`) in
    /// `graph` can be hidden: its count is then the store's (enterprise #140).
    pub fn hides_none_of(
        &self,
        s: Option<u64>,
        p: Option<u64>,
        o: Option<u64>,
        graph: crate::GraphSelector,
    ) -> bool {
        use crate::GraphSelector;
        // A set hides none when it is empty, or when the position it tests is fixed to a
        // value it doesn't hold.
        let clear =
            |set: &IdSet, at: Option<u64>| set.is_empty() || at.is_some_and(|id| !set.contains(id));
        clear(&self.subjects, s)
            && clear(self.objects(), o)
            && (self.predicates.is_empty() || p.is_some_and(|p| !self.predicates.contains(&p)))
            && (self.subject_predicates.is_empty()
                || match (s, p) {
                    (Some(s), Some(p)) => !self.subject_predicates.contains(&(s, p)),
                    (None, Some(p)) => !self.hides_predicate_on_some(p),
                    _ => false,
                })
            && self.quads.is_empty()
            && self.hides_no_graph_of(graph)
            && match (&self.graphs, graph) {
                (None, _) => true,
                (Some(g), GraphSelector::Default) => g.contains(&0),
                (Some(g), GraphSelector::Graph(id)) => g.contains(&id.0),
                (Some(_), GraphSelector::All | GraphSelector::AnyNamed) => false,
            }
            && self.shared.iter().all(|sh| {
                s.is_some_and(|s| !sh.hides(s))
                    && (!sh.references || o.is_some_and(|o| !sh.hides(o)))
            })
    }

    /// Hides the quads about `resource` (as subject) and, with `references`, those that
    /// point to it (as object). A literal is never hidden: its id is never given here.
    pub fn hide_resource(&mut self, resource: crate::TermId, references: bool) {
        self.changed();
        if !references && !self.own_objects {
            // From now on the objects differ from the subjects.
            self.objects = self.subjects.clone();
            self.own_objects = true;
        }
        self.subjects.insert(resource.0);
        if references && self.own_objects {
            self.objects.insert(resource.0);
        }
    }

    /// The resources hidden as objects.
    #[inline]
    fn objects(&self) -> &IdSet {
        if self.own_objects {
            &self.objects
        } else {
            &self.subjects
        }
    }

    /// Hides the triple terms of `terms` ([`crate::Snapshot::triple_terms`]) whose triple this
    /// hides, wherever it would be (the graph not counted), and with `nested` those whose
    /// object is a triple term too: as subjects and objects, so `rdf:reifies` and any other
    /// triple naming one is hidden with it. Nested triple terms are hidden rather than
    /// judged part by part, as sparql-guard does. Returns how many it hid.
    pub fn hide_triple_terms(&mut self, terms: &[crate::TripleTermIds], nested: bool) -> usize {
        let mut hid = 0;
        // Until nothing changes: a triple term may name another one this hides.
        loop {
            let before = hid;
            for t in terms {
                if self.objects().contains(t.id) {
                    continue;
                }
                if (nested && t.nested) || self.hides_triple(t.subject, t.predicate, t.object) {
                    self.hide_resource(crate::TermId(t.id), true);
                    hid += 1;
                }
            }
            if hid == before {
                return hid;
            }
        }
    }

    /// Whether a quad `[s, p, o, g]` would be hidden in any graph `g` for what it holds: the
    /// hidden resources, references and properties, not the copies or graphs hidden.
    fn hides_triple(&self, s: u64, p: u64, o: u64) -> bool {
        self.subjects.contains(s)
            || self.objects().contains(o)
            || self.predicates.contains(&p)
            || self.subject_predicates.contains(&(s, p))
            || self
                .shared
                .iter()
                .any(|sh| sh.hides(s) || (sh.references && sh.hides(o)))
    }

    /// Hides the resources of `hidden` but those in `shown`, as subjects and, with
    /// `references`, as objects: what [`RowFilter::hide_resource`] of each would hide, with the
    /// set shared between filters instead of copied into each (enterprise #7).
    pub fn hide_shared(
        &mut self,
        hidden: Arc<SharedHidden>,
        shown: impl IntoIterator<Item = u64>,
        references: bool,
    ) {
        self.changed();
        if hidden.is_empty() {
            return;
        }
        self.shared
            .push(Shared::new(hidden, shown.into_iter().collect(), references));
    }

    /// Roughly the heap bytes of this filter's own sets (shared sets not counted).
    pub fn heap_size(&self) -> usize {
        self.subjects.heap_size()
            + if self.own_objects {
                self.objects.heap_size()
            } else {
                0
            }
            + self.predicates.capacity() * 16
            + self.subject_predicates.capacity() * 24
            + self.quads_heap_size()
            + self.graphs.as_ref().map_or(0, |g| g.capacity() * 16)
            + self.hidden_graphs.capacity() * 16
            + self
                .shared
                .iter()
                .map(|s| s.shown.capacity() * 8 + s.mask.as_ref().map_or(0, Mask::heap_size))
                .sum::<usize>()
    }

    /// Hides `predicate` everywhere.
    pub fn hide_predicate(&mut self, predicate: crate::TermId) {
        self.changed();
        self.predicates.insert(predicate.0);
    }

    /// Hides `predicate` on `subject` only.
    pub fn hide_predicate_on(&mut self, subject: crate::TermId, predicate: crate::TermId) {
        self.changed();
        self.subject_predicates.insert((subject.0, predicate.0));
    }

    /// Hides the quad `[s, p, o, g]`.
    pub fn hide_quad(&mut self, quad: [u64; 4]) {
        self.changed();
        self.quads.insert(quad);
    }

    /// Hides every quad in `graph` (0: the default graph).
    pub fn hide_graph(&mut self, graph: crate::TermId) {
        self.changed();
        self.hidden_graphs.insert(graph.0);
    }

    /// Hides every quad outside `graphs` (the default graph is 0), on top of what else this
    /// hides. Asked again, only the graphs in both sets are shown.
    pub fn show_only_graphs(&mut self, graphs: impl IntoIterator<Item = u64>) {
        self.changed();
        let graphs: FxHashSet<u64> = graphs.into_iter().collect();
        self.graphs = Some(match self.graphs.take() {
            Some(before) => before.intersection(&graphs).copied().collect(),
            None => graphs,
        });
    }

    /// What this and `other` hide together.
    pub fn merged(&self, other: &RowFilter) -> RowFilter {
        let mut out = self.clone();
        out.changed();
        if out.own_objects || other.own_objects {
            let mut objects = out.objects().clone();
            objects.extend(other.objects());
            out.objects = objects;
            out.own_objects = true;
        }
        out.subjects.extend(&other.subjects);
        out.predicates.extend(&other.predicates);
        out.subject_predicates.extend(&other.subject_predicates);
        out.quads.extend(&other.quads);
        out.hidden_graphs.extend(&other.hidden_graphs);
        out.shared.extend(other.shared.iter().cloned());
        if let Some(graphs) = &other.graphs {
            out.show_only_graphs(graphs.iter().copied());
        }
        out
    }

    /// The quads hidden one by one ([`RowFilter::hide_quad`]), in no order.
    pub(crate) fn quad_list(&self) -> impl Iterator<Item = &[u64; 4]> {
        self.quads.iter()
    }

    /// Quads hidden one by one ([`RowFilter::hide_quad`]).
    pub fn hidden_quads(&self) -> usize {
        self.quads.len()
    }

    /// Roughly the heap bytes of the quads hidden one by one (32 bytes and a hash slot each).
    pub fn quads_heap_size(&self) -> usize {
        self.quads.capacity() * (std::mem::size_of::<[u64; 4]>() + 8)
    }

    /// Hides nothing more of `resources` (sorted): not as subjects, objects or subjects of a
    /// hidden predicate. For bringing a filter up to date, those resources judged again.
    pub fn forget(&mut self, resources: &[u64]) {
        self.changed();
        let gone = |id: &u64| resources.binary_search(id).is_ok();
        self.subjects.retain(|id| !gone(&id));
        if self.own_objects {
            self.objects.retain(|id| !gone(&id));
        }
        self.subject_predicates.retain(|(s, _)| !gone(s));
        if !self.quads.is_empty() {
            self.quads.retain(|q| !gone(&q[0]));
        }
        for shared in &mut self.shared {
            shared
                .shown
                .extend(resources.iter().filter(|&&r| shared.hidden.contains(r)));
            shared.shown.sort_unstable();
            shared.shown.dedup();
            shared.index();
        }
    }

    /// The resources about which `before` and this may hide other quads, in no order and maybe
    /// more than once: hidden by one of them, or with a property or a copy of a quad hidden by
    /// one. `None` when they hide other predicates, graphs or shared sets, or past `max`.
    pub fn changed_since(&self, before: &RowFilter, max: usize) -> Option<Vec<u64>> {
        let same = self.predicates == before.predicates
            && self.graphs == before.graphs
            && self.hidden_graphs == before.hidden_graphs
            && self.shared.len() == before.shared.len()
            && (self.shared.iter().zip(&before.shared))
                .all(|(a, b)| same_ids(&a.hidden, &b.hidden) && a.references == b.references);
        if !same {
            return None;
        }
        let mut out = Vec::new();
        let mut add = |ids: &mut dyn Iterator<Item = u64>| {
            out.extend(ids.take((max + 1).saturating_sub(out.len())));
            out.len() <= max
        };
        let mut both = |a: &RowFilter, b: &RowFilter| {
            add(&mut a.subjects.iter().filter(|&id| !b.subjects.contains(id)))
                && add(&mut a.objects().iter().filter(|&id| !b.objects().contains(id)))
                && add(&mut (a.subject_predicates.iter())
                    .filter(|sp| !b.subject_predicates.contains(sp))
                    .map(|sp| sp.0))
                && add(&mut (a.quads.iter().filter(|q| !b.quads.contains(*q)))
                    .flat_map(|q| [q[0], q[2]]))
                && a.shared.iter().zip(&b.shared).all(|(a, b)| {
                    add(&mut (a.shown.iter().copied())
                        .filter(|id| b.shown.binary_search(id).is_err()))
                })
        };
        (both(self, before) && both(before, self)).then_some(out)
    }

    /// Whether this hides `predicate` on some subject.
    pub fn hides_predicate_on_some(&self, predicate: u64) -> bool {
        self.subject_predicates.iter().any(|&(_, p)| p == predicate)
    }

    /// Whether this hides nothing.
    pub fn is_empty(&self) -> bool {
        self.subjects.is_empty()
            && self.objects().is_empty()
            && self.predicates.is_empty()
            && self.subject_predicates.is_empty()
            && self.quads.is_empty()
            && self.graphs.is_none()
            && self.hidden_graphs.is_empty()
            && self.shared.is_empty()
    }

    /// Whether the quad `[s, p, o, g]` is hidden.
    #[inline]
    pub fn hides(&self, q: &[u64; 4]) -> bool {
        // Empty sets are skipped: a lookup in one still hashes the key.
        (!self.subjects.is_empty() && self.subjects.contains(q[0]))
            || (!self.objects().is_empty() && self.objects().contains(q[2]))
            || (!self.predicates.is_empty() && self.predicates.contains(&q[1]))
            || (!self.subject_predicates.is_empty()
                && self.subject_predicates.contains(&(q[0], q[1])))
            || (!self.quads.is_empty() && self.quads.contains(q))
            || self.graphs.as_ref().is_some_and(|g| !g.contains(&q[3]))
            || (!self.hidden_graphs.is_empty() && self.hidden_graphs.contains(&q[3]))
            || (!self.shared.is_empty()
                && self
                    .shared
                    .iter()
                    .any(|s| s.hides(q[0]) || (s.references && s.hides(q[2]))))
    }

    /// Whether every quad with this subject, predicate or object (any of them `None`) is
    /// hidden: a scan with these fixed reads nothing (#204).
    pub fn hides_all(&self, s: Option<u64>, p: Option<u64>, o: Option<u64>) -> bool {
        s.is_some_and(|s| self.subjects.contains(s))
            || p.is_some_and(|p| self.predicates.contains(&p))
            || o.is_some_and(|o| self.objects().contains(o))
            || self.shared.iter().any(|sh| {
                s.is_some_and(|s| sh.hides(s)) || (sh.references && o.is_some_and(|o| sh.hides(o)))
            })
    }

    /// Whether `resource` is hidden as a subject.
    pub fn hides_resource(&self, resource: crate::TermId) -> bool {
        self.subjects.contains(resource.0) || self.shared.iter().any(|s| s.hides(resource.0))
    }

    /// A key for what this filter hides, for caches of what a view reads: two filters with
    /// the same key hide the same quads.
    pub fn fingerprint(&self) -> u64 {
        *self.fingerprint.get_or_init(|| self.hash_all())
    }

    fn hash_all(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.subjects.iter().collect::<Vec<_>>().hash(&mut h);
        self.objects().iter().collect::<Vec<_>>().hash(&mut h);
        let mut ids: Vec<u64> = self.predicates.iter().copied().collect();
        ids.sort_unstable();
        ids.hash(&mut h);
        let mut pairs: Vec<(u64, u64)> = self.subject_predicates.iter().copied().collect();
        pairs.sort_unstable();
        pairs.hash(&mut h);
        let mut quads: Vec<[u64; 4]> = self.quads.iter().copied().collect();
        quads.sort_unstable();
        quads.hash(&mut h);
        let mut graphs: Option<Vec<u64>> =
            self.graphs.as_ref().map(|g| g.iter().copied().collect());
        if let Some(g) = &mut graphs {
            g.sort_unstable();
        }
        graphs.hash(&mut h);
        let mut hidden: Vec<u64> = self.hidden_graphs.iter().copied().collect();
        hidden.sort_unstable();
        hidden.hash(&mut h);
        for shared in &self.shared {
            (shared.hidden.key, &shared.shown, shared.references).hash(&mut h);
        }
        h.finish()
    }
}

/// A set of term ids that a filter hides as subjects or objects, in chunks of 65,536 ids
/// (enterprise #138): each chunk a sorted list of the low 16 bits (2 bytes an id) while it
/// holds at most [`ARRAY_MAX`], a bitmap of 8 kB beyond. The resources a `sg:visibleIf` rule
/// hides are numbered close together but not next to each other (their literals take the
/// ids between), so this keeps about 2 bytes per hidden resource where a hash set took 16
/// and more.
#[derive(Clone, Debug, Default)]
struct IdSet {
    /// By the high bits of their ids (`id >> 16`), in the order they were first added: a new
    /// chunk is pushed, so adding one never moves the others (enterprise #145).
    chunks: Vec<(u64, Chunk)>,
    find: Find,
    len: usize,
}

/// Where the chunk of each high is in [`IdSet::chunks`].
#[derive(Clone, Debug)]
enum Find {
    /// A slot for each high from `first` on (`u32::MAX`: none), when the highs are close
    /// enough together (see [`dense`]): a chunk is found without a search. It is made with
    /// room to grow on the side it grew, so ids added in order (or in reverse) make it again
    /// a logarithmic number of times, not once per chunk.
    Dir { first: u64, slots: Vec<u32> },
    /// The highs far apart.
    Map(FxHashMap<u64, u32>),
}

impl Default for Find {
    fn default() -> Self {
        Find::Dir {
            first: 0,
            slots: Vec::new(),
        }
    }
}

/// Whether a directory of `span` slots is worth it for `chunks` chunks: at most 8 slots for
/// each, and 64 more.
fn dense(span: u64, chunks: usize) -> bool {
    span <= 8 * chunks as u64 + 64 && chunks < u32::MAX as usize
}

#[derive(Clone, Debug)]
enum Chunk {
    /// The low 16 bits of its ids, sorted, and where each value of their top 6 bits starts
    /// in them: a lookup searches a sixty-fourth of the list, found from the chunk itself.
    /// A lone id pays for that index too (130 bytes, in the chunk's entry): the index in the
    /// list's own allocation, or a third kind of chunk for short lists searched whole, made
    /// every lookup 0.5 to 1.5 ns (7 to 20 %) slower (enterprise #145).
    Array {
        lows: Vec<u16>,
        starts: [u16; BUCKETS + 1],
    },
    Bits(Box<[u64; 1024]>),
}

/// Ids a chunk holds as a list at most: 8 kB as a list, the size of a bitmap.
const ARRAY_MAX: usize = 4096;
/// A list's index: where each value of its ids' top bits starts.
const BUCKET_SHIFT: u16 = 10;
const BUCKETS: usize = 1 << (16 - BUCKET_SHIFT);

impl Chunk {
    fn empty() -> Self {
        Chunk::Array {
            lows: Vec::new(),
            starts: [0; BUCKETS + 1],
        }
    }

    #[inline]
    fn contains(&self, low: u16) -> bool {
        match self {
            Chunk::Array { lows, starts } => {
                let b = usize::from(low >> BUCKET_SHIFT);
                lows[usize::from(starts[b])..usize::from(starts[b + 1])]
                    .binary_search(&low)
                    .is_ok()
            }
            Chunk::Bits(b) => b[usize::from(low / 64)] >> (low % 64) & 1 == 1,
        }
    }

    /// Adds `low`: whether it was not there.
    fn insert(&mut self, low: u16) -> bool {
        match self {
            Chunk::Array { lows, starts } => {
                let Err(at) = lows.binary_search(&low) else {
                    return false;
                };
                if lows.len() < ARRAY_MAX {
                    if lows.len() == lows.capacity() {
                        // A quarter more, not twice: these lists stay as built.
                        lows.reserve_exact((lows.len() / 4).max(4));
                    }
                    lows.insert(at, low);
                    for s in &mut starts[usize::from(low >> BUCKET_SHIFT) + 1..] {
                        *s += 1;
                    }
                    return true;
                }
                let mut bits = Box::new([0u64; 1024]);
                for &l in lows.iter().chain([&low]) {
                    bits[usize::from(l / 64)] |= 1 << (l % 64);
                }
                *self = Chunk::Bits(bits);
                true
            }
            Chunk::Bits(b) => {
                let (w, bit) = (usize::from(low / 64), 1u64 << (low % 64));
                let new = b[w] & bit == 0;
                b[w] |= bit;
                new
            }
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Chunk::Array { lows, .. } if lows.is_empty())
    }

    fn lows(&self) -> Box<dyn Iterator<Item = u16> + '_> {
        match self {
            Chunk::Array { lows, .. } => Box::new(lows.iter().copied()),
            Chunk::Bits(b) => Box::new(b.iter().enumerate().flat_map(|(w, &word)| {
                (0..64u16)
                    .filter(move |i| word >> i & 1 == 1)
                    .map(move |i| w as u16 * 64 + i)
            })),
        }
    }

    fn heap_size(&self) -> usize {
        match self {
            Chunk::Array { lows, .. } => lows.capacity() * 2,
            Chunk::Bits(_) => 8192,
        }
    }
}

impl IdSet {
    /// Where the chunk of `high` is in `chunks`.
    #[inline]
    fn position(&self, high: u64) -> Option<usize> {
        if let Find::Dir { first, slots } = &self.find
            && !slots.is_empty()
        {
            let at = *slots.get(usize::try_from(high.wrapping_sub(*first)).ok()?)?;
            return (at != u32::MAX).then_some(at as usize);
        }
        match &self.find {
            Find::Map(map) => map.get(&high).map(|&at| at as usize),
            Find::Dir { .. } => None,
        }
    }

    /// Makes `find` again from the chunks, exactly as wide as their highs.
    fn index(&mut self) {
        let (lo, hi) = self
            .chunks
            .iter()
            .fold((u64::MAX, 0), |(lo, hi), (h, _)| (lo.min(*h), hi.max(*h)));
        self.find = if self.chunks.is_empty() {
            Find::default()
        } else if dense(hi - lo + 1, self.chunks.len()) {
            let mut slots = vec![u32::MAX; (hi - lo + 1) as usize];
            for (i, (h, _)) in self.chunks.iter().enumerate() {
                slots[(h - lo) as usize] = i as u32;
            }
            Find::Dir { first: lo, slots }
        } else {
            Find::Map(
                self.chunks
                    .iter()
                    .enumerate()
                    .map(|(i, (h, _))| (*h, i as u32))
                    .collect(),
            )
        };
    }

    /// Records that the chunk of `high` is the last one: in its slot when the directory has
    /// one; otherwise the directory grows (with as much room again on that side as the set
    /// allows), or gives way to a map when the highs are too far apart. A map becomes a
    /// directory again, when it can, each time the chunks double.
    fn place(&mut self, high: u64) {
        let at = self.chunks.len() - 1;
        let chunks = self.chunks.len();
        match &mut self.find {
            Find::Dir { first, slots } => {
                if let Some(slot) = usize::try_from(high.wrapping_sub(*first))
                    .ok()
                    .and_then(|i| slots.get_mut(i))
                {
                    *slot = at as u32;
                    return;
                }
                let (lo, hi) = match slots.len() {
                    0 => (high, high),
                    n => (high.min(*first), high.max(*first + n as u64 - 1)),
                };
                if !dense(hi - lo + 1, chunks) {
                    return self.index();
                }
                let room = (8 * chunks as u64 + 64 - (hi - lo + 1)).min(hi - lo + 1);
                let (lo, hi) = if high < *first {
                    (lo.saturating_sub(room), hi)
                } else {
                    (lo, hi.saturating_add(room))
                };
                let mut grown = vec![u32::MAX; (hi - lo + 1) as usize];
                if !slots.is_empty() {
                    let from = (*first - lo) as usize;
                    grown[from..from + slots.len()].copy_from_slice(slots);
                }
                grown[(high - lo) as usize] = at as u32;
                *first = lo;
                *slots = grown;
            }
            Find::Map(map) => {
                map.insert(high, at as u32);
                if chunks.is_power_of_two() {
                    self.index();
                }
            }
        }
    }

    #[inline]
    fn contains(&self, id: u64) -> bool {
        self.len > 0
            && self
                .position(id >> 16)
                .is_some_and(|at| self.chunks[at].1.contains(id as u16))
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn insert(&mut self, id: u64) {
        let high = id >> 16;
        let at = match self.position(high) {
            Some(at) => at,
            None => {
                if self.chunks.len() == self.chunks.capacity() {
                    // A quarter more, as the lists: a set of one chunk takes one entry.
                    self.chunks.reserve_exact((self.chunks.len() / 4).max(1));
                }
                self.chunks.push((high, Chunk::empty()));
                self.place(high);
                self.chunks.len() - 1
            }
        };
        if self.chunks[at].1.insert(id as u16) {
            self.len += 1;
        }
    }

    fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        for (high, chunk) in &mut self.chunks {
            let base = *high << 16;
            let kept: Vec<u16> = chunk
                .lows()
                .filter(|&l| keep(base | u64::from(l)))
                .collect();
            let mut c = Chunk::empty();
            for l in kept {
                c.insert(l);
            }
            *chunk = c;
        }
        self.chunks.retain(|(_, c)| !c.is_empty());
        self.index();
        self.len = self.chunks.iter().map(|(_, c)| c.lows().count()).sum();
    }

    /// The ids in order.
    fn iter(&self) -> impl Iterator<Item = u64> + '_ {
        let mut order: Vec<usize> = (0..self.chunks.len()).collect();
        order.sort_unstable_by_key(|&i| self.chunks[i].0);
        order.into_iter().flat_map(move |i| {
            let (high, c) = &self.chunks[i];
            c.lows().map(move |l| *high << 16 | u64::from(l))
        })
    }

    fn extend(&mut self, other: &IdSet) {
        for id in other.iter() {
            self.insert(id);
        }
    }

    /// Roughly its heap bytes.
    fn heap_size(&self) -> usize {
        self.chunks.capacity() * std::mem::size_of::<(u64, Chunk)>()
            + match &self.find {
                Find::Dir { slots, .. } => slots.capacity() * 4,
                // A key, a value and a control byte for each bucket.
                Find::Map(map) => map.capacity() * 13,
            }
            + self
                .chunks
                .iter()
                .map(|(_, c)| c.heap_size())
                .sum::<usize>()
    }
}

impl PartialEq for IdSet {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl Eq for IdSet {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TermId;

    /// The fingerprint kept once made (#708) follows every change: it is that of a filter
    /// made with the same changes and never asked before, and equal filters have equal ones.
    #[test]
    fn a_kept_fingerprint_follows_every_change() {
        let changes: [&dyn Fn(&mut RowFilter); 9] = [
            &|f| f.hide_resource(TermId(1), false),
            &|f| f.hide_resource(TermId(2), true),
            &|f| f.hide_predicate(TermId(3)),
            &|f| f.hide_predicate_on(TermId(4), TermId(5)),
            &|f| f.forget(&[1]),
            &|f| f.show_only_graphs([0, 6, 7]),
            &|f| f.show_only_graphs([0, 7]),
            &|f| f.hide_graph(TermId(6)),
            &|f| f.hide_graph(TermId(7)),
        ];
        let mut asked = RowFilter::new();
        let mut fresh = RowFilter::new();
        let mut seen = vec![asked.fingerprint()];
        for change in changes {
            change(&mut asked);
            change(&mut fresh);
            let kept = asked.fingerprint();
            assert_eq!(kept, fresh.clone().hash_all());
            assert_eq!(kept, asked.clone().fingerprint());
            assert!(!seen.contains(&kept), "each change hides something else");
            seen.push(kept);
        }
        assert_eq!(asked, fresh);
    }

    /// A shared set hides its resources but the shown ones, as subjects and with references
    /// as objects; forgetting a resource shows it; filters sharing the set with other shown
    /// resources differ, and the same shown resources give equal filters.
    #[test]
    fn a_shared_set_hides_all_but_the_shown() {
        let hidden = Arc::new(SharedHidden::new([1, 2, 3]));
        let mut a = RowFilter::new();
        a.hide_shared(Arc::clone(&hidden), [2], true);
        assert!(a.hides(&[1, 9, 9, 0]));
        assert!(a.hides(&[9, 9, 3, 0]), "a reference to a hidden resource");
        assert!(!a.hides(&[2, 9, 9, 0]));
        assert!(!a.hides(&[9, 9, 2, 0]));
        assert!(a.hides_all(Some(1), None, None));
        assert!(a.hides_all(None, None, Some(3)));
        assert!(!a.hides_all(Some(2), None, None));
        assert!(a.hides_resource(TermId(3)));
        assert!(!a.is_empty());
        let mut b = RowFilter::new();
        b.hide_shared(Arc::clone(&hidden), [3], true);
        assert_ne!(a, b);
        assert_ne!(a.fingerprint(), b.fingerprint());
        let mut c = RowFilter::new();
        c.hide_shared(Arc::clone(&hidden), [2], true);
        assert_eq!(a, c);
        // Another set of the same ids is equal; one of other ids is not, even with its key.
        let mut copy = RowFilter::new();
        copy.hide_shared(Arc::new(SharedHidden::new([3, 2, 1])), [2], true);
        assert_eq!(a, copy);
        let mut forged = SharedHidden::new([1, 2, 4]);
        forged.key = hidden.key;
        let mut other = RowFilter::new();
        other.hide_shared(Arc::new(forged), [2], true);
        assert_ne!(a, other);
        assert_eq!(a.fingerprint(), c.fingerprint());
        a.forget(&[1]);
        assert!(!a.hides(&[1, 9, 9, 0]));
        assert_ne!(a.fingerprint(), c.fingerprint());
        let mut plain = RowFilter::new();
        plain.hide_shared(hidden, [], false);
        assert!(plain.hides(&[2, 9, 9, 0]));
        assert!(!plain.hides(&[9, 9, 2, 0]), "references are not hidden");
        assert!(plain.merged(&RowFilter::new()).hides(&[1, 9, 9, 0]));
        // Many shown resources (a bitmap of them), dense and sparse hidden sets.
        for step in [1, 1000] {
            let hidden = Arc::new(SharedHidden::new((0..500).map(|i| 10 + i * step)));
            let mut many = RowFilter::new();
            many.hide_shared(hidden, (0..100).map(|i| 10 + i * 3 * step), false);
            for i in 0..500 {
                let id = 10 + i * step;
                assert_eq!(
                    many.hides(&[id, 9, 9, 0]),
                    i % 3 != 0 || i >= 300,
                    "{step} {i}"
                );
            }
            assert!(!many.hides(&[5, 9, 9, 0]));
            assert!(!many.hides(&[10 + 500 * step, 9, 9, 0]));
            many.forget(&[10 + step]);
            assert!(!many.hides(&[10 + step, 9, 9, 0]));
        }
    }

    /// A set of ids over many chunks is built in time linear in its chunks, in any order and
    /// whether its chunks are close together (a directory) or far apart (a map), finds every
    /// id it holds and none other, and lists them in order (enterprise #145).
    #[test]
    fn a_set_over_many_chunks_builds_in_linear_time() {
        let mut r = 11u64;
        let mut next = move || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        let n = 80_000u64;
        // One id in each chunk, the chunks next to each other, or 1,000 apart.
        for step in [1u64, 1_000] {
            let up: Vec<u64> = (0..n)
                .map(|i| (i * step) << 16 | (i % 1_000 * 2 + 1))
                .collect();
            let down: Vec<u64> = up.iter().rev().copied().collect();
            let mut shuffled = up.clone();
            for i in (1..shuffled.len()).rev() {
                shuffled.swap(i, (next() % (i as u64 + 1)) as usize);
            }
            let mut sets = Vec::new();
            for ids in [&up, &down, &shuffled] {
                let start = std::time::Instant::now();
                let mut set = IdSet::default();
                for &id in ids {
                    set.insert(id);
                }
                // 10 to 21 ms in a release build, up to 70 ms in a debug one; 10 s before #145.
                let took = start.elapsed();
                assert!(took.as_millis() < 500, "step {step}: {took:?}");
                assert!(matches!(set.find, Find::Dir { .. }) == (step == 1));
                for &id in &up {
                    assert!(set.contains(id) && !set.contains(id + 1), "{id}");
                }
                assert!(!set.contains((n * step) << 16));
                assert!(set.iter().eq(up.iter().copied()));
                sets.push(set);
            }
            assert!(sets[1] == sets[0] && sets[2] == sets[0]);
        }
        // A lone id: the chunk's entry with its index (see `Chunk::Array`), room for 4 ids,
        // and two slots; about 287 bytes before.
        let mut lone = IdSet::default();
        lone.insert(5 << 16 | 77);
        assert!(lone.contains(5 << 16 | 77) && !lone.contains(77));
        assert!(lone.heap_size() < 192, "{}", lone.heap_size());
    }

    /// An agent's filter over a large shared set takes memory for its own shown resources,
    /// not for the width of the set (enterprise #139).
    #[test]
    fn shown_resources_cost_their_own_size_only() {
        let hidden = Arc::new(SharedHidden::new((0..1_000_000u64).map(|i| 100 + i * 7)));
        assert!(hidden.heap_size() > 800_000);
        let shown: Vec<u64> = (0..200u64).map(|i| 100 + i * 7 * 4_999).collect();
        let mut f = RowFilter::new();
        f.hide_shared(Arc::clone(&hidden), shown.iter().copied(), true);
        // A bit per word of the hidden bitmap and its ranks (20 kB here), and the 200 words.
        assert!(f.heap_size() < hidden.heap_size() / 32, "{}", f.heap_size());
        for i in 0..1_000_000u64 {
            let id = 100 + i * 7;
            let visible = i % 4_999 == 0 && i / 4_999 < 200;
            assert_eq!(f.hides(&[id, 9, 9, 0]), !visible, "{i}");
            assert_eq!(f.hides(&[9, 9, id, 0]), !visible, "{i}");
        }
        assert!(!f.hides(&[101, 9, 9, 0]), "not in the set");
        f.forget(&[107]);
        assert!(!f.hides(&[107, 9, 9, 0]) && f.hides(&[114, 9, 9, 0]));
    }

    /// Hidden resources kept in chunks of ids (enterprise #138) answer as a hash set of the
    /// same ids would, in whatever order they come and however far apart; filters of the same
    /// ids are equal, with the same fingerprint, and take about 2 bytes an id or less.
    #[test]
    fn dense_hidden_resources_are_bits_and_hide_the_same() {
        let mut r = 7u64;
        let mut next = move || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        // Every other id of 1,000 to 21,000; then the same ids down; then shuffled.
        let up: Vec<u64> = (0..10_000).map(|i| 1_000 + 2 * i).collect();
        let down: Vec<u64> = up.iter().rev().copied().collect();
        let mut shuffled = up.clone();
        for i in (1..shuffled.len()).rev() {
            shuffled.swap(i, (next() % (i as u64 + 1)) as usize);
        }
        let mut filters = Vec::new();
        for ids in [&up, &down, &shuffled] {
            let mut f = RowFilter::new();
            for &id in ids {
                f.hide_resource(TermId(id), true);
            }
            // One chunk of more than 4,096 ids: a bitmap of 8 kB, shared by the references.
            assert!(f.heap_size() < 9_000, "{}", f.heap_size());
            for id in 0..22_000 {
                let hidden = (1_000..21_000).contains(&id) && id % 2 == 0;
                assert_eq!(f.hides(&[id, 1, 2, 0]), hidden, "{id}");
                assert_eq!(f.hides(&[3, 1, id, 0]), hidden, "{id}");
                assert_eq!(f.hides_resource(TermId(id)), hidden, "{id}");
            }
            filters.push(f);
        }
        let mut few = RowFilter::new();
        for &id in &up[..500] {
            few.hide_resource(TermId(id), true);
        }
        // 2 bytes an id, and the chunk with its index.
        assert!(few.heap_size() < 2 * 500 + 1024, "{}", few.heap_size());
        for f in &filters[1..] {
            assert_eq!(f, &filters[0]);
            assert_eq!(f.fingerprint(), filters[0].fingerprint());
        }
        // The same ids in a hash set (built as a merge of small filters) are equal too.
        let mut merged = RowFilter::new();
        for chunk in up.chunks(500) {
            let mut part = RowFilter::new();
            for &id in chunk {
                part.hide_resource(TermId(id), true);
            }
            merged = merged.merged(&part);
        }
        assert_eq!(merged, filters[0]);
        assert_eq!(merged.fingerprint(), filters[0].fingerprint());
        // Forgetting shows them again.
        let mut f = filters[2].clone();
        f.forget(&[1_000, 1_002, 20_998]);
        assert!(!f.hides(&[1_000, 1, 2, 0]) && !f.hides(&[3, 1, 20_998, 0]));
        assert!(f.hides(&[1_004, 1, 2, 0]));
        assert_eq!(f.subjects.len, 9_997);
        // An id far off: a chunk of its own.
        f.hide_resource(TermId(1 << 40), true);
        assert!(f.hides(&[1 << 40, 1, 2, 0]) && f.hides(&[1_004, 1, 2, 0]));
        assert!(!f.hides(&[1_000, 1, 2, 0]) && !f.hides(&[1_005, 1, 2, 0]));
        assert_eq!(f.subjects.len, 9_998);
        // Spread out ids (one in 40, as resources between their literals): 2 bytes each, and
        // a quarter more at most for the lists' room to grow, and the chunks with their index.
        let mut spread = RowFilter::new();
        for i in 0..100_000u64 {
            spread.hide_resource(TermId(5 + 40 * i), true);
        }
        assert!(
            spread.heap_size() < 250_000 + 16_384,
            "{}",
            spread.heap_size()
        );
        assert!(spread.hides(&[5 + 40 * 777, 1, 2, 0]) && !spread.hides(&[6 + 40 * 777, 1, 2, 0]));
    }

    /// Resources hidden without their references keep the objects apart from the subjects,
    /// before or after others hidden with them; equal filters stay equal.
    #[test]
    fn references_are_kept_apart_when_some_are_not_hidden() {
        let mut a = RowFilter::new();
        a.hide_resource(TermId(1), true);
        a.hide_resource(TermId(2), false);
        a.hide_resource(TermId(3), true);
        let mut b = RowFilter::new();
        b.hide_resource(TermId(2), false);
        b.hide_resource(TermId(3), true);
        b.hide_resource(TermId(1), true);
        for f in [&a, &b] {
            for id in [1, 2, 3] {
                assert!(f.hides(&[id, 9, 9, 0]), "{id}");
                assert_eq!(f.hides(&[9, 9, id, 0]), id != 2, "{id}");
            }
        }
        assert_eq!(a, b);
        assert_eq!(a.fingerprint(), b.fingerprint());
        let mut refs = RowFilter::new();
        refs.hide_resource(TermId(1), true);
        refs.hide_resource(TermId(3), true);
        let mut plain = RowFilter::new();
        plain.hide_resource(TermId(2), false);
        assert_eq!(refs.merged(&plain), a);
        assert_eq!(plain.merged(&refs), a);
        assert!(refs.merged(&refs).hides(&[9, 9, 3, 0]));
        let mut forgot = a.clone();
        forgot.forget(&[1, 2]);
        assert!(!forgot.hides(&[1, 9, 9, 0]) && !forgot.hides(&[9, 9, 1, 0]));
        assert!(forgot.hides(&[9, 9, 3, 0]));
    }

    /// A merged filter hides what either hides, and a graph restriction hides the quads of
    /// the other graphs only.
    #[test]
    fn what_two_filters_hide_otherwise_is_told() {
        let shared = Arc::new(SharedHidden::new(100..200));
        let filter = |shown: &[u64], hidden: &[u64], on: &[u64]| {
            let mut f = RowFilter::new();
            f.hide_shared(Arc::clone(&shared), shown.to_vec(), true);
            for &id in hidden {
                f.hide_resource(crate::TermId(id), true);
            }
            for &id in on {
                f.hide_predicate_on(crate::TermId(id), crate::TermId(7));
            }
            f
        };
        let changed = |a: &RowFilter, b: &RowFilter, max| {
            let mut ids = a.changed_since(b, max)?;
            ids.sort_unstable();
            ids.dedup();
            Some(ids)
        };
        let before = filter(&[101, 102], &[1, 2], &[3]);
        assert_eq!(changed(&before.clone(), &before, 0), Some(vec![]));
        let now = filter(&[102, 103], &[2, 5], &[4]);
        let all = vec![1, 3, 4, 5, 101, 103];
        assert_eq!(changed(&now, &before, 10), Some(all.clone()));
        assert_eq!(changed(&before, &now, 10), Some(all));
        assert_eq!(changed(&now, &before, 3), None);
        // Another graph or predicate hides quads of resources it does not name.
        let mut other = before.clone();
        other.hide_graph(crate::TermId(9));
        assert_eq!(changed(&other, &before, 10), None);
        let mut other = before.clone();
        other.hide_predicate(crate::TermId(9));
        assert_eq!(changed(&other, &before, 10), None);
    }

    #[test]
    fn a_merged_filter_hides_what_either_hides() {
        let mut a = RowFilter::new();
        a.hide_resource(TermId(1), false);
        a.hide_quad([2, 3, 4, 5]);
        let mut b = RowFilter::new();
        b.hide_predicate(TermId(9));
        b.show_only_graphs([0, 5]);
        let both = a.merged(&b);
        assert!(both.hides(&[1, 3, 4, 0]));
        assert!(both.hides(&[2, 3, 4, 5]));
        assert!(both.hides(&[2, 9, 4, 0]));
        assert!(both.hides(&[2, 3, 4, 6]), "graph 6 is not shown");
        assert!(!both.hides(&[2, 3, 4, 0]));
        assert!(!both.hides(&[2, 3, 8, 5]));
        assert_eq!(both, b.merged(&a));
        let mut c = RowFilter::new();
        c.hide_graph(TermId(5));
        assert!(!c.is_empty());
        for f in [a.merged(&c), c.merged(&a)] {
            assert!(f.hides(&[7, 3, 4, 5]) && f.hides(&[1, 3, 4, 0]));
            assert!(!f.hides(&[7, 3, 4, 0]));
        }
        assert_eq!(both.fingerprint(), b.merged(&a).fingerprint());
        assert!(
            !RowFilter::new()
                .merged(&RowFilter::new())
                .hides(&[1, 2, 3, 4])
        );
    }

    /// A filter hides none of a pattern's quads only when none of its parts can match them
    /// (enterprise #140): a set tested at a variable position may always.
    #[test]
    fn hides_none_of_only_patterns_no_part_can_match() {
        use crate::GraphSelector::{All, Default, Graph};
        let mut f = RowFilter::new();
        f.hide_resource(TermId(1), true);
        f.hide_predicate(TermId(2));
        f.hide_predicate_on(TermId(3), TermId(4));
        assert!(f.hides_none_of(Some(5), Some(6), Some(7), All));
        assert!(!f.hides_none_of(None, Some(6), Some(7), All), "subject 1");
        assert!(
            !f.hides_none_of(Some(5), Some(6), None, All),
            "references to 1"
        );
        assert!(!f.hides_none_of(Some(5), None, Some(7), All), "predicate 2");
        assert!(!f.hides_none_of(Some(5), Some(2), Some(7), All));
        assert!(!f.hides_none_of(Some(3), Some(4), Some(7), All));
        let mut g = RowFilter::new();
        g.hide_predicate_on(TermId(3), TermId(4));
        assert!(g.hides_none_of(None, Some(6), None, All));
        assert!(!g.hides_none_of(None, Some(4), None, All));
        let mut h = RowFilter::new();
        h.show_only_graphs([0, 9]);
        assert!(h.hides_none_of(None, None, None, Default));
        assert!(h.hides_none_of(None, None, None, Graph(TermId(9))));
        assert!(!h.hides_none_of(None, None, None, Graph(TermId(8))));
        assert!(!h.hides_none_of(None, None, None, All));
        let mut i = RowFilter::new();
        i.hide_graph(TermId(9));
        assert!(i.hides_none_of(None, None, None, Default));
        assert!(i.hides_none_of(None, None, None, Graph(TermId(8))));
        assert!(!i.hides_none_of(None, None, None, Graph(TermId(9))));
        assert!(!i.hides_none_of(None, None, None, All));
        let mut k = RowFilter::new();
        k.hide_shared(Arc::new(SharedHidden::new([10, 11])), vec![11], false);
        assert!(!k.hides_none_of(None, Some(6), Some(7), All));
        assert!(k.hides_none_of(Some(11), None, None, All));
        assert!(!k.hides_none_of(Some(10), None, None, All));
    }

    /// Kept counts are of one version, and a change of the filter drops them.
    #[test]
    fn kept_counts_are_of_one_version_and_filter() {
        let mut f = RowFilter::new();
        f.hide_resource(TermId(1), false);
        let key = ([None, Some(2), Some(3)], crate::GraphSelector::Default);
        f.keep_count((1, 5, 0), key, 40);
        assert_eq!(f.kept_count((1, 5, 0), &key), Some(40));
        assert_eq!(f.kept_count((1, 6, 0), &key), None);
        assert_eq!(f.kept_count((2, 5, 0), &key), None);
        assert_eq!(f.clone().kept_count((1, 5, 0), &key), None, "a copy");
        f.keep_count((1, 6, 0), key, 41);
        assert_eq!(f.kept_count((1, 5, 0), &key), None, "an older version");
        f.hide_resource(TermId(4), false);
        assert_eq!(f.kept_count((1, 6, 0), &key), None, "a change");
    }
}
